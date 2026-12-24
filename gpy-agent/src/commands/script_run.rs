//! One timed trial run of a script segment, for `gpy doctor`.
//!
//! Applies the rules of the runner, `src/prompt/g_runner.bash`, from
//! `docs/dev/plugins.md` ("Environment and process rules"): `/bin/sh <script>`
//! in a clean environment, stdin on `/dev/null`, stderr discarded, its own
//! process group, the segment's `timeout_ms` (TERM, CONT, then KILL after a
//! 50 ms grace) and the output protocol. It does not evaluate the `require_*`
//! triggers and does not cache. The conformance test
//! `tests/bash/script_runner_conformance.test.bash` holds this trial to the
//! runner's verdicts and environment.

use crate::config::plugin_segments::ResolvedScriptSegment;
use crate::plugin::{EnvName, InputName, ScriptSegmentManifest, VariantName};
use crate::{Error, Result};
use std::ffi::OsString;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Output longer than this hides the segment.
pub(crate) const OUTPUT_CAP: usize = 4096;

/// Time between TERM and KILL.
const GRACE: Duration = Duration::from_millis(50);

/// Poll interval while the script runs.
const POLL: Duration = Duration::from_millis(1);

/// Variables copied from the invoking environment when set.
const BASE_ENV: [&str; 6] = ["HOME", "USER", "LOGNAME", "LANG", "TERM", "TZ"];

/// The hidden reason for a script that printed no segment text.
pub(crate) const EMPTY_OUTPUT: &str = "empty output";

/// What the shell would have shown for one run.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The segment would render `text`, styled by `variant` when given.
    Shown {
        text: String,
        variant: Option<String>,
    },
    /// The segment would be hidden, for the reason given.
    Hidden(String),
    /// The script outlived `timeout_ms` and was killed.
    TimedOut,
}

/// A run and how long it took.
#[derive(Debug)]
pub(crate) struct Trial {
    pub(crate) elapsed: Duration,
    pub(crate) outcome: Outcome,
}

/// `PATH` without empty, `.` or other relative entries.
fn sanitized_path(path: &std::ffi::OsStr) -> OsString {
    let kept: Vec<_> = std::env::split_paths(path)
        .filter(|entry| entry.is_absolute())
        .collect();
    std::env::join_paths(kept).unwrap_or_default()
}

/// The clean environment for a script: the base variables set in `parent`,
/// every set `LC_*`, the declared `env` names and the `GPY_*` values.
fn clean_env(
    parent: impl Iterator<Item = (OsString, OsString)>,
    declared: &[EnvName],
    runner: Vec<(String, String)>,
) -> Vec<(OsString, OsString)> {
    let mut vars: Vec<(OsString, OsString)> = Vec::new();
    for (key, value) in parent {
        let Some(name) = key.to_str() else { continue };
        if name == "PATH" {
            vars.push((key, sanitized_path(&value)));
        } else if BASE_ENV.contains(&name)
            || name == "TMPDIR"
            || name.starts_with("LC_")
            || declared.iter().any(|d| d.as_str() == name)
        {
            vars.push((key, value));
        }
    }
    vars.extend(
        runner
            .into_iter()
            .map(|(key, value)| (OsString::from(key), OsString::from(value))),
    );
    vars
}

#[cfg(unix)]
fn is_root() -> bool {
    nix::unistd::geteuid().is_root()
}

#[cfg(not(unix))]
fn is_root() -> bool {
    false
}

/// What `doctor` can say about the shell state an input stands for: the
/// working directory is the current one, there is no previous command.
fn runner_vars(
    manifest: &ScriptSegmentManifest,
    resolved: &ResolvedScriptSegment,
    cwd: &Path,
    show_icons: bool,
) -> Vec<(String, String)> {
    let flag = |on: bool| if on { "1" } else { "0" }.to_owned();
    let mut vars: Vec<(String, String)> = manifest
        .inputs
        .iter()
        .map(|input| {
            let value = match input {
                InputName::Pwd => cwd.to_string_lossy().into_owned(),
                InputName::IsRoot => flag(is_root()),
                InputName::IsSudo => flag(std::env::var_os("SUDO_USER").is_some()),
                InputName::IsSsh => flag(
                    std::env::var_os("SSH_CONNECTION").is_some()
                        || std::env::var_os("SSH_TTY").is_some(),
                ),
                InputName::CmdDuration => String::new(),
                InputName::PromptIcons => if show_icons { "nerd" } else { "ascii" }.to_owned(),
            };
            (input.env_var().to_owned(), value)
        })
        .collect();
    vars.extend(
        resolved
            .settings
            .iter()
            .map(|(key, value)| (key.env_var(), value.to_string())),
    );
    vars
}

#[cfg(unix)]
fn signal_group(child: &Child, signal: nix::sys::signal::Signal) {
    let Ok(pid) = i32::try_from(child.id()) else {
        return;
    };
    // ESRCH: the group is already gone, which is the goal.
    let _ = nix::sys::signal::killpg(nix::unistd::Pid::from_raw(pid), signal);
}

