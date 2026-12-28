//! The `gpy-init` block `gpy setup` writes into shell rc files.
//!
//! The marker lines are the contract `gpy uninstall` removes the block by:
//! [`BLOCK_START`], a `# <header>` line, the body, then [`BLOCK_END`].

use crate::fs_util::mostly_crlf;
use crate::{Error, Result};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// First line of the rc-file block; `gpy uninstall` matches on it.
pub(super) const BLOCK_START: &str = "# >>> gpy-init >>>";
/// Last line of the rc-file block.
pub(super) const BLOCK_END: &str = "# <<< gpy-init <<<";
/// Tag in the block header for an rc file `gpy setup` itself created, so the
/// uninstaller may delete it again.
pub(super) const CREATED_NOTE: &str = " (gpy-created-file)";

/// What [`ensure_block`] did to an rc file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BlockChange {
    /// A new block was appended (the file may have been created).
    Added,
    /// The file already held the current block; nothing was written.
    Unchanged,
    /// The file has a start marker but no complete block after it (the end
    /// marker or the `# ` header line is missing); nothing was written and
    /// the shell is not wired.
    Incomplete,
    /// An older block's body was replaced in place.
    Upgraded,
    /// The block's body is neither the current nor an older text; left alone.
    KeptEdited,
}

/// What [`remove_blocks`] found and did in one rc file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct RemoveOutcome {
    /// At least one complete block was removed.
    pub(super) removed: bool,
    /// The file deleted because it carried [`CREATED_NOTE`] and was left
    /// empty: the target when the rc path is a symlink.
    pub(super) deleted_file: Option<PathBuf>,
    /// A [`BLOCK_START`] with no matching [`BLOCK_END`] was left in place.
    pub(super) unmatched_start: bool,
    /// A [`BLOCK_END`] with no [`BLOCK_START`] before it was left in place.
    pub(super) unmatched_end: bool,
}

/// Byte range of a block's body lines, from the first body line through the
/// newline that ends the last one.
struct BlockSpan {
    body_start: usize,
    body_end: usize,
}

/// Append a `gpy-init` block to `rc`, creating it when missing; `false` when
/// a block is already there. A file this call creates gets [`CREATED_NOTE`].
/// A write that fails partway is undone, so it cannot leave half a block.
///
/// # Errors
/// Fails, naming `rc`, when the file cannot be created or written; a refused
/// permission also prints the block for the user to add by hand.
pub(super) fn append_block(
    rc: &Path,
    existing: Option<&[u8]>,
    header: &str,
    body: &str,
) -> Result<bool> {
    use std::io::Write as _;

    if existing.is_some_and(has_start) {
        return Ok(false);
    }
    let note = if existing.is_none() { CREATED_NOTE } else { "" };
    let eol = if existing.is_some_and(mostly_crlf) {
        "\r\n"
    } else {
        "\n"
    };
    let lines = body.replace('\n', eol);
    let block = format!("{eol}{BLOCK_START}{eol}# {header}{note}{eol}{lines}{eol}{BLOCK_END}{eol}");
    let write = || -> std::io::Result<()> {
        if let Some(parent) = rc.parent() {
            fs::create_dir_all(parent)?;
        }
        append_or_undo(rc, |file| file.write_all(block.as_bytes()))
    };
    write().map_err(|err| {
        if matches!(
            err.kind(),
            ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem
        ) {
            super::output::warn_stderr(format_args!(
                "cannot write {}; add these lines to it yourself:\n{}",
                rc.display(),
                block.trim_start_matches(['\r', '\n'])
            ));
        }
        Error::io_context(format!("updating {}", rc.display()), &err)
    })?;
    Ok(true)
}

