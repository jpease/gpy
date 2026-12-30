//! Talking to a running agent from the CLI. [`AgentClient`] owns one
//! current-thread runtime and turns every ping and request of an operation
//! into a blocking call on it.

use super::ConfigReload;
use super::liveness::{ShutdownWait, wait_for_agent_shutdown, wait_for_socket_release};
use super::outcome::StatusProbe;
use crate::ipc::peer;
use crate::ipc::socket_identity::SocketIdentity;
use crate::ipc::wire::{Op, decode_control_reply};
use crate::ipc::{AgentStatus, Response};
use crate::paths::SocketPath;
use crate::{Error, Result};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a ping waits for the agent to accept the connection.
const PING_CONNECT_TIMEOUT: Duration = Duration::from_millis(500);

/// How long a ping waits for the reply once the connection is accepted.
const PING_REPLY_TIMEOUT: Duration = Duration::from_millis(500);

/// Budget for one request/reply exchange with the agent (shutdown, status,
/// config reload): the agent answers in microseconds unless wedged.
const REQUEST_BUDGET: Duration = Duration::from_secs(2);

/// Connect attempts that must all be refused before a socket is called stale.
const STALE_PROBE_ATTEMPTS: u32 = 3;

/// Pause between [`AgentClient::socket_is_stale`] attempts; a backlog that is
/// full only for a moment drains well within it.
const STALE_PROBE_BACKOFF: Duration = Duration::from_millis(50);

/// How a failed connect to the socket reads as evidence about the agent.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ConnectErrorClass {
    /// Refused or the path is gone: nothing is listening.
    NotListening,
    /// The kernel had no room to queue the connect (a full backlog): something
    /// holds the socket.
    Queued,
    /// A local failure (`EACCES`, `EPERM`, ...) that says nothing about the agent.
    Local,
}

/// Classify a failed connect. The one place the ping and status paths agree
/// on which connect errors prove the socket stale.
pub(super) fn connect_error_class(error: &std::io::Error) -> ConnectErrorClass {
    match error.kind() {
        ErrorKind::ConnectionRefused | ErrorKind::NotFound => ConnectErrorClass::NotListening,
        ErrorKind::WouldBlock => ConnectErrorClass::Queued,
        // macOS answers a regular file at the socket path with ENOTSOCK (Linux
        // says "refused"): nothing can be listening on a path that is no socket.
        _ if error.raw_os_error() == Some(libc::ENOTSOCK) => ConnectErrorClass::NotListening,
        _ => ConnectErrorClass::Local,
    }
}

/// What a ping's connect step produced.
enum PingConnect {
    /// The connection was accepted.
    Stream(tokio::net::UnixStream),
    /// The connect already settled the attempt.
    Outcome(PingOutcome),
}

/// Connect within the ping's connect budget.
///
/// # Errors
/// A connect failure that is not evidence about the agent (`EACCES`, `EPERM`, ...).
async fn ping_connect(socket_path: &Path) -> Result<PingConnect> {
    match tokio::time::timeout(PING_CONNECT_TIMEOUT, peer::connect_async(socket_path)).await {
        Ok(Ok(stream)) => Ok(PingConnect::Stream(stream)),
        Ok(Err(e)) => match connect_error_class(&e) {
            ConnectErrorClass::NotListening => Ok(PingConnect::Outcome(PingOutcome::NotListening)),
            ConnectErrorClass::Queued => Ok(PingConnect::Outcome(PingOutcome::AcceptedNoReply)),
            ConnectErrorClass::Local => Err(Error::ipc(format!("Failed to connect to agent: {e}"))),
        },
        // The kernel queued the connect and nobody accepted it.
        Err(_elapsed) => Ok(PingConnect::Outcome(PingOutcome::AcceptedNoReply)),
    }
}

/// Outcome of one ping attempt. `NotListening` is weak evidence (a busy
/// runtime looks the same); the other non-answers mean something is alive.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PingOutcome {
    /// The agent answered with a well-formed [`Response::Ack`].
    Answered,
    /// Connect was refused or the path is gone.
    NotListening,
    /// The connection was accepted but never produced a recognized reply
    /// (read timeout, other read error, or an undecodable reply), or the
    /// connect itself queued and timed out.
    AcceptedNoReply,
    /// The agent closed or reset the connection within the reply window
    /// without answering: its accept loop is running but it is shedding load.
    ClosedUnanswered,
}

