//! Who is on the other end of an agent socket.
//!
//! The socket path can be overridden into a directory another user controls,
//! and permissions on the socket file alone do not cover the moment between
//! `bind` and `chmod` or an ACL on its directory. So both sides ask the kernel
//! for the peer's uid and talk only to their own effective user. Root is no
//! exception: a `sudo` shell that kept its user's environment must not put
//! that user's replies into a root prompt.

use std::io;
use std::os::fd::AsFd;
use std::path::Path;

/// Fail unless the process on the other end of `stream` runs as this
/// process's effective user. One `getpeereid`/`SO_PEERCRED` call.
///
/// # Errors
/// `PermissionDenied` for another user's peer; the system call's error when
/// the peer cannot be identified.
pub(crate) fn verify(stream: &impl AsFd) -> io::Result<()> {
    check_uid(peer_uid(stream)?, own_uid()).inspect_err(|e| {
        crate::debug_log!("ipc", "{e}");
    })
}

/// [`std::os::unix::net::UnixStream::connect`] to a peer that passes [`verify`].
///
/// # Errors
/// The connect's error, or [`verify`]'s.
pub(crate) fn connect(path: &Path) -> io::Result<std::os::unix::net::UnixStream> {
    let stream = std::os::unix::net::UnixStream::connect(path)?;
    verify(&stream)?;
    Ok(stream)
}

/// [`tokio::net::UnixStream::connect`] to a peer that passes [`verify`].
///
/// # Errors
/// The connect's error, or [`verify`]'s.
pub(crate) async fn connect_async(path: &Path) -> io::Result<tokio::net::UnixStream> {
    let stream = tokio::net::UnixStream::connect(path).await?;
    verify(&stream)?;
    Ok(stream)
}

/// The comparison [`verify`] makes.
fn check_uid(peer: u32, own: u32) -> io::Result<()> {
    if peer == own {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("the agent socket's peer is uid {peer}, not uid {own}"),
    ))
}

/// The uid of the peer of a connected Unix stream socket.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn peer_uid(stream: &impl AsFd) -> io::Result<u32> {
    use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};

    Ok(getsockopt(stream, PeerCredentials)?.uid())
}

/// The uid of the peer of a connected Unix stream socket.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn peer_uid(stream: &impl AsFd) -> io::Result<u32> {
    Ok(nix::unistd::getpeereid(stream)?.0.as_raw())
}

/// The effective uid peers are compared with.
#[cfg(not(test))]
fn own_uid() -> u32 {
    nix::unistd::geteuid().as_raw()
}

#[cfg(test)]
thread_local! {
    static PRETENDED_UID: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn own_uid() -> u32 {
    PRETENDED_UID
        .get()
        .unwrap_or_else(|| nix::unistd::geteuid().as_raw())
}

/// While held, [`verify`] on this thread takes itself to be another user, so
/// every real peer is a foreign one.
#[cfg(test)]
pub(crate) struct OtherUser(());

#[cfg(test)]
impl OtherUser {
    pub(crate) fn pretend() -> Self {
        PRETENDED_UID.set(Some(nix::unistd::geteuid().as_raw().wrapping_add(1)));
        Self(())
    }
}

#[cfg(test)]
impl Drop for OtherUser {
    fn drop(&mut self) {
        PRETENDED_UID.set(None);
    }
}

#[cfg(test)]
mod tests {
    use super::{OtherUser, check_uid, connect};
    use std::io::ErrorKind;
    use std::os::unix::net::UnixListener;

    #[test]
    fn only_the_same_uid_passes_root_included() {
        for (peer, own, passes) in [
            (501, 501, true),
            (0, 0, true),
            (502, 501, false),
            (0, 501, false),
            (501, 0, false),
        ] {
            assert_eq!(check_uid(peer, own).is_ok(), passes, "{peer} {own}");
        }
    }

    #[test]
    fn a_connect_checks_the_listener_s_uid() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("agent.sock");
        let _listener = UnixListener::bind(&path).expect("bind");

        connect(&path).expect("our own listener");
        let _other = OtherUser::pretend();
        let refused = connect(&path).expect_err("a foreign listener");
        assert_eq!(refused.kind(), ErrorKind::PermissionDenied);
    }
}
