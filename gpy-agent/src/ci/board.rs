//! What is known about CI: the commit each repository has checked out, the
//! result per repository and commit, and when to ask again.
//!
//! Results are kept apart from the git status cache, so a git scan cannot
//! overwrite one, and are looked up by the commit the latest scan saw, so a
//! result never shows for another commit. Pure bookkeeping: callers pass the
//! time in, and nothing here runs a process.

use super::{CiState, QueryError};
use crate::cache::bounded::{CI_RESULT_CAPACITY, GIT_STATUS_CACHE_CAPACITY, evict_to_capacity};
use crate::git::CompleteStatus;
use crate::sync_ext::MutexExt;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How often a commit with checks still running is asked about.
const RUNNING_INTERVAL: Duration = Duration::from_secs(20);

/// How often an unchanged finished result is checked again, for a re-run. A
/// result new since the last change is first checked sooner, from
/// [`RUNNING_INTERVAL`] doubling up to this: workflows can start late.
const SETTLED_INTERVAL: Duration = Duration::from_mins(5);

/// How old a finished result must be for a prompt drawn over it to ask again.
const LOOK_INTERVAL: Duration = Duration::from_mins(1);

/// First wait after "no result": a pipeline appears seconds after a push.
/// Doubles up to [`SETTLED_INTERVAL`].
const NO_RESULT_DELAY: Duration = Duration::from_secs(10);

/// First wait after a failed query (offline, rate-limited, timed out).
/// Doubles up to [`FAILURE_DELAY_MAX`].
const FAILURE_DELAY: Duration = Duration::from_secs(30);

/// Longest wait after repeated failures.
const FAILURE_DELAY_MAX: Duration = Duration::from_mins(30);

/// Most queries running at once, over all repositories, so hung clients hold
/// at most this many threads.
const MAX_JOBS: usize = 4;

/// A commit id as git prints it: 40 or 64 lowercase hex digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct CommitId(String);

impl CommitId {
    pub(super) fn parse(text: &str) -> Option<Self> {
        (matches!(text.len(), 40 | 64)
            && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
        .then(|| Self(text.to_owned()))
    }

    /// The hex digits.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// What a full git scan saw checked out, and where its upstream stood.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Checkout {
    commit: CommitId,
    /// `None` when `HEAD` is detached.
    branch: Option<String>,
    upstream: Option<String>,
    ahead: u32,
    behind: u32,
}

impl Checkout {
    /// `None` for an unborn branch.
    fn of(scan: &CompleteStatus) -> Option<Self> {
        let status = &scan.status;
        Some(Self {
            commit: CommitId::parse(scan.head.as_deref()?)?,
            branch: (!status.detached).then(|| status.branch.clone()),
            upstream: scan.upstream.clone(),
            ahead: status.ahead,
            behind: status.behind,
        })
    }
}

/// The newest checkout seen in one repository.
struct Repo {
    checkout: Option<Checkout>,
    /// When the scan that saw it started; an older scan never replaces it.
    scanned: Instant,
}

/// The result for one commit of one repository.
struct Record {
    state: Option<CiState>,
    /// When to ask next.
    due: Instant,
    /// Answers in a row with the same state since the last change.
    streak: u32,
    /// When the last answer arrived.
    answered: Option<Instant>,
    /// The last query failed.
    failed: bool,
    /// The query in flight.
    job: Option<u64>,
    /// Something changed while a query was in flight: ask again at once.
    again: bool,
    /// Use recency, for eviction.
    tick: u64,
}

impl Record {
    const fn new(due: Instant) -> Self {
        Self {
            state: None,
            due,
            streak: 0,
            answered: None,
            failed: false,
            job: None,
            again: false,
            tick: 0,
        }
    }

    /// Ask again at once, with the back-off forgotten.
    const fn renew(&mut self, now: Instant) {
        self.due = now;
        self.streak = 0;
        self.again = self.job.is_some();
    }
}

#[derive(Default)]
struct Inner {
    repos: HashMap<PathBuf, Repo>,
    records: HashMap<(PathBuf, CommitId), Record>,
    tick: u64,
    next_job: u64,
    jobs: usize,
}

impl Inner {
    /// The record key of the commit checked out at `root`.
    fn key(&self, root: &Path) -> Option<(PathBuf, CommitId)> {
        let checkout = self.repos.get(root)?.checkout.as_ref()?;
        Some((root.to_path_buf(), checkout.commit.clone()))
    }