/// Ping the agent once and classify the attempt.
///
/// # Errors
/// Returns an error if the connect fails for a reason other than refusal or a
/// missing path, or the write to an accepted connection fails for a reason
/// other than the agent closing it (local failures, not evidence about the
/// agent).
async fn ping_once(socket_path: &Path) -> Result<PingOutcome> {
    let stream = match ping_connect(socket_path).await? {
        PingConnect::Stream(stream) => stream,
        PingConnect::Outcome(outcome) => return Ok(outcome),
    };
    // The reply is a `Response` decoded as such: a substring check would
    // match any error message containing "ok". The daemon renders `Ack`
    // through `ipc::wire::encode_json` (`ipc::wire::ACK_WIRE_JSON`), which
    // `ipc::wire::decode_control_reply` decodes.
    // A read timeout is the wedged signature: the runtime accepted the
    // connection into its backlog but never served it.
    let ping = Op::Ping.bare_request();
    tokio::time::timeout(PING_REPLY_TIMEOUT, exchange(stream, &ping))
        .await
        .map_or_else(|_| Ok(PingOutcome::AcceptedNoReply), classify_exchange)
}

/// Whether `failure` is the agent closing or resetting the connection without
/// a reply. An agent over its connection limits does this without reading the
/// request, so the platform decides whether the client sees EOF (macOS),
/// `ECONNRESET` (Linux read) or `EPIPE` (a write after the close).
pub(super) fn closed_unanswered(failure: &ExchangeError) -> bool {
    match failure {
        ExchangeError::Closed => true,
        ExchangeError::Read(e) | ExchangeError::Send(e) => {
            matches!(e.kind(), ErrorKind::ConnectionReset | ErrorKind::BrokenPipe)
        }
        ExchangeError::Reply(_) => false,
    }
}

/// Classify a finished ping exchange.
///
/// # Errors
/// Returns an error for a write failure that is not the agent closing the
/// connection: a local failure, not evidence about the agent.
pub(super) fn classify_exchange(
    result: std::result::Result<Response, ExchangeError>,
) -> Result<PingOutcome> {
    match result {
        Ok(response) if is_ack(&response) => Ok(PingOutcome::Answered),
        Err(failure) if closed_unanswered(&failure) => Ok(PingOutcome::ClosedUnanswered),
        Err(ExchangeError::Send(e)) => Err(Error::ipc(format!("ping write failed: {e}"))),
        Ok(_) | Err(_) => Ok(PingOutcome::AcceptedNoReply),
    }
}

/// Why an exchange on an open connection failed.
#[derive(Debug)]
pub(super) enum ExchangeError {
    /// The message could not be written.
    Send(std::io::Error),
    /// The reply line could not be read.
    Read(std::io::Error),
    /// The agent closed the connection without replying.
    Closed,
    /// The reply did not decode.
    Reply(Error),
}

impl From<ExchangeError> for Error {
    fn from(failure: ExchangeError) -> Self {
        match failure {
            ExchangeError::Send(e) => Self::ipc(format!("Failed to send command: {e}")),
            ExchangeError::Read(e) => Self::ipc(format!("Failed to read response: {e}")),
            ExchangeError::Closed => {
                Self::ipc("Agent closed the connection without replying".to_owned())
            }
            ExchangeError::Reply(e) => e,
        }
    }
}

/// Send `message` (JSON op, no trailing newline) over `stream` and read the
/// one-line reply undecoded. Message and newline go in one write to avoid
/// EPIPE from a server that answers and closes. Unbounded in time: callers
/// wrap it in a timeout.
async fn exchange_line(
    mut stream: tokio::net::UnixStream,
    message: &str,
) -> std::result::Result<String, ExchangeError> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};

    let mut payload = Vec::with_capacity(message.len().saturating_add(1));
    payload.extend_from_slice(message.as_bytes());
    payload.push(b'\n');
    stream
        .write_all(&payload)
        .await
        .map_err(ExchangeError::Send)?;

    // A whole line: an error reply quoting a config line can be long.
    let limit = u64::try_from(crate::security::MAX_MESSAGE_SIZE).unwrap_or(u64::MAX);
    let mut reply = Vec::new();
    tokio::io::BufReader::new(stream.take(limit))
        .read_until(b'\n', &mut reply)
        .await
        .map_err(ExchangeError::Read)?;
    if reply.is_empty() {
        return Err(ExchangeError::Closed);
    }
    Ok(String::from_utf8_lossy_owned(reply))
}

