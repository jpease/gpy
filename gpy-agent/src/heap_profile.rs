//! Opt-in heap profiling of the daemon (`--features heap-profile`).
//!
//! The build routes every allocation through DHAT's allocator. The daemon
//! records from its start and writes `dhat-heap-<pid>.json` to the cache root
//! when it stops: load it in DHAT's viewer, or let
//! `just profile-agent --mode heap` produce and summarize one.

/// Records the size and backtrace of every allocation while a
/// [`dhat::Profiler`] lives; passes through to the system allocator otherwise.
#[global_allocator]
static ALLOCATOR: dhat::Alloc = dhat::Alloc;

/// Start recording. The profile is written when the returned guard drops;
/// `None` when there is no cache root to write it to.
pub(crate) fn start() -> Option<dhat::Profiler> {
    let file = format!("dhat-heap-{}.json", std::process::id());
    let path = crate::paths::cache_root()?.join(file);
    Some(dhat::Profiler::builder().file_name(path).build())
}