    fn shown(&self, root: &Path) -> Option<CiState> {
        self.records.get(&self.key(root)?)?.state
    }
}

/// The wait before the next query, after `streak` answers in a row with the
/// same state, the last of which ended as `outcome`.
fn next_delay(outcome: Result<Option<CiState>, QueryError>, streak: u32) -> Duration {
    let (first, longest) = match outcome {
        Ok(Some(CiState::Running)) => return RUNNING_INTERVAL,
        Ok(Some(_)) => (RUNNING_INTERVAL, SETTLED_INTERVAL),
        Ok(None) => (NO_RESULT_DELAY, SETTLED_INTERVAL),
        Err(_) => (FAILURE_DELAY, FAILURE_DELAY_MAX),
    };
    let doublings = streak.saturating_sub(1).min(16);
    first
        .saturating_mul(1_u32.checked_shl(doublings).unwrap_or(u32::MAX))
        .min(longest)
}

/// CI results and their schedule. Its lock is a leaf: nothing else is locked
/// while it is held, so the instant-prompt cache may read it under its own.
#[derive(Default)]
pub struct CiBoard {
    inner: Mutex<Inner>,
}

impl CiBoard {
    /// Take in a full scan of `root` that started at `started`. Call it before
    /// the scan's status is stored or published, so nothing renders the new
    /// status with the old commit's result. A new commit, branch or upstream
    /// position is due at once; an older scan than the one known is ignored.
    pub(crate) fn note_scan(
        &self,
        root: &Path,
        started: Instant,
        scan: &CompleteStatus,
        now: Instant,
    ) {
        let checkout = Checkout::of(scan);
        let mut guard = self.inner.lock_or_recover();
        let inner = &mut *guard;
        let known = inner.repos.get(root);
        if known.is_some_and(|repo| repo.scanned > started) {
            return;
        }
        let moved = known.is_none_or(|repo| repo.checkout != checkout);
        inner.tick = inner.tick.wrapping_add(1);
        if let Some(seen) = &checkout {
            let record = inner
                .records
                .entry((root.to_path_buf(), seen.commit.clone()))
                .or_insert_with(|| Record::new(now));
            record.tick = inner.tick;
            if moved {
                record.renew(now);
            }
        }
        inner.repos.insert(
            root.to_path_buf(),
            Repo {
                checkout,
                scanned: started,
            },
        );
        evict_to_capacity(&mut inner.repos, GIT_STATUS_CACHE_CAPACITY, |repo| {
            repo.scanned
        });
        evict_to_capacity(&mut inner.records, CI_RESULT_CAPACITY, |record| record.tick);
        drop(guard);
    }

    /// The result for the commit checked out at `root`.
    pub(crate) fn shown(&self, root: &Path) -> Option<CiState> {
        self.inner.lock_or_recover().shown(root)
    }

    /// A remote-tracking ref of `root` changed: a push or fetch may have
    /// started new checks, even where the scan sees no difference.
    pub(crate) fn remote_moved(&self, root: &Path, now: Instant) {
        let mut inner = self.inner.lock_or_recover();
        if let Some(record) = inner.key(root).and_then(|key| inner.records.get_mut(&key)) {
            record.renew(now);
        }
    }

    /// A prompt asked about `root`: a finished result older than
    /// [`LOOK_INTERVAL`] is due again, so a re-run shows while someone works.
    pub(crate) fn looked(&self, root: &Path, now: Instant) {
        let mut inner = self.inner.lock_or_recover();
        if let Some(record) = inner.key(root).and_then(|key| inner.records.get_mut(&key))
            && record.job.is_none()
            && record.state.is_some_and(|state| state != CiState::Running)
            && record
                .answered
                .is_some_and(|at| now.saturating_duration_since(at) >= LOOK_INTERVAL)
        {
            record.due = record.due.min(now);
        }
    }

    /// Repositories whose checked-out commit is due a query.
    pub(crate) fn due(&self, now: Instant) -> Vec<PathBuf> {
        let inner = self.inner.lock_or_recover();
        inner
            .repos
            .iter()
            .filter_map(|(root, repo)| {
                let commit = repo.checkout.as_ref()?.commit.clone();
                let record = inner.records.get(&(root.clone(), commit))?;
                (record.job.is_none() && record.due <= now).then(|| root.clone())
            })
            .collect()
    }