/// [`exchange_line`], with the reply decoded as a control reply.
async fn exchange(
    stream: tokio::net::UnixStream,
    message: &str,
) -> std::result::Result<Response, ExchangeError> {
    let line = exchange_line(stream, message).await?;
    decode_control_reply(&line).map_err(ExchangeError::Reply)
}

/// Why [`request`] failed, keeping the stage so callers can tell a refused
/// connection from a silent agent.
#[derive(Debug)]
pub(super) enum RequestFailure {
    /// The connection could not be made.
    Connect(std::io::Error),
    /// The budget elapsed.
    Timeout,
    /// The exchange on the open connection failed.
    Exchange(ExchangeError),
}

impl From<RequestFailure> for Error {
    fn from(failure: RequestFailure) -> Self {
        match failure {
            RequestFailure::Connect(e) => Self::ipc(format!("Failed to connect to agent: {e}")),
            RequestFailure::Timeout => Self::ipc("Timed out communicating with agent".to_owned()),
            RequestFailure::Exchange(inner) => inner.into(),
        }
    }
}

/// Connect to the agent, send `message` and read its one-line reply
/// undecoded, all within `budget`.
///
/// # Errors
/// Returns the stage that failed: connect, the budget elapsing, or the
/// exchange (closed without a reply, I/O error).
async fn request_line(
    socket_path: &Path,
    message: &str,
    budget: Duration,
) -> std::result::Result<String, RequestFailure> {
    tokio::time::timeout(budget, async {
        let stream = peer::connect_async(socket_path)
            .await
            .map_err(RequestFailure::Connect)?;
        exchange_line(stream, message)
            .await
            .map_err(RequestFailure::Exchange)
    })
    .await
    .unwrap_or_else(|_| Err(RequestFailure::Timeout))
}

/// [`request_line`], with the reply decoded as a control reply.
///
/// # Errors
/// Returns the stage that failed: connect, the budget elapsing, or the
/// exchange (closed without a reply, I/O error, undecodable reply).
pub(super) async fn request(
    socket_path: &Path,
    message: &str,
    budget: Duration,
) -> std::result::Result<Response, RequestFailure> {
    let line = request_line(socket_path, message, budget).await?;
    decode_control_reply(&line).map_err(|e| RequestFailure::Exchange(ExchangeError::Reply(e)))
}

/// How a failed status request reads to `probe_status`.
enum ProbeClass {
    /// Nothing is listening.
    NotListening,
    /// The agent shed the connection without a reply.
    Busy,
    /// The agent accepted but did not answer.
    NoReply,
    /// The probe could not be made.
    Failed,
}

/// Classify one failed status request.
fn probe_class(failure: &RequestFailure) -> ProbeClass {
    match failure {
        RequestFailure::Connect(e) if connect_error_class(e) == ConnectErrorClass::NotListening => {
            ProbeClass::NotListening
        }
        RequestFailure::Connect(e) if connect_error_class(e) == ConnectErrorClass::Queued => {
            ProbeClass::NoReply
        }
        RequestFailure::Exchange(x) if closed_unanswered(x) => ProbeClass::Busy,
        RequestFailure::Connect(_) | RequestFailure::Exchange(ExchangeError::Send(_)) => {
            ProbeClass::Failed
        }
        RequestFailure::Timeout | RequestFailure::Exchange(_) => ProbeClass::NoReply,
    }
}

/// Map the result of one `status` request onto a [`StatusProbe`].
pub(super) fn status_probe_from(
    result: std::result::Result<Response, RequestFailure>,
) -> StatusProbe {
    match result {
        Ok(response) => match agent_status_from(response) {
            Ok(status) => StatusProbe::Answered(status),
            Err(e) => StatusProbe::NoReply(e),
        },
        Err(failure) => {
            let class = probe_class(&failure);
            let error = Error::from(failure);
            match class {
                ProbeClass::NotListening => StatusProbe::NotListening(error),
                ProbeClass::Busy => StatusProbe::Busy,
                ProbeClass::NoReply => StatusProbe::NoReply(error),
                ProbeClass::Failed => StatusProbe::Failed(error),
            }
        }
    }
}