/// TERM and CONT to the script's process group.
#[cfg(unix)]
fn terminate_group(child: &Child) {
    signal_group(child, nix::sys::signal::Signal::SIGTERM);
    signal_group(child, nix::sys::signal::Signal::SIGCONT);
}

#[cfg(not(unix))]
fn terminate_group(_child: &Child) {}

/// `SIGKILL` the script's process group until it is empty.
#[cfg(unix)]
fn kill_group(child: &mut Child) {
    let Ok(pid) = i32::try_from(child.id()) else {
        return;
    };
    let mut leader = [Some(nix::unistd::Pid::from_raw(pid))];
    crate::interrupt::kill_until_empty(&mut leader, |_| {
        let _ = child.try_wait();
    });
}

#[cfg(not(unix))]
fn kill_group(_child: &mut Child) {}

/// Wait for `child` until `deadline`; `None` when it is still running then.
fn wait_until(child: &mut Child, deadline: Instant) -> Result<Option<ExitStatus>> {
    loop {
        if let Some(status) = child.try_wait().map_err(Error::from)? {
            return Ok(Some(status));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        std::thread::sleep(POLL);
    }
}

/// Apply the output protocol to the bytes a script wrote, byte for byte as
/// the runner does under `LC_ALL=C`: line 1 loses its C0 and DEL bytes, and is
/// then hidden when it holds a C1 control (UTF-8 `c2 80`..`c2 9f`); line 2 is
/// the variant only when it is a valid name as written, nothing stripped.
pub(crate) fn classify(bytes: &[u8], exit_ok: bool) -> Outcome {
    if !exit_ok {
        return Outcome::Hidden("non-zero exit".to_owned());
    }
    if bytes.len() > OUTPUT_CAP {
        return Outcome::Hidden(format!("output is over {OUTPUT_CAP} bytes"));
    }
    // Output after the first NUL is undefined: ignore it.
    let visible = bytes.split(|b| *b == 0).next().unwrap_or_default();
    let mut lines = visible.split(|b| *b == b'\n');
    let first: Vec<u8> = lines
        .next()
        .unwrap_or_default()
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_control())
        .collect();
    if first
        .windows(2)
        .any(|pair| matches!(pair, [0xc2, 0x80..=0x9f]))
    {
        return Outcome::Hidden("output holds a C1 control character".to_owned());
    }
    if first.is_empty() {
        return Outcome::Hidden(EMPTY_OUTPUT.to_owned());
    }
    let variant = lines
        .next()
        .and_then(|line| std::str::from_utf8(line).ok())
        .and_then(|name| VariantName::new(name).ok())
        .map(|name| name.as_str().to_owned());
    Outcome::Shown {
        text: String::from_utf8_lossy(&first).into_owned(),
        variant,
    }
}