    /// Claim the query for the commit checked out at `root`, if one is due,
    /// none is in flight for it and fewer than [`MAX_JOBS`] are running.
    pub(crate) fn claim(self: &Arc<Self>, root: &Path, now: Instant) -> Option<Claim> {
        let mut guard = self.inner.lock_or_recover();
        let inner = &mut *guard;
        if inner.jobs >= MAX_JOBS {
            return None;
        }
        let checkout = inner.repos.get(root)?.checkout.as_ref()?;
        let branch = checkout.branch.clone();
        let key = (root.to_path_buf(), checkout.commit.clone());
        let record = inner
            .records
            .get_mut(&key)
            .filter(|record| record.job.is_none() && record.due <= now)?;
        let job = inner.next_job;
        record.job = Some(job);
        inner.next_job = job.wrapping_add(1);
        inner.jobs = inner.jobs.saturating_add(1);
        drop(guard);
        Some(Claim {
            board: Arc::clone(self),
            key,
            branch,
            job,
            finished: false,
        })
    }

    /// Forget every result and ask again: the CI settings changed. A query
    /// still in flight was asked under the old ones, and its answer is dropped.
    pub(crate) fn restart(&self, now: Instant) {
        let mut guard = self.inner.lock_or_recover();
        let inner = &mut *guard;
        inner.records.clear();
        for (root, repo) in &inner.repos {
            if let Some(checkout) = &repo.checkout {
                let key = (root.clone(), checkout.commit.clone());
                inner.records.insert(key, Record::new(now));
            }
        }
        drop(guard);
    }

    /// Record how the query `job` ended; whether the state shown changed.
    fn settle(
        &self,
        key: &(PathBuf, CommitId),
        job: u64,
        outcome: Result<Option<CiState>, QueryError>,
        now: Instant,
    ) -> bool {
        let mut guard = self.inner.lock_or_recover();
        let inner = &mut *guard;
        inner.jobs = inner.jobs.saturating_sub(1);
        let current = inner.key(&key.0).as_ref() == Some(key);
        let Some(record) = inner
            .records
            .get_mut(key)
            .filter(|record| record.job == Some(job))
        else {
            return false;
        };
        // One failed query keeps the result, so a hiccup does not blink the
        // icon; a second clears it, as an old answer may no longer be true.
        let failed = outcome.is_err();
        let state = match outcome {
            Ok(state) => state,
            Err(_) if !record.failed => record.state,
            Err(_) => None,
        };
        let changed = current && record.state != state;
        // Failures in a row, or answers in a row with the same state.
        let repeats = if failed {
            record.failed
        } else {
            !record.failed && record.state == state
        };
        record.streak = if repeats {
            record.streak.saturating_add(1)
        } else {
            1
        };
        record.failed = failed;
        record.state = state;
        record.answered = Some(now);
        record.job = None;
        if record.again {
            record.renew(now);
        } else {
            record.due = now
                .checked_add(next_delay(outcome, record.streak))
                .unwrap_or(now);
        }
        drop(guard);
        changed
    }
}

/// The right to run one query. Dropping it unfinished counts as a failed one.
pub(crate) struct Claim {
    board: Arc<CiBoard>,
    key: (PathBuf, CommitId),
    branch: Option<String>,
    job: u64,
    finished: bool,
}

impl Claim {
    /// The repository's canonical root.
    pub(crate) fn root(&self) -> &Path {
        &self.key.0
    }

    /// The commit to ask about.
    pub(crate) const fn commit(&self) -> &CommitId {
        &self.key.1
    }

    /// The branch checked out, `None` when detached.
    pub(crate) fn branch(&self) -> Option<&str> {
        self.branch.as_deref()
    }

    /// Record the answer; whether the state shown for the repository changed.
    pub(crate) fn finish(
        mut self,
        outcome: Result<Option<CiState>, QueryError>,
        now: Instant,
    ) -> bool {
        self.finished = true;
        self.board.settle(&self.key, self.job, outcome, now)
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if !self.finished {
            self.board
                .settle(&self.key, self.job, Err(QueryError::Spawn), Instant::now());
        }
    }
}

#[cfg(test)]
pub(crate) mod test_scan {
    use crate::git::{CompleteStatus, RepositoryState, RepositoryStatus};
    use std::collections::HashMap;

    /// A commit id of one repeated hex digit.
    pub(crate) fn commit(digit: char) -> String {
        std::iter::repeat_n(digit, 40).collect()
    }