/// Whether `response` is an acknowledgement. Decides on the decoded value, since
/// a substring check would match an `Error` whose message contains "ok".
#[must_use]
const fn is_ack(response: &Response) -> bool {
    matches!(response, Response::Ack)
}

/// A client of the agent listening on one socket. It owns a single
/// current-thread runtime that every ping and request of the operation shares,
/// so callers stay synchronous and a polling loop does not build a runtime per
/// ping.
pub struct AgentClient {
    socket: PathBuf,
    runtime: tokio::runtime::Runtime,
}

impl AgentClient {
    /// Build a client for the agent on `socket`.
    ///
    /// The runtime is current-thread: a pool churns threads enough to make
    /// pings fail locally, which callers would mistake for agent death, and
    /// once any thread has existed the forked daemon's first Objective-C use
    /// aborts on macOS. Drop the client before a `fork` and build another
    /// after it; no runtime may exist across one.
    ///
    /// # Errors
    /// Returns an error if the runtime cannot be built.
    pub fn new(socket: &SocketPath) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| Error::agent(format!("cannot create the async runtime: {e}")))?;
        Ok(Self {
            socket: socket.path().to_path_buf(),
            runtime,
        })
    }

    /// The socket this client talks to.
    pub(crate) fn socket(&self) -> &Path {
        &self.socket
    }

    /// One request/reply exchange with the agent, within `budget`.
    fn send(
        &self,
        message: &str,
        budget: Duration,
    ) -> std::result::Result<Response, RequestFailure> {
        self.runtime
            .block_on(request(&self.socket, message, budget))
    }

    /// Ping the agent once and classify the attempt.
    ///
    /// # Errors
    /// Returns an error if the connect fails for a reason other than refusal
    /// or a missing path, or the write to an accepted connection fails for a
    /// reason other than the agent closing it (local failures, not evidence
    /// about the agent).
    pub(crate) fn ping(&self) -> Result<PingOutcome> {
        self.runtime.block_on(ping_once(&self.socket))
    }

    /// Whether the agent answered a ping.
    ///
    /// # Errors
    /// Returns an error if the ping fails locally (see [`Self::ping`]).
    pub fn is_answering(&self) -> Result<bool> {
        Ok(matches!(self.ping()?, PingOutcome::Answered))
    }

    /// Ask the agent to shut down.
    ///
    /// # Errors
    /// Returns an error if the exchange fails or times out, or the reply is not an ack.
    pub fn shutdown(&self) -> Result<()> {
        // Bounded so a wedged agent cannot hang `gpy-agent stop`.
        let response = self.send(&Op::Shutdown.bare_request(), REQUEST_BUDGET)?;

        if is_ack(&response) {
            Ok(())
        } else {
            crate::debug_log!("agent", "Unexpected shutdown response: {response:?}");
            Err(Error::ipc(format!(
                "agent at {} sent an unexpected reply to the shutdown request",
                self.socket.display()
            )))
        }
    }

    /// Ask the running agent to reload its configuration.
    ///
    /// # Errors
    /// Returns an error if a listening agent does not answer the request
    /// (timeout, closed connection, or a reply that is neither an ack nor an
    /// error).
    pub fn reload_config(&self) -> Result<ConfigReload> {
        if !self.socket.exists() {
            return Ok(ConfigReload::NotRunning);
        }

        match self.send(&Op::ConfigReload.bare_request(), REQUEST_BUDGET) {
            Ok(Response::Ack) => Ok(ConfigReload::Applied),
            Ok(Response::Error { message }) => {
                Ok(ConfigReload::Rejected(message.trim_end().to_owned()))
            }
            Ok(other) => {
                crate::debug_log!("agent", "Unexpected config reload response: {other:?}");
                Err(Error::ipc(format!(
                    "agent at {} sent an unexpected reply to the config reload request",
                    self.socket.display()
                )))
            }
            Err(_) if self.socket_is_stale() => Ok(ConfigReload::NotRunning),
            Err(e) => Err(e.into()),
        }
    }

    /// Query the running agent for its status.
    ///
    /// # Errors
    /// Returns an error if the socket connection fails or the response is not
    /// an agent status.
    pub fn status(&self) -> Result<AgentStatus> {
        agent_status_from(self.send(&Op::Status.bare_request(), REQUEST_BUDGET)?)
    }

    /// Ask the agent for its status once and say what became of the attempt.
    /// This is the one place the CLI learns that an agent is busy.
    #[must_use]
    pub fn probe_status(&self) -> StatusProbe {
        status_probe_from(self.send(&Op::Status.bare_request(), REQUEST_BUDGET))
    }

    /// Ask the agent for the JSON git status segment of `cwd` and return the
    /// reply line as the agent sent it: the segment, or `{"error":…}` when
    /// the agent could not produce one.
    ///
    /// # Errors
    /// Returns an error if the exchange fails or times out.
    pub fn git_reply(&self, cwd: &Path) -> Result<String> {
        let message = serde_json::json!({
            "op": Op::Git.as_str(),
            "cwd": cwd.to_string_lossy(),
            "format": "json",
        })
        .to_string();
        Ok(self
            .runtime
            .block_on(request_line(&self.socket, &message, REQUEST_BUDGET))?)
    }

    /// Whether nothing is listening on the socket (connection refused or file
    /// gone); an accepted or queued connection means a live agent.
    ///
    /// The connect is non-blocking and bounded, so a full accept backlog reads
    /// as queued (Linux) instead of hanging the caller. macOS refuses a connect
    /// to a full backlog outright, so a refusal counts only when every one of
    /// a few spaced attempts gets it.
    #[must_use]
    pub fn socket_is_stale(&self) -> bool {
        self.runtime.block_on(async {
            for attempt in 0..STALE_PROBE_ATTEMPTS {
                if attempt > 0 {
                    tokio::time::sleep(STALE_PROBE_BACKOFF).await;
                }
                let connect =
                    tokio::time::timeout(PING_CONNECT_TIMEOUT, peer::connect_async(&self.socket))
                        .await;
                // Accepted, queued, timed out in the queue, or a local
                // failure: none of them proves the socket stale.
                let refused = matches!(
                    &connect,
                    Ok(Err(e)) if connect_error_class(e) == ConnectErrorClass::NotListening
                );
                if !refused {
                    return false;
                }
            }
            true
        })
    }

    /// Poll until the agent stops responding to pings, bounded by the shutdown
    /// wait budget. Returns `false` if it is still answering (or only
    /// indeterminate) when the budget ends.
    #[must_use]
    pub fn wait_for_shutdown(&self) -> bool {
        wait_for_agent_shutdown(self)
    }

    /// [`Self::wait_for_shutdown`] for the agent whose socket is `identity`:
    /// another agent answering on the same path does not count as that one
    /// still running.
    #[must_use]
    pub(crate) fn wait_for_release(&self, identity: SocketIdentity) -> bool {
        wait_for_socket_release(self, identity) != ShutdownWait::TimedOut
    }
}