/// Run `script` once the way the shell runner would.
///
/// `root` is the plugin root (the working directory unless `pwd` is declared,
/// when it is `cwd`).
///
/// # Errors
/// Returns an error if the script cannot be started or waited on.
pub(crate) fn run_trial(
    script: &Path,
    root: &Path,
    manifest: &ScriptSegmentManifest,
    resolved: &ResolvedScriptSegment,
    cwd: &Path,
    show_icons: bool,
) -> Result<Trial> {
    let dir = if manifest.inputs.contains(&InputName::Pwd) {
        cwd
    } else {
        root
    };
    let vars = clean_env(
        std::env::vars_os(),
        &manifest.env,
        runner_vars(manifest, resolved, cwd, show_icons),
    );
    let mut command = Command::new("/bin/sh");
    command
        .arg(script)
        .env_clear()
        .envs(vars)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::process::spawn_in_own_process_group(&mut command);
    let started = Instant::now();
    // Listed until this returns, so a Ctrl-C ends the script too.
    #[cfg(unix)]
    let (mut child, _listed) = crate::interrupt::spawn(&mut command).map_err(Error::from)?;
    #[cfg(not(unix))]
    let mut child = command.spawn().map_err(Error::from)?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| Error::invalid("script stdout was not captured"))?;
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut captured = Vec::new();
        let limit = u64::try_from(OUTPUT_CAP)
            .unwrap_or(u64::MAX)
            .saturating_add(1);
        let _ = (&mut stdout).take(limit).read_to_end(&mut captured);
        let _ = sender.send(captured);
        // Keep draining so a chatty script ends by the timeout, not on a full pipe.
        let _ = std::io::copy(&mut stdout, &mut std::io::sink());
    });

    let timeout = Duration::from_millis(u64::from(resolved.timeout_ms.get()));
    let finished = wait_until(&mut child, started.checked_add(timeout).unwrap_or(started))?;
    let elapsed = started.elapsed();
    terminate_group(&child);
    let Some(status) = finished else {
        wait_until(
            &mut child,
            Instant::now()
                .checked_add(GRACE)
                .unwrap_or_else(Instant::now),
        )?;
        kill_group(&mut child);
        child.wait().map_err(Error::from)?;
        return Ok(Trial {
            elapsed,
            outcome: Outcome::TimedOut,
        });
    };
    // Leftovers of a normal exit got TERM above; give the group the grace, then
    // KILL. One that ignores TERM still holds stdout, so the reader sees EOF
    // only after the KILL: take what the script wrote then, as the runner does.
    let bytes = receiver.recv_timeout(GRACE).unwrap_or_else(|_| {
        kill_group(&mut child);
        receiver.recv_timeout(GRACE).unwrap_or_default()
    });
    kill_group(&mut child);
    Ok(Trial {
        elapsed,
        outcome: classify(&bytes, status.success()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::assert_matches;

    #[test]
    fn classify_applies_the_output_protocol() {
        assert_eq!(
            classify(b"text\nwarn\n", true),
            Outcome::Shown {
                text: "text".into(),
                variant: Some("warn".into())
            }
        );
        assert_eq!(
            classify(b"a\x1b[31mb\nBad Variant\n", true),
            Outcome::Shown {
                text: "a[31mb".into(),
                variant: None
            }
        );
        for (bytes, ok) in [
            (&b""[..], true),
            (b"x", false),
            ("a\u{9b}b".as_bytes(), true),
        ] {
            assert_matches!(classify(bytes, ok), Outcome::Hidden(_), "{bytes:?}");
        }
        assert_matches!(
            classify(&vec![b'a'; OUTPUT_CAP + 1], true),
            Outcome::Hidden(_)
        );
        assert_eq!(
            classify(b"a\0junk", true),
            Outcome::Shown {
                text: "a".into(),
                variant: None
            }
        );
    }

    /// The runner's verdicts on input the lossy-text version got wrong: a
    /// CRLF variant is not a variant, C0 is stripped before the C1 check, and
    /// a C1 control only hides the text when it is on line 1.
    #[test]
    fn classify_matches_the_runner_byte_for_byte() {
        assert_eq!(
            classify(b"alice\r\nroot\r\n", true),
            Outcome::Shown {
                text: "alice".into(),
                variant: None
            }
        );
        assert_eq!(
            classify(b"\xc2\x1b\x9b", true),
            Outcome::Hidden("output holds a C1 control character".into())
        );
        assert_eq!(
            classify(b"ok\n\xc2\x9b\n", true),
            Outcome::Shown {
                text: "ok".into(),
                variant: None
            }
        );
    }

    /// A leftover child that ignores TERM keeps stdout open past the grace;
    /// the trial still reports what the script printed, as the runner does.
    #[cfg(unix)]
    #[test]
    fn run_trial_keeps_output_held_open_by_a_term_ignoring_leftover() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let script = temp.path().join("seg.sh");
        std::fs::write(
            &script,
            "(trap '' TERM; exec sleep 2) &\nprintf 'shown\\n'\n",
        )
        .expect("script");
        let manifest =
            ScriptSegmentManifest::parse("command = \"seg.sh\"\n").expect("segment manifest");
        let resolved = ResolvedScriptSegment {
            ttl_secs: manifest.ttl_secs,
            timeout_ms: manifest.timeout_ms,
            settings: std::collections::BTreeMap::new(),
        };
        let trial = run_trial(
            &script,
            temp.path(),
            &manifest,
            &resolved,
            temp.path(),
            false,
        )
        .expect("trial runs");
        assert_eq!(
            trial.outcome,
            Outcome::Shown {
                text: "shown".into(),
                variant: None
            }
        );
    }

    // Unix-only: the fixture PATH uses `:` separators and `/`-rooted entries,
    // which `split_paths`/`is_absolute` treat differently on Windows.
    #[cfg(unix)]
    #[test]
    fn clean_env_keeps_only_documented_names() {
        let parent = [
            ("PATH", "/usr/bin::.:rel:/bin"),
            ("HOME", "/h"),
            ("LC_ALL", "C"),
            ("SECRET_TOKEN", "x"),
            ("KUBECONFIG", "/k"),
            ("GPY_OPT_style", "user"),
        ]
        .into_iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)));
        let declared = [EnvName::new("KUBECONFIG").expect("name")];
        let vars = clean_env(parent, &declared, vec![("GPY_IS_SSH".into(), "0".into())]);
        let find = |name: &str| {
            vars.iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.to_string_lossy().into_owned())
        };
        assert_eq!(find("PATH").as_deref(), Some("/usr/bin:/bin"));
        assert_eq!(find("HOME").as_deref(), Some("/h"));
        assert_eq!(find("LC_ALL").as_deref(), Some("C"));
        assert_eq!(find("KUBECONFIG").as_deref(), Some("/k"));
        assert_eq!(find("GPY_IS_SSH").as_deref(), Some("0"));
        assert_eq!(find("SECRET_TOKEN"), None);
        assert_eq!(find("GPY_OPT_style"), None);
    }
}