    /// A clean scan of branch `main`, tracking `origin/main`, at `head`.
    pub(crate) fn scan(head: &str) -> CompleteStatus {
        CompleteStatus {
            status: RepositoryStatus {
                branch: "main".to_owned(),
                ahead: 0,
                behind: 0,
                ahead_capped: false,
                behind_capped: false,
                staged: 0,
                unstaged: 0,
                untracked: 0,
                conflicts: 0,
                state: RepositoryState::Clean,
                stash_count: 0,
                detached: false,
                stale_error: false,
                rebase_progress: None,
            },
            files: HashMap::new(),
            head: Some(head.to_owned()),
            upstream: Some("origin/main".to_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_scan::{commit, scan};
    use super::{CiBoard, MAX_JOBS, next_delay};
    use crate::ci::{CiState, QueryError};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    const ROOT: &str = "/repo";

    /// A board that has seen `head` checked out at [`ROOT`] at `now`.
    fn board_at(head: char, now: Instant) -> Arc<CiBoard> {
        let board = Arc::new(CiBoard::default());
        board.note_scan(Path::new(ROOT), now, &scan(&commit(head)), now);
        board
    }

    /// Run the due query at `now` with `outcome`.
    fn answer(board: &Arc<CiBoard>, outcome: Result<Option<CiState>, QueryError>, now: Instant) {
        board
            .claim(Path::new(ROOT), now)
            .expect("a query is due")
            .finish(outcome, now);
    }

    fn is_due(board: &CiBoard, now: Instant) -> bool {
        board.due(now) == [Path::new(ROOT)]
    }

    #[test]
    fn a_result_shows_only_while_its_commit_is_checked_out() {
        let now = Instant::now();
        let root = Path::new(ROOT);
        let board = board_at('a', now);
        answer(&board, Ok(Some(CiState::Passed)), now);
        assert_eq!(board.shown(root), Some(CiState::Passed));

        board.note_scan(root, now, &scan(&commit('b')), now);
        assert_eq!(board.shown(root), None, "a new commit has no result yet");

        let late = board.claim(root, now).expect("the new commit is due");
        board.note_scan(root, now, &scan(&commit('a')), now);
        assert!(
            !late.finish(Ok(Some(CiState::Failed)), now),
            "a result for a commit no longer checked out changes nothing shown"
        );
        assert_eq!(board.shown(root), Some(CiState::Passed));
        assert!(is_due(&board, now), "checking a commit out asks at once");
    }

    #[test]
    fn an_older_scan_does_not_bring_its_commit_back() {
        let started = Instant::now();
        let later = started + Duration::from_millis(5);
        let board = board_at('b', later);
        answer(&board, Ok(Some(CiState::Passed)), later);
        board.note_scan(Path::new(ROOT), started, &scan(&commit('a')), later);
        assert_eq!(board.shown(Path::new(ROOT)), Some(CiState::Passed));
    }

    #[test]
    fn an_unborn_branch_has_nothing_to_ask() {
        let now = Instant::now();
        let board = board_at('a', now);
        let mut unborn = scan("");
        unborn.head = None;
        board.note_scan(Path::new(ROOT), now, &unborn, now);
        assert_eq!(board.due(now), Vec::<PathBuf>::new());
        assert!(board.claim(Path::new(ROOT), now).is_none());
    }

    #[test]
    fn one_query_per_commit_and_a_bounded_number_overall() {
        let now = Instant::now();
        let board = Arc::new(CiBoard::default());
        let roots: Vec<String> = (0..=MAX_JOBS)
            .map(|index| format!("/repo{index}"))
            .collect();
        for root in &roots {
            board.note_scan(Path::new(root), now, &scan(&commit('a')), now);
        }
        let mut claims: Vec<_> = roots
            .iter()
            .filter_map(|root| board.claim(Path::new(root), now))
            .collect();
        assert_eq!(claims.len(), MAX_JOBS);
        let first = claims.swap_remove(0);
        let first_root = first.root().to_path_buf();
        assert!(board.claim(&first_root, now).is_none(), "already in flight");
        drop(first);
        assert!(board.claim(&first_root, now).is_none(), "backs off");
        assert!(
            roots
                .last()
                .is_some_and(|root| board.claim(Path::new(root), now).is_some()),
            "a dropped claim frees its slot"
        );
    }

    #[test]
    fn a_moved_upstream_asks_at_once_even_with_a_query_in_flight() {
        let now = Instant::now();
        let root = Path::new(ROOT);
        let board = board_at('a', now);
        answer(&board, Ok(None), now);
        assert!(!is_due(&board, now));

        let mut pushed = scan(&commit('a'));
        pushed.status.ahead = 1;
        board.note_scan(root, now, &pushed, now);
        assert!(is_due(&board, now), "the ahead count moved");

        let claim = board.claim(root, now).expect("due");
        pushed.upstream = Some("fork/main".to_owned());
        board.note_scan(root, now, &pushed, now);
        claim.finish(Ok(None), now);
        assert!(is_due(&board, now), "the answer predates the push");

        answer(&board, Ok(None), now);
        board.note_scan(root, now, &pushed, now);
        assert!(!is_due(&board, now), "an unchanged scan asks nothing");
    }

    #[test]
    fn waits_follow_the_outcome() {
        let secs = Duration::from_secs;
        for (outcome, streak, expected) in [
            (Ok(Some(CiState::Running)), 9, secs(20)),
            (Ok(Some(CiState::Passed)), 1, secs(20)),
            (Ok(Some(CiState::Passed)), 4, secs(160)),
            (Ok(Some(CiState::Failed)), 5, secs(300)),
            (Ok(None), 1, secs(10)),
            (Ok(None), 2, secs(20)),
            (Ok(None), 40, secs(300)),
            (Err(QueryError::Refused), 1, secs(30)),
            (Err(QueryError::TimedOut), 3, secs(120)),
            (Err(QueryError::Refused), 40, secs(1800)),
        ] {
            assert_eq!(
                next_delay(outcome, streak),
                expected,
                "{outcome:?} {streak}"
            );
        }
    }

    #[test]
    fn a_new_finished_result_is_rechecked_soon_then_less_often() {
        let mut now = Instant::now();
        let board = board_at('a', now);
        for wait in [20, 40, 80, 160, 300, 300] {
            answer(&board, Ok(Some(CiState::Passed)), now);
            now += Duration::from_secs(wait - 1);
            assert!(!is_due(&board, now), "not before {wait} s");
            now += Duration::from_secs(1);
            assert!(is_due(&board, now), "after {wait} s");
        }
        answer(&board, Ok(Some(CiState::Failed)), now);
        assert!(
            is_due(&board, now + Duration::from_secs(20)),
            "a changed state starts over"
        );
    }

    #[test]
    fn a_remote_ref_change_asks_at_once_though_the_scan_is_the_same() {
        let now = Instant::now();
        let root = Path::new(ROOT);
        let board = board_at('a', now);
        answer(&board, Ok(None), now);
        assert!(!is_due(&board, now));

        board.remote_moved(root, now);
        assert!(is_due(&board, now));

        let claim = board.claim(root, now).expect("due");
        board.remote_moved(root, now);
        claim.finish(Ok(None), now);
        assert!(is_due(&board, now), "the answer may predate the push");
    }

    #[test]
    fn a_prompt_rechecks_only_an_old_finished_result() {
        let start = Instant::now();
        let root = Path::new(ROOT);
        let board = board_at('a', start);
        // Back off to the longest wait, so only a look can make it due.
        let mut now = start;
        for wait in [0, 20, 40, 80, 160] {
            now += Duration::from_secs(wait);
            answer(&board, Ok(Some(CiState::Passed)), now);
        }
        board.looked(root, now + Duration::from_secs(59));
        assert!(!is_due(&board, now + Duration::from_secs(59)), "too fresh");
        now += Duration::from_mins(1);
        assert!(!is_due(&board, now), "nobody looked");
        board.looked(root, now);
        assert!(is_due(&board, now));

        let unfinished = board_at('b', start);
        answer(&unfinished, Ok(None), start);
        unfinished.looked(root, start + Duration::from_mins(1));
        assert!(
            !is_due(&unfinished, start + Duration::from_secs(9)),
            "no result keeps its own back-off"
        );
    }

    #[test]
    fn a_second_failed_query_draws_nothing_and_an_answer_ends_the_back_off() {
        let mut now = Instant::now();
        let board = board_at('a', now);
        answer(&board, Ok(Some(CiState::Running)), now);
        now += Duration::from_secs(20);
        answer(&board, Err(QueryError::Refused), now);
        assert_eq!(
            board.shown(Path::new(ROOT)),
            Some(CiState::Running),
            "one failure keeps the result"
        );
        now += Duration::from_secs(30);
        answer(&board, Err(QueryError::Refused), now);
        assert_eq!(board.shown(Path::new(ROOT)), None);
        now += Duration::from_secs(59);
        assert!(!is_due(&board, now), "the wait doubled");
        now += Duration::from_secs(1);
        answer(&board, Ok(Some(CiState::Running)), now);
        now += Duration::from_secs(20);
        answer(&board, Err(QueryError::Refused), now);
        now += Duration::from_secs(30);
        assert!(is_due(&board, now), "back to the first wait");
    }

    #[test]
    fn a_restart_drops_results_and_answers_in_flight() {
        let now = Instant::now();
        let root = Path::new(ROOT);
        let board = board_at('a', now);
        answer(&board, Ok(Some(CiState::Passed)), now);
        let later = now + Duration::from_mins(5);
        let claim = board.claim(root, later).expect("due");
        board.restart(later);
        assert_eq!(board.shown(root), None);
        assert!(!claim.finish(Ok(Some(CiState::Failed)), later));
        assert_eq!(board.shown(root), None, "asked under the old settings");
        assert!(is_due(&board, later));
    }
}