/// The status carried by an agent's reply.
///
/// # Errors
/// Returns an error if `response` is anything but an `AgentStatus`.
fn agent_status_from(response: Response) -> Result<AgentStatus> {
    match response {
        Response::AgentStatus(status) => Ok(status),
        other => {
            crate::debug_log!("agent", "Expected an AgentStatus response, got: {other:?}");
            Err(Error::ipc(
                "the agent sent an unexpected reply to the status request",
            ))
        }
    }
}

#[cfg(test)]
#[path = "client_connect_class_tests.rs"]
mod connect_class_tests;

#[cfg(test)]
mod tests {
    use super::{
        AgentClient, ExchangeError, PingOutcome, RequestFailure, classify_exchange,
        closed_unanswered, is_ack, status_probe_from,
    };
    use crate::agent::lifecycle::outcome::StatusProbe;
    use crate::ipc::wire::Op;
    use crate::ipc::{AgentStatus, Response};
    use crate::paths::SocketPath;
    use std::assert_matches;
    use std::io::{Error as IoError, ErrorKind, Read, Write};
    use std::path::Path;
    use std::time::Duration;

    /// Another user's listener is neither an agent nor a stale socket to
    /// remove, and is sent nothing.
    #[test]
    fn another_users_listener_is_sent_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let socket_path = dir.path().join("agent.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket_path).expect("bind");
        listener.set_nonblocking(true).expect("non-blocking");
        let client = client_at(&socket_path);
        let _other = crate::ipc::peer::OtherUser::pretend();

        assert!(client.ping().is_err(), "not evidence about our agent");
        assert!(client.shutdown().is_err());
        assert!(client.git_reply(dir.path()).is_err());
        assert_matches!(client.probe_status(), StatusProbe::Failed(_));
        assert!(!client.socket_is_stale(), "not ours to remove");

        while let Ok((mut stream, _)) = listener.accept() {
            stream.set_nonblocking(false).expect("blocking");
            let mut received = Vec::new();
            stream
                .read_to_end(&mut received)
                .expect("read to the close");
            assert!(received.is_empty(), "{received:?}");
        }
    }