/// Run `write` on `rc` opened for appending, creating it when missing. When
/// `write` fails, what it appended is cut off again, and a file this call
/// created is removed: the target when `rc` is a symlink.
fn append_or_undo(
    rc: &Path,
    write: impl FnOnce(&mut fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let missing = matches!(rc.try_exists(), Ok(false));
    let mut file = fs::OpenOptions::new().create(true).append(true).open(rc)?;
    let before = file.metadata().map(|meta| meta.len());
    let Err(err) = write(&mut file) else {
        return Ok(());
    };
    // Without the old length there is no safe place to cut.
    // Windows cuts through no append handle, and removes no file held open.
    drop(file);
    let undone = before.and_then(|len| {
        fs::OpenOptions::new().write(true).open(rc)?.set_len(len)?;
        if missing && len == 0 {
            fs::remove_file(fs::canonicalize(rc)?)?;
        }
        Ok(())
    });
    Err(match undone {
        Ok(()) => err,
        Err(undo) => std::io::Error::new(
            err.kind(),
            format!("{err}; part of the block may be left in the file: {undo}"),
        ),
    })
}

/// What an rc file holds of the GPY block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum BlockState {
    /// No start marker (or the file cannot be read).
    Missing,
    /// A start marker without a complete block after it.
    Incomplete,
    /// A complete block, with its body text.
    Present(String),
}

/// Classify the GPY block in `rc`.
pub(super) fn block_state(rc: &Path) -> BlockState {
    fs::read(rc).map_or(BlockState::Missing, |bytes| block_in(&bytes))
}

/// Classify the GPY block in the text of an rc file.
pub(super) fn block_in(bytes: &[u8]) -> BlockState {
    if !has_start(bytes) {
        return BlockState::Missing;
    }
    find_block(bytes)
        .and_then(|span| bytes.get(span.body_start..span.body_end))
        .map_or(BlockState::Incomplete, |body| {
            BlockState::Present(String::from_utf8_lossy(body).into_owned())
        })
}

/// Whether `rc` holds a [`BLOCK_START`] line. An unreadable file reports `false`.
pub(super) fn has_block(rc: &Path) -> bool {
    fs::read(rc).is_ok_and(|bytes| has_start(&bytes))
}

/// Make `rc` carry the block with `body`. A missing block is appended. A block
/// whose body is one of `legacy_bodies` has just its body lines replaced; every
/// other byte of the file stays. Any other body is left alone.
pub(super) fn ensure_block(
    rc: &Path,
    header: &str,
    body: &str,
    legacy_bodies: &[String],
) -> Result<BlockChange> {
    let raw = match fs::read(rc) {
        Ok(read) => Some(read),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => {
            return Err(Error::io_context(format!("reading {}", rc.display()), &err));
        }
    };
    let Some(bytes) = raw.as_deref().filter(|candidate| has_start(candidate)) else {
        return Ok(if append_block(rc, raw.as_deref(), header, body)? {
            BlockChange::Added
        } else {
            BlockChange::Unchanged
        });
    };
    let Some(span) = find_block(bytes) else {
        return Ok(BlockChange::Incomplete);
    };
    let (Some(head), Some(current), Some(tail)) = (
        bytes.get(..span.body_start),
        bytes.get(span.body_start..span.body_end),
        bytes.get(span.body_end..),
    ) else {
        return Ok(BlockChange::Unchanged);
    };
    if body_lines_match(current, body) {
        return Ok(BlockChange::Unchanged);
    }
    if !legacy_bodies
        .iter()
        .any(|legacy| body_lines_match(current, legacy))
    {
        return Ok(BlockChange::KeptEdited);
    }
    let eol: &[u8] = if current
        .split_inclusive(|byte| *byte == b'\n')
        .next()
        .is_some_and(|line| line.ends_with(b"\r\n"))
    {
        b"\r\n"
    } else {
        b"\n"
    };
    let mut updated = Vec::with_capacity(bytes.len().saturating_add(body.len()));
    updated.extend_from_slice(head);
    for line in body.split('\n') {
        updated.extend_from_slice(line.as_bytes());
        updated.extend_from_slice(eol);
    }
    updated.extend_from_slice(tail);
    crate::fs_util::write_atomically(rc, &updated)
        .map_err(|err| Error::io_context(format!("rewriting {}", rc.display()), &err))?;
    Ok(BlockChange::Upgraded)
}

/// Whether the block body `current` holds the lines of `body`, ignoring each
/// line's `\r\n` or `\n` ending so a CRLF file matches.
pub(super) fn body_lines_match(current: &[u8], body: &str) -> bool {
    let mut have = current.split_inclusive(|byte| *byte == b'\n').map(trim_eol);
    let mut want = body.split('\n').map(str::as_bytes);
    loop {
        match (have.next(), want.next()) {
            (None, None) => return true,
            (Some(left), Some(right)) if left == right => {}
            _ => return false,
        }
    }
}

