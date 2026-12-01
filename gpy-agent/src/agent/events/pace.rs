//! Per-repository pacing of the reconcile scan.
//!
//! The reconcile scan exists to catch changes the watcher missed. A
//! repository whose working tree is watched, and whose reconcile scans keep
//! finding nothing new, is scanned on every second, then fourth tick, up to
//! a cap, instead of on every tick. A reported change, or a scan that finds
//! something, puts it back on every tick.

use crate::sync_ext::MutexExt;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// One repository's pace.
#[derive(Clone, Copy, Default)]
struct Pace {
    /// Ticks from one scan to the next; 0 and 1 both mean every tick.
    stride: u32,
    /// Ticks still to skip before the next scan.
    skip: u32,
    /// Changes reported so far; a scan that raced a report must not back off.
    reports: u64,
}

/// Which watched repositories each reconcile tick scans.
#[derive(Default)]
pub struct ReconcilePace {
    /// Repositories that were reported on or backed off; absent means every tick.
    repos: Mutex<HashMap<PathBuf, Pace>>,
}

impl ReconcilePace {
    /// The `roots` to scan on this tick, which counts as one tick for each
    /// of them. A root `may_back_off` rejects (no live working-tree watch)
    /// is always due. Roots no longer listed are forgotten.
    pub(in crate::agent) fn due(
        &self,
        roots: Vec<PathBuf>,
        may_back_off: impl Fn(&Path) -> bool,
    ) -> Vec<PathBuf> {
        let mut repos = self.repos.lock_or_recover();
        repos.retain(|root, _| roots.contains(root));
        roots
            .into_iter()
            .filter(|root| {
                let Some(pace) = repos.get_mut(root) else {
                    return true;
                };
                if !may_back_off(root) {
                    pace.stride = 0;
                    pace.skip = 0;
                    return true;
                }
                if pace.skip == 0 {
                    return true;
                }
                pace.skip = pace.skip.saturating_sub(1);
                false
            })
            .collect()
    }

    /// The reports seen for `root` so far, taken before a scan of it starts
    /// and handed back to [`Self::scanned`].
    pub(in crate::agent) fn reports(&self, root: &Path) -> u64 {
        self.repos
            .lock_or_recover()
            .get(root)
            .map_or(0, |pace| pace.reports)
    }

    /// Record a reconcile scan of `root`. A scan that found nothing new,
    /// with no change reported since `reports_before`, doubles the root's
    /// stride up to `max_stride` ticks; any other puts it on every tick.
    pub(in crate::agent) fn scanned(
        &self,
        root: &Path,
        unchanged: bool,
        reports_before: u64,
        max_stride: u32,
    ) {
        let mut repos = self.repos.lock_or_recover();
        let pace = repos.entry(root.to_path_buf()).or_default();
        if unchanged && pace.reports == reports_before {
            pace.stride = pace.stride.max(1).saturating_mul(2).min(max_stride);
            pace.skip = pace.stride.saturating_sub(1);
        } else {
            pace.stride = 0;
            pace.skip = 0;
        }
    }

    /// A change was reported in `root`: scan it on the next tick, and on
    /// every tick until its scans find nothing again.
    pub(super) fn reported(&self, root: &Path) {
        let mut repos = self.repos.lock_or_recover();
        let pace = repos.entry(root.to_path_buf()).or_default();
        pace.stride = 0;
        pace.skip = 0;
        pace.reports = pace.reports.saturating_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX_STRIDE: u32 = 6;

    fn repo() -> PathBuf {
        PathBuf::from("/repo")
    }

    /// Run `ticks` ticks over one watched repository whose scans all find
    /// nothing; returns the ticks (from 1) that scanned it.
    fn quiet_ticks(pace: &ReconcilePace, ticks: u32, max_stride: u32) -> Vec<u32> {
        (1..=ticks)
            .filter(|_| {
                let due = pace.due(vec![repo()], |_| true);
                for root in &due {
                    let before = pace.reports(root);
                    pace.scanned(root, true, before, max_stride);
                }
                !due.is_empty()
            })
            .collect()
    }

    #[test]
    fn quiet_repository_backs_off_by_doubling_up_to_the_cap() {
        let pace = ReconcilePace::default();

        // Strides 2, 4, then the cap of 6.
        assert_eq!(
            quiet_ticks(&pace, 25, MAX_STRIDE),
            vec![1, 3, 7, 13, 19, 25]
        );
    }

    #[test]
    fn stride_of_one_never_backs_off() {
        let pace = ReconcilePace::default();

        assert_eq!(quiet_ticks(&pace, 4, 1), vec![1, 2, 3, 4]);
    }

    #[test]
    fn reported_change_scans_on_the_next_tick_and_restarts_the_backoff() {
        let pace = ReconcilePace::default();
        assert_eq!(quiet_ticks(&pace, 7, MAX_STRIDE), vec![1, 3, 7]);

        pace.reported(&repo());

        // Due at once, then strides 2 and 4 again, not the 6 it had reached.
        assert_eq!(quiet_ticks(&pace, 7, MAX_STRIDE), vec![1, 3, 7]);
    }

    #[test]
    fn scan_that_found_a_change_keeps_the_repository_on_every_tick() {
        let pace = ReconcilePace::default();
        assert_eq!(quiet_ticks(&pace, 3, MAX_STRIDE), vec![1, 3]);

        assert_eq!(pace.due(vec![repo()], |_| true), Vec::<PathBuf>::new());
        assert_eq!(pace.due(vec![repo()], |_| true), Vec::<PathBuf>::new());
        assert_eq!(pace.due(vec![repo()], |_| true), Vec::<PathBuf>::new());
        assert_eq!(pace.due(vec![repo()], |_| true), vec![repo()]);
        pace.scanned(&repo(), false, pace.reports(&repo()), MAX_STRIDE);

        assert_eq!(pace.due(vec![repo()], |_| true), vec![repo()]);
    }

    #[test]
    fn report_during_a_scan_cancels_its_backoff() {
        let pace = ReconcilePace::default();
        assert_eq!(pace.due(vec![repo()], |_| true), vec![repo()]);
        let before = pace.reports(&repo());

        pace.reported(&repo());
        pace.scanned(&repo(), true, before, MAX_STRIDE);

        assert_eq!(pace.due(vec![repo()], |_| true), vec![repo()]);
    }

    #[test]
    fn repository_without_a_live_watch_is_due_on_every_tick() {
        let pace = ReconcilePace::default();
        assert_eq!(quiet_ticks(&pace, 3, MAX_STRIDE), vec![1, 3]);

        // The watch degraded while the repository was backed off.
        assert_eq!(pace.due(vec![repo()], |_| false), vec![repo()]);
        assert_eq!(pace.due(vec![repo()], |_| false), vec![repo()]);
    }

    #[test]
    fn repositories_pace_independently_and_unlisted_ones_are_forgotten() {
        let pace = ReconcilePace::default();
        let other = PathBuf::from("/other");
        let both = || vec![repo(), other.clone()];

        assert_eq!(pace.due(both(), |_| true), both());
        pace.scanned(&repo(), true, 0, MAX_STRIDE);
        pace.scanned(&other, false, 0, MAX_STRIDE);
        assert_eq!(pace.due(both(), |_| true), vec![other.clone()]);

        // `/repo` left the watched set and came back: its backoff is gone.
        assert_eq!(pace.due(vec![other.clone()], |_| true), vec![other]);
        assert_eq!(pace.due(vec![repo()], |_| true), vec![repo()]);
    }
}