    /// The daemon's wire `Response::Ack`, pinned by
    /// `ack_wire_form_is_what_the_json_formatter_emits`.
    const ACK_WIRE_FORM: &[u8] = b"{\"status\":\"ok\"}\n";

    /// A client of the fake agent listening on `socket_path`.
    fn client_at(socket_path: &Path) -> AgentClient {
        let socket = SocketPath::resolve(Some(socket_path)).expect("resolve the fake socket");
        AgentClient::new(&socket).expect("build the agent client")
    }

    #[test]
    fn a_connection_reset_read_is_closed_unanswered() {
        let outcome = classify_exchange(Err(ExchangeError::Read(IoError::from(
            ErrorKind::ConnectionReset,
        ))));
        assert_matches!(
            outcome,
            Ok(PingOutcome::ClosedUnanswered),
            "got {outcome:?}"
        );
    }

    #[test]
    fn a_clean_close_and_a_broken_pipe_write_are_closed_unanswered() {
        assert_matches!(
            classify_exchange(Err(ExchangeError::Closed)),
            Ok(PingOutcome::ClosedUnanswered)
        );
        assert_matches!(
            classify_exchange(Err(ExchangeError::Send(IoError::from(
                ErrorKind::BrokenPipe
            )))),
            Ok(PingOutcome::ClosedUnanswered)
        );
    }

    #[test]
    fn other_failures_are_not_closed_unanswered() {
        assert!(!closed_unanswered(&ExchangeError::Read(IoError::from(
            ErrorKind::TimedOut
        ))));
        assert_matches!(
            classify_exchange(Err(ExchangeError::Read(IoError::from(ErrorKind::TimedOut)))),
            Ok(PingOutcome::AcceptedNoReply)
        );
        assert!(
            classify_exchange(Err(ExchangeError::Send(IoError::from(
                ErrorKind::PermissionDenied
            ))))
            .is_err()
        );
        assert_matches!(
            classify_exchange(Ok(crate::ipc::Response::Error {
                message: "no".to_owned()
            })),
            Ok(PingOutcome::AcceptedNoReply)
        );
        assert_matches!(
            classify_exchange(Ok(crate::ipc::Response::Ack)),
            Ok(PingOutcome::Answered)
        );
    }

    #[test]
    fn a_refused_connect_is_not_listening_and_eacces_is_a_failure() {
        let refused = status_probe_from(Err(RequestFailure::Connect(IoError::from(
            ErrorKind::ConnectionRefused,
        ))));
        assert_matches!(refused, StatusProbe::NotListening(_), "got {refused:?}");
        let denied = status_probe_from(Err(RequestFailure::Connect(IoError::from(
            ErrorKind::PermissionDenied,
        ))));
        assert_matches!(denied, StatusProbe::Failed(_), "got {denied:?}");
    }

    #[test]
    fn status_probe_maps_silence_and_shedding() {
        assert_matches!(
            status_probe_from(Err(RequestFailure::Timeout)),
            StatusProbe::NoReply(_)
        );
        assert_matches!(
            status_probe_from(Err(RequestFailure::Connect(IoError::from(
                ErrorKind::WouldBlock
            )))),
            StatusProbe::NoReply(_)
        );
        assert_matches!(
            status_probe_from(Err(RequestFailure::Exchange(ExchangeError::Closed))),
            StatusProbe::Busy
        );
        assert_matches!(
            status_probe_from(Err(RequestFailure::Exchange(ExchangeError::Send(
                IoError::from(ErrorKind::PermissionDenied)
            )))),
            StatusProbe::Failed(_)
        );
        assert_matches!(
            status_probe_from(Err(RequestFailure::Exchange(ExchangeError::Read(
                IoError::from(ErrorKind::UnexpectedEof)
            )))),
            StatusProbe::NoReply(_)
        );
    }