/// Remove every complete `gpy-init` block from `rc`, with the blank line (or,
/// for a block that ends a file lacking a trailing newline, the newline) that
/// [`append_block`] put before it, so the file returns to its pre-setup bytes.
/// Works on bytes, so any encoding is edited correctly. Orphaned markers stay
/// in place and are reported. A file tagged [`CREATED_NOTE`] that is left
/// empty is deleted; a symlink to it is the user's and stays, dangling as it
/// did before setup created the file.
///
/// The file is replaced atomically. Where the rename is refused (a bind-mounted
/// file, a writable file in a read-only directory) the same bytes are written
/// in place instead.
///
/// # Errors
/// Fails, naming `rc`, when it cannot be read, rewritten or deleted.
pub(super) fn remove_blocks(rc: &Path) -> Result<RemoveOutcome> {
    let bytes =
        fs::read(rc).map_err(|err| Error::io_context(format!("reading {}", rc.display()), &err))?;
    let stripped = strip_blocks(&bytes);
    let mut outcome = stripped.outcome;
    if !outcome.removed {
        return Ok(outcome);
    }
    if stripped.created && stripped.bytes.iter().all(u8::is_ascii_whitespace) {
        let file = if rc.is_symlink() {
            fs::canonicalize(rc)
        } else {
            Ok(rc.to_path_buf())
        }
        .and_then(|file| fs::remove_file(&file).map(|()| file))
        .map_err(|err| Error::io_context(format!("removing {}", rc.display()), &err))?;
        outcome.deleted_file = Some(file);
        return Ok(outcome);
    }
    let rewrite_error =
        |err: &std::io::Error| Error::io_context(format!("rewriting {}", rc.display()), err);
    match crate::fs_util::write_atomically(rc, &stripped.bytes) {
        Ok(()) => {}
        Err(err)
            if matches!(
                err.kind(),
                ErrorKind::PermissionDenied | ErrorKind::ResourceBusy | ErrorKind::CrossesDevices
            ) =>
        {
            fs::write(rc, &stripped.bytes).map_err(|write_err| rewrite_error(&write_err))?;
        }
        Err(err) => return Err(rewrite_error(&err)),
    }
    Ok(outcome)
}

/// `text` without its complete blocks, and what was seen on the way.
struct Stripped {
    bytes: Vec<u8>,
    /// `removed`, `unmatched_start` and `unmatched_end` are set; `deleted_file` is not.
    outcome: RemoveOutcome,
    created: bool,
}

/// Cut every complete block out of `text`; see [`remove_blocks`].
fn strip_blocks(text: &[u8]) -> Stripped {
    let lines: Vec<&[u8]> = text.split_inclusive(|byte| *byte == b'\n').collect();
    let mut cut = vec![false; lines.len()];
    let mut chomp: Vec<Option<&[u8]>> = vec![None; lines.len()];
    let mut found = Stripped {
        bytes: Vec::with_capacity(text.len()),
        outcome: RemoveOutcome::default(),
        created: false,
    };
    let mut open: Option<usize> = None;
    for (index, line) in lines.iter().enumerate() {
        let marker = trim_eol(line);
        if marker == BLOCK_START.as_bytes() {
            // A second start before any end orphans the first.
            found.outcome.unmatched_start |= open.is_some();
            open = Some(index);
        } else if marker == BLOCK_END.as_bytes() {
            let Some(start) = open.take() else {
                found.outcome.unmatched_end = true;
                continue;
            };
            found.outcome.removed = true;
            found.created |= lines
                .get(start.saturating_add(1)..index)
                .and_then(|inner| inner.first())
                .is_some_and(|header| trim_eol(header).ends_with(CREATED_NOTE.as_bytes()));
            let ends_file = index.saturating_add(1) == lines.len();
            mark_block(&lines, start, index, ends_file, &mut cut, &mut chomp);
        }
    }
    found.outcome.unmatched_start |= open.is_some();
    for ((line, skipped), chomped) in lines.iter().zip(&cut).zip(&chomp) {
        if *skipped {
            continue;
        }
        let keep = chomped
            .and_then(|eol| line.strip_suffix(eol))
            .unwrap_or(*line);
        found.bytes.extend_from_slice(keep);
    }
    found
}