    /// An agent that answers and immediately closes is alive.
    #[test]
    fn a_reply_then_close_is_still_a_live_agent() {
        let tmp = tempfile::tempdir().unwrap();
        let socket_path = tmp.path().join("terse.sock");

        let listener =
            std::os::unix::net::UnixListener::bind(&socket_path).expect("bind fake socket");
        let server = std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut buf = [0_u8; 1024];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(ACK_WIRE_FORM);
            drop(stream);
        });

        let alive = client_at(&socket_path).is_answering();
        server.join().expect("join fake server thread");

        assert_matches!(
            alive,
            Ok(true),
            "an agent that replied and closed is alive; got {alive:?}"
        );
    }

    /// A listener that never accepts still holds the socket: not stale.
    #[test]
    fn a_listening_socket_that_never_accepts_is_not_stale() {
        let tmp = tempfile::tempdir().unwrap();
        let socket_path = tmp.path().join("silent.sock");
        let _listener =
            std::os::unix::net::UnixListener::bind(&socket_path).expect("bind fake socket");

        assert!(!client_at(&socket_path).socket_is_stale());
    }

    /// A socket file whose listener is gone refuses every connect: stale.
    #[test]
    fn a_socket_without_a_listener_is_stale() {
        let tmp = tempfile::tempdir().unwrap();
        let socket_path = tmp.path().join("left.sock");
        drop(std::os::unix::net::UnixListener::bind(&socket_path).expect("bind fake socket"));

        assert!(
            socket_path.exists(),
            "the socket file outlives its listener"
        );
        assert!(client_at(&socket_path).socket_is_stale());
    }

    /// `git_reply` sends a JSON-format git request for the directory and hands
    /// back the agent's reply line untouched, an `{"error":…}` included.
    #[test]
    fn git_reply_sends_a_git_request_and_returns_the_raw_reply() {
        let tmp = tempfile::tempdir().unwrap();
        let socket_path = tmp.path().join("git.sock");
        let listener =
            std::os::unix::net::UnixListener::bind(&socket_path).expect("bind fake socket");
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buf = [0_u8; 1024];
            let read = stream.read(&mut buf).expect("read request");
            stream
                .write_all(b"{\"error\":\"Unable to read current working directory\"}\n")
                .expect("write reply");
            String::from_utf8_lossy(buf.get(..read).expect("bytes read")).into_owned()
        });

        let reply = client_at(&socket_path).git_reply(Path::new("/some/repo"));
        let request = server.join().expect("join fake server thread");

        assert_eq!(
            reply.expect("git reply"),
            "{\"error\":\"Unable to read current working directory\"}\n"
        );
        let sent: serde_json::Value = serde_json::from_str(request.trim()).expect("JSON request");
        for (field, expected) in [("op", "git"), ("cwd", "/some/repo"), ("format", "json")] {
            assert_eq!(
                sent.get(field).and_then(serde_json::Value::as_str),
                Some(expected),
                "request field {field}"
            );
        }
    }

    /// Pins the fixtures to the daemon's real JSON-formatted `Ack` reply.
    #[test]
    fn ack_wire_form_is_what_the_json_formatter_emits() {
        use crate::formatter::{Format, RenderContext, SegmentPosition, create_formatter};

        let config = crate::config::Config::default();
        let theme = crate::theme::ThemeConfig::default();
        let ctx = RenderContext::new(&config, &theme, SegmentPosition::MIDDLE);
        let rendered = create_formatter(Format::Json)
            .render(&Response::Ack, &ctx)
            .expect("Ack renders");

        assert_eq!(rendered, crate::ipc::wire::ACK_WIRE_JSON);
        assert_eq!(
            ACK_WIRE_FORM,
            format!("{rendered}\n").as_bytes(),
            "the test fixtures must send exactly what the daemon sends"
        );
    }

    /// A formatter error whose message contains "ok" is not an acknowledgement.
    #[test]
    fn a_formatter_error_reply_over_the_wire_is_not_an_acknowledgement() {
        let response = request_against(b"{\"error\":\"config not ok: parse failed\"}\n")
            .expect("a formatter Error reply decodes as a Response");
        assert_matches!(&response, Response::Error { message } if message == "config not ok: parse failed", "got {response:?}");
        assert!(!is_ack(&response));
    }

    /// An `Error` reply containing "ok" is not an acknowledgement.
    #[test]
    fn an_error_reply_containing_ok_is_not_an_acknowledgement() {
        let failure = Response::Error {
            message: "something not ok here".to_owned(),
        };
        let wire = crate::ipc::wire::encode_json(&failure).expect("Error response encodes");

        assert!(
            wire.contains("ok"),
            "premise: a substring check would match this reply ({wire})"
        );
        assert!(
            !is_ack(&failure),
            "an Error reply is never an acknowledgement, whatever its message says"
        );
        assert!(is_ack(&Response::Ack));
    }

    /// Run one request exchange against a fake agent replying with `reply`.
    ///
    /// # Errors
    /// Whatever the exchange reported.
    fn request_against(reply: &'static [u8]) -> crate::Result<Response> {
        let tmp = tempfile::tempdir().expect("tempdir");
        let socket_path = tmp.path().join("reply.sock");

        let listener =
            std::os::unix::net::UnixListener::bind(&socket_path).expect("bind fake socket");
        let server = std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut buf = [0_u8; 1024];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(reply);
        });

        let outcome = client_at(&socket_path)
            .send(&Op::ConfigReload.bare_request(), Duration::from_secs(2))
            .map_err(crate::Error::from);
        server.join().expect("join fake server thread");

        outcome
    }

    /// The daemon's real `Ack` is recognized.
    #[test]
    fn an_ack_over_the_wire_is_an_acknowledgement() {
        let response = request_against(ACK_WIRE_FORM).expect("Ack decodes as a Response");
        assert!(is_ack(&response), "got {response:?}");
    }

    /// A reply that is not a `Response` is an error.
    #[test]
    fn an_undecodable_reply_is_an_error() {
        let outcome = request_against(b"{\"op\":\"pong\"}\n");
        assert!(
            outcome.is_err(),
            "a reply that is not a Response must not decode, got {outcome:?}"
        );
    }

    /// Run a status query against a fake agent that sends `reply`.
    ///
    /// # Errors
    /// Whatever the query reported.
    fn query_status_against(reply: Vec<u8>) -> crate::Result<AgentStatus> {
        let tmp = tempfile::tempdir().expect("tempdir");
        let socket_path = tmp.path().join("status.sock");

        let listener =
            std::os::unix::net::UnixListener::bind(&socket_path).expect("bind fake socket");
        let server = std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut buf = [0_u8; 1024];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(&reply);
        });

        let outcome = client_at(&socket_path).status();
        server.join().expect("join fake server thread");

        outcome
    }

    /// A status line is parsed whole, however many reads it arrives in.
    #[test]
    fn a_status_reply_larger_than_one_read_buffer_parses() {
        let status = Response::AgentStatus(AgentStatus {
            version: "9".repeat(16 * 1024),
            protocol_version: 3_u8,
            watched_repos: 5_usize,
            registered_clients: 2_usize,
            cache_entries: 12_usize,
            pid: Some(4321_u32),
        });
        let mut reply = crate::ipc::wire::encode_json(&status)
            .expect("AgentStatus encodes")
            .into_bytes();
        reply.push(b'\n');
        assert!(reply.len() > 4096, "premise: the reply exceeds 4 KiB");

        let info = query_status_against(reply).expect("a long status line parses");
        assert_eq!(info.version.len(), 16 * 1024);
        assert_eq!(info.protocol_version, 3_u8);
        assert_eq!(info.watched_repos, 5_usize);
        assert_eq!(info.registered_clients, 2_usize);
        assert_eq!(info.cache_entries, 12_usize);
        assert_eq!(info.pid, Some(4321_u32));
    }

    /// A partial status payload is an error, not a defaulted status.
    #[test]
    fn a_malformed_agent_status_is_an_error_not_a_zeroed_status() {
        assert!(
            query_status_against(b"{\"AgentStatus\":{\"version\":\"9.9.9\"}}\n".to_vec()).is_err(),
            "a status payload missing required fields must not be reported as a status"
        );
        assert!(
            query_status_against(b"\"Ack\"\n".to_vec()).is_err(),
            "a non-status Response must not be reported as a status"
        );
        assert!(query_status_against(b"not json\n".to_vec()).is_err());
    }
}