/// Flag the block `start..=end` for removal, plus the line before it that
/// [`append_block`] added: a blank line, or the newline of a last line that
/// had none when the block ends the file. That line ends the way the start
/// marker does, so a file converted to CRLF after setup loses its `\r\n`.
fn mark_block<'text>(
    lines: &[&'text [u8]],
    start: usize,
    end: usize,
    ends_file: bool,
    cut: &mut [bool],
    chomp: &mut [Option<&'text [u8]>],
) {
    let count = end.saturating_sub(start).saturating_add(1);
    for flag in cut.iter_mut().skip(start).take(count) {
        *flag = true;
    }
    let Some(previous) = start.checked_sub(1) else {
        return;
    };
    if cut.get(previous) != Some(&false) {
        return;
    }
    let Some(marker) = lines.get(start) else {
        return;
    };
    let eol = marker.get(trim_eol(marker).len()..).unwrap_or_default();
    if lines.get(previous).is_some_and(|line| *line == eol) {
        if let Some(flag) = cut.get_mut(previous) {
            *flag = true;
        }
    } else if ends_file && let Some(flag) = chomp.get_mut(previous) {
        *flag = Some(eol);
    }
}

/// `line` without its trailing `\n` and `\r`.
fn trim_eol(line: &[u8]) -> &[u8] {
    let without_lf = line.strip_suffix(b"\n").unwrap_or(line);
    without_lf.strip_suffix(b"\r").unwrap_or(without_lf)
}

/// Whether any line of `text` is the [`BLOCK_START`] marker.
pub(super) fn has_start(text: &[u8]) -> bool {
    text.split(|byte| *byte == b'\n')
        .any(|line| trim_eol(line) == BLOCK_START.as_bytes())
}

/// The first complete block in `text`: a start marker, a `# ` header line, body
/// lines, then the end marker. `None` when there is no such block.
fn find_block(text: &[u8]) -> Option<BlockSpan> {
    enum Stage {
        Seek,
        Header,
        Body,
    }
    let mut stage = Stage::Seek;
    let mut position = 0usize;
    let mut body_start = 0usize;
    for raw in text.split_inclusive(|byte| *byte == b'\n') {
        let line_start = position;
        position = position.saturating_add(raw.len());
        let line = trim_eol(raw);
        match stage {
            Stage::Seek => {
                if line == BLOCK_START.as_bytes() {
                    stage = Stage::Header;
                }
            }
            Stage::Header => {
                if !line.starts_with(b"# ") {
                    return None;
                }
                body_start = position;
                stage = Stage::Body;
            }
            Stage::Body => {
                if line == BLOCK_END.as_bytes() {
                    return Some(BlockSpan {
                        body_start,
                        body_end: line_start,
                    });
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEGACY: &str = "source \"/x/gpy.bash\"";
    const CURRENT: &str = "case $- in\n    *i*) source \"/x/gpy.bash\" ;;\nesac";

    fn legacy() -> Vec<String> {
        vec![LEGACY.to_owned()]
    }

    #[test]
    fn append_block_is_idempotent_and_tags_created_files() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");

        assert!(append_block(&rc, fs::read(&rc).ok().as_deref(), "hdr", "body").unwrap());
        assert!(!append_block(&rc, fs::read(&rc).ok().as_deref(), "hdr", "body").unwrap());

        let text = fs::read_to_string(&rc).unwrap();
        assert_eq!(text.matches(BLOCK_START).count(), 1);
        assert!(text.contains("# hdr (gpy-created-file)"), "{text}");
    }

    /// A disk that fills up mid-write takes part of the block, then fails.
    fn write_half_then_fail(file: &mut fs::File) -> std::io::Result<()> {
        use std::io::Write as _;
        file.write_all(BLOCK_START.as_bytes())?;
        Err(ErrorKind::StorageFull.into())
    }

    #[test]
    fn a_write_that_fails_halfway_leaves_the_file_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        fs::write(&rc, "export A=1\n").unwrap();

        let err = append_or_undo(&rc, write_half_then_fail).unwrap_err();

        assert_eq!(err.kind(), ErrorKind::StorageFull);
        assert_eq!(fs::read_to_string(&rc).unwrap(), "export A=1\n");
    }

    #[test]
    fn a_write_that_fails_halfway_leaves_no_file_it_created() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");

        append_or_undo(&rc, write_half_then_fail).unwrap_err();

        assert!(!rc.exists());
    }

    #[test]
    fn append_block_uses_the_line_endings_of_a_crlf_file() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        fs::write(&rc, b"export A=1\r\nexport B=2\r\n").unwrap();

        assert!(append_block(&rc, fs::read(&rc).ok().as_deref(), "hdr", "one\ntwo").unwrap());

        let bytes = fs::read(&rc).unwrap();
        let bare_lf = bytes
            .iter()
            .enumerate()
            .filter(|(at, byte)| {
                **byte == b'\n' && at.checked_sub(1).and_then(|p| bytes.get(p)) != Some(&b'\r')
            })
            .count();
        assert_eq!(bare_lf, 0, "no bare LF in a CRLF file: {bytes:?}");
        assert_eq!(
            block_state(&rc),
            BlockState::Present("one\r\ntwo\r\n".to_owned())
        );
        assert_eq!(
            ensure_block(&rc, "hdr", "one\ntwo", &[]).unwrap(),
            BlockChange::Unchanged
        );
        remove_blocks(&rc).unwrap();
        assert_eq!(fs::read(&rc).unwrap(), b"export A=1\r\nexport B=2\r\n");
    }

    #[test]
    fn append_block_keeps_existing_content_and_skips_the_created_tag() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        fs::write(&rc, "export A=1\n").unwrap();

        assert!(append_block(&rc, fs::read(&rc).ok().as_deref(), "hdr", "body").unwrap());

        let text = fs::read_to_string(&rc).unwrap();
        assert!(text.starts_with("export A=1\n"));
        assert!(!text.contains("gpy-created-file"));
    }

    #[test]
    fn ensure_block_appends_then_leaves_the_current_block_alone() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");

        assert_eq!(
            ensure_block(&rc, "hdr", CURRENT, &legacy()).unwrap(),
            BlockChange::Added
        );
        let first = fs::read(&rc).unwrap();
        assert_eq!(
            ensure_block(&rc, "hdr", CURRENT, &legacy()).unwrap(),
            BlockChange::Unchanged
        );
        assert_eq!(fs::read(&rc).unwrap(), first);
    }

    #[test]
    fn ensure_block_upgrades_a_legacy_body_and_keeps_surrounding_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        let before = "export A=1\r\n\n# >>> gpy-init >>>\n# GPY shell integration\n";
        let after = "# <<< gpy-init <<<\nalias b=2";
        fs::write(&rc, format!("{before}{LEGACY}\n{after}")).unwrap();

        let change = ensure_block(&rc, "hdr", CURRENT, &legacy()).unwrap();

        assert_eq!(change, BlockChange::Upgraded);
        assert_eq!(
            fs::read_to_string(&rc).unwrap(),
            format!("{before}{CURRENT}\n{after}")
        );
    }

    #[test]
    fn append_block_appends_to_a_non_utf8_file() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        let original = b"export A=1 # caf\xe9\n";
        fs::write(&rc, original).unwrap();

        let change = ensure_block(&rc, "hdr", CURRENT, &legacy()).unwrap();

        assert_eq!(change, BlockChange::Added);
        let bytes = fs::read(&rc).unwrap();
        assert!(bytes.starts_with(original));
        assert_eq!(
            bytes
                .split(|byte| *byte == b'\n')
                .filter(|line| *line == BLOCK_START.as_bytes())
                .count(),
            1
        );
    }

    #[test]
    fn ensure_block_treats_a_crlf_current_block_as_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        let text = format!(
            "export A=1\r\n{BLOCK_START}\r\n# hdr\r\n{}\r\n{BLOCK_END}\r\n",
            CURRENT.replace('\n', "\r\n")
        );
        fs::write(&rc, &text).unwrap();

        let change = ensure_block(&rc, "hdr", CURRENT, &legacy()).unwrap();

        assert_eq!(change, BlockChange::Unchanged);
        assert_eq!(fs::read(&rc).unwrap(), text.as_bytes());
    }

    #[test]
    fn ensure_block_upgrades_a_crlf_legacy_block_keeping_crlf() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        let head = format!("export A=1\r\n{BLOCK_START}\r\n# hdr\r\n");
        let tail = format!("{BLOCK_END}\r\nalias b=2\r\n");
        fs::write(&rc, format!("{head}{LEGACY}\r\n{tail}")).unwrap();

        let change = ensure_block(&rc, "hdr", CURRENT, &legacy()).unwrap();

        assert_eq!(change, BlockChange::Upgraded);
        assert_eq!(
            fs::read(&rc).unwrap(),
            format!("{head}{}\r\n{tail}", CURRENT.replace('\n', "\r\n")).into_bytes()
        );
    }

    #[test]
    #[cfg(unix)]
    fn ensure_block_writes_through_a_symlinked_rc_file() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("real_rc");
        let link = dir.path().join("rc");
        fs::write(
            &target,
            format!("# >>> gpy-init >>>\n# hdr\n{LEGACY}\n# <<< gpy-init <<<\n"),
        )
        .unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let change = ensure_block(&link, "hdr", CURRENT, &legacy()).unwrap();

        assert_eq!(change, BlockChange::Upgraded);
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert!(fs::read_to_string(&target).unwrap().contains(CURRENT));
        let mode = fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn ensure_block_reports_an_edited_block() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        let text = "# >>> gpy-init >>>\n# hdr\nsource \"/x/gpy.bash\" # mine\n# <<< gpy-init <<<\n";
        fs::write(&rc, text).unwrap();

        let change = ensure_block(&rc, "hdr", CURRENT, &legacy()).unwrap();

        assert_eq!(change, BlockChange::KeptEdited);
        assert_eq!(fs::read_to_string(&rc).unwrap(), text);
    }

    #[test]
    fn ensure_block_reports_an_orphaned_start_as_incomplete() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        let text = "export A=1\n# >>> gpy-init >>>\n# hdr\nsource \"/x/gpy.bash\"\n";
        fs::write(&rc, text).unwrap();

        let change = ensure_block(&rc, "hdr", CURRENT, &legacy()).unwrap();

        assert_eq!(change, BlockChange::Incomplete);
        assert_eq!(fs::read_to_string(&rc).unwrap(), text);
        assert_eq!(block_state(&rc), BlockState::Incomplete);
    }

    #[test]
    fn block_state_returns_the_body_of_a_complete_block() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        assert_eq!(block_state(&rc), BlockState::Missing);
        append_block(&rc, None, "hdr", "source \"/x/gpy.zsh\"").unwrap();
        assert_eq!(
            block_state(&rc),
            BlockState::Present("source \"/x/gpy.zsh\"\n".to_owned())
        );
    }

    #[test]
    fn append_block_error_names_the_rc_file() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        fs::create_dir_all(&rc).unwrap();

        let err = append_block(&rc, Some(b"x\n"), "hdr", "body").unwrap_err();

        let message = crate::error::user_message(&err);
        assert!(message.contains(&rc.display().to_string()), "{message}");
    }

    #[test]
    #[cfg(unix)]
    fn ensure_block_keeps_the_original_when_the_directory_is_read_only() {
        use std::os::unix::fs::PermissionsExt;

        if nix::unistd::Uid::effective().is_root() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        let text = format!("# >>> gpy-init >>>\n# hdr\n{LEGACY}\n# <<< gpy-init <<<\n");
        fs::write(&rc, &text).unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o555)).unwrap();

        let result = ensure_block(&rc, "hdr", CURRENT, &legacy());
        let after = fs::read_to_string(&rc).unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();

        assert!(result.is_err(), "a read-only directory must fail the write");
        assert_eq!(after, text);
    }

    const BLOCK: &str = "# >>> gpy-init >>>\n# hdr\nbody\n# <<< gpy-init <<<\n";

    #[test]
    fn remove_blocks_round_trips_append_block() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        fs::write(&rc, "export A=1\n").unwrap();
        append_block(&rc, fs::read(&rc).ok().as_deref(), "hdr", "body").unwrap();

        let outcome = remove_blocks(&rc).unwrap();

        assert!(outcome.removed && outcome.deleted_file.is_none());
        assert_eq!(fs::read(&rc).unwrap(), b"export A=1\n");
    }

    #[test]
    fn remove_blocks_round_trips_append_block_on_a_file_without_a_trailing_newline() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        fs::write(&rc, "export A=1").unwrap();
        append_block(&rc, fs::read(&rc).ok().as_deref(), "hdr", "body").unwrap();

        remove_blocks(&rc).unwrap();

        assert_eq!(fs::read(&rc).unwrap(), b"export A=1");
    }

    /// An editor converted the whole file to CRLF after setup, the block and
    /// the line ending `append_block` put before it included.
    #[test]
    fn remove_blocks_round_trips_append_block_on_a_file_converted_to_crlf() {
        let to_crlf = |bytes: &[u8]| {
            String::from_utf8_lossy(bytes)
                .replace("\r\n", "\n")
                .replace('\n', "\r\n")
        };
        for (original, appended_after) in [
            ("export A=1\r\n", ""),
            ("export A=1", ""),
            ("export A=1\r\n", "alias b=2\r\n"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let rc = dir.path().join("rc");
            fs::write(&rc, original).unwrap();
            append_block(&rc, fs::read(&rc).ok().as_deref(), "hdr", "body").unwrap();
            let converted = format!("{}{appended_after}", to_crlf(&fs::read(&rc).unwrap()));
            fs::write(&rc, converted).unwrap();

            remove_blocks(&rc).unwrap();

            assert_eq!(
                String::from_utf8(fs::read(&rc).unwrap()).unwrap(),
                format!("{original}{appended_after}"),
                "{original:?} + {appended_after:?}"
            );
        }
    }

    #[test]
    fn remove_blocks_reports_an_orphaned_start() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        let text = "a\n# >>> gpy-init >>>\n# hdr\nb\n";
        fs::write(&rc, text).unwrap();

        let outcome = remove_blocks(&rc).unwrap();

        assert!(!outcome.removed && outcome.unmatched_start && !outcome.unmatched_end);
        assert_eq!(fs::read_to_string(&rc).unwrap(), text);
    }

    #[test]
    fn remove_blocks_reports_a_second_start_as_orphaning_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        fs::write(&rc, format!("# >>> gpy-init >>>\nx\n\n{BLOCK}")).unwrap();

        let outcome = remove_blocks(&rc).unwrap();

        assert!(outcome.removed && outcome.unmatched_start);
        assert_eq!(fs::read_to_string(&rc).unwrap(), "# >>> gpy-init >>>\nx\n");
    }

    #[test]
    fn remove_blocks_deletes_a_created_file_left_empty() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        append_block(&rc, fs::read(&rc).ok().as_deref(), "hdr", "body").unwrap();

        let outcome = remove_blocks(&rc).unwrap();

        assert!(outcome.removed);
        assert_eq!(outcome.deleted_file.as_deref(), Some(rc.as_path()));
        assert!(!rc.exists());
    }

    #[test]
    fn remove_blocks_keeps_a_missing_trailing_newline() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        fs::write(&rc, format!("p\n\n{BLOCK}last")).unwrap();

        remove_blocks(&rc).unwrap();

        assert_eq!(fs::read_to_string(&rc).unwrap(), "p\nlast");
    }

    #[test]
    fn remove_blocks_edits_a_non_utf8_file_byte_for_byte() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        let mut bytes = b"# caf\xe9\n\n".to_vec();
        bytes.extend_from_slice(BLOCK.as_bytes());
        bytes.extend_from_slice(b"tail \xff\n");
        fs::write(&rc, &bytes).unwrap();

        remove_blocks(&rc).unwrap();

        assert_eq!(fs::read(&rc).unwrap(), b"# caf\xe9\ntail \xff\n");
    }

    #[test]
    fn remove_blocks_names_the_path_when_the_file_cannot_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        fs::create_dir_all(&rc).unwrap();

        let err = remove_blocks(&rc).unwrap_err();

        let message = crate::error::user_message(&err);
        assert!(message.contains(&rc.display().to_string()), "{message}");
    }

    #[test]
    #[cfg(unix)]
    fn remove_blocks_falls_back_to_an_in_place_write_when_rename_is_refused() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        if nix::unistd::Uid::effective().is_root() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("rc");
        fs::write(&rc, format!("keep\n\n{BLOCK}")).unwrap();
        let inode = fs::metadata(&rc).unwrap().ino();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o555)).unwrap();

        let result = remove_blocks(&rc);
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();

        assert!(result.unwrap().removed);
        assert_eq!(fs::read_to_string(&rc).unwrap(), "keep\n");
        assert_eq!(fs::metadata(&rc).unwrap().ino(), inode);
    }
}
