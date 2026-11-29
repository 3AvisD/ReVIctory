//! Submission-time preparation (R2: `VICTORY_SUBMIT_PREP`, live in `VICTORY_AB`).
//!
//! Previously, the lane thread ("victory-submit") did all of a submission's
//! planning, write-watch asking, buffer/texture refreshing, upload fills,
//! snapshots, card copies, and sending one submission at a time while waiting
//! submissions sat behind it in `queue::behind::Lane`.
//!
//! By the D3D12 / GDK rule, bytes read by a submitted command list must be
//! final when the list is submitted (or, behind a wait for a fence or memory
//! value the CPU may meet, when that wait is met). So the moment a submission
//! is **submitted and translated** is the earliest correct time to:
//!
//! 1. **Plan**: finish `aside` heap-pass refreshes (`take_coming`) and fold
//!    each list's deferred steps into a `ListFront`. Valid even behind a wait.
//! 2. **Ask**: query the kernel write watch (`watch::ask_early_ranges`) for
//!    write-watched ranges without touching the lane's `JOURNAL.ahead`. Dirty
//!    pages are recorded durably in `JOURNAL.notes`.
//! 3. **Copy**: refresh host copies that no active flight or lane submission
//!    holds (`Shadow::try_early_lock`, `!writes_pending`, not overlapping
//!    unlanded flight writes), refresh safe texture staging buffers, and copy
//!    safe upload-memory fills (`Step::Fill`) into their list's own scratch
//!    memory.
//!
//! At the submission's turn on the lane, only order-dependent work remains:
//! validating against intervening queue wait-floors and our own title-memory
//! writes (landings, title buffer copies, remaps, `Step::Run`), acquiring
//! `FlightGuard`s, installing the validated early ask (and asking only any
//! invalidated or missing ranges), refreshing any flight-held copies, taking
//! snapshots, uploading card buffers, and sending.
//!
//! **R3 Stage 1 extension point**: [`SubmissionPrep`] / [`PrepResult`] is the
//! shared "ready at submission" object designed so R3 Stage 1's per-submission
//! descriptor table resolution plugs directly into the `Planning` stage.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, OnceLock};
use std::time::Instant;

use super::{HostList, ListFront, Step, join_fronts, list_front, steps_mark, wide_textures};

/// Operating mode of R2 (`VICTORY_SUBMIT_PREP`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Disabled (M4 gap is still measured cheaply on `VICTORY_ASYNC_SUBMIT`).
    Off,
    /// Step 1: plan + ask at submit+translated, then re-ask every covered
    /// range at the turn and count/log any pages written in between.
    Check,
    /// Step 2: plan + ask at submit+translated and reuse the early ask at the
    /// turn (no early copies).
    Ask,
    /// Steps 3-4: plan + ask + early copy for copies no flight holds, safe
    /// texture refreshes, and safe upload fills.
    Full,
}

/// Active R2 mode (`VICTORY_SUBMIT_PREP`, live in `VICTORY_AB`).
pub(crate) fn mode() -> Mode {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("VICTORY_SUBMIT_PREP") {
        return if on { Mode::Full } else { Mode::Off };
    }
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("VICTORY_SUBMIT_PREP").ok().as_deref().map(str::trim) {
        Some("check") | Some("CHECK") => Mode::Check,
        Some("ask") | Some("ASK") => Mode::Ask,
        Some("1") | Some("full") | Some("FULL") | Some("true") => Mode::Full,
        _ => Mode::Off,
    })
}

/// Whether R2 submission-time preparation is active now.
pub(crate) fn on() -> bool {
    mode() != Mode::Off
}

/// Whether check mode (re-asking valid early-asked ranges at the turn to count
/// differences against landings / title writes) is active now.
pub(crate) fn check_on() -> bool {
    if mode() == Mode::Check {
        return true;
    }
    static EXTRA: OnceLock<bool> = OnceLock::new();
    *EXTRA.get_or_init(|| crate::switch::on("VICTORY_SUBMIT_PREP_CHECK"))
}

/// Whether the lane reuses early write-watch asks (`Ask` or `Full`).
pub(crate) fn use_ask() -> bool {
    matches!(mode(), Mode::Ask | Mode::Full)
}

/// Whether the prep workers run early copies (`Full`).
pub(crate) fn early_copy() -> bool {
    mode() == Mode::Full
}

/// Whether R2 is on or toggled by `VICTORY_AB` in this run.
fn named() -> bool {
    #[cfg(feature = "diagnostics")]
    if crate::ab::bit("VICTORY_SUBMIT_PREP").is_some() {
        return true;
    }
    on()
}

// ---------------------------------------------------------------------------
// Monotonic microsecond clock (M4) and per-queue wait floors.

static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Monotonic microseconds since process start (always >= 1).
pub(crate) fn micros_now() -> u64 {
    (EPOCH.elapsed().as_micros() as u64).max(1)
}

/// Per-queue wait-floor generation: bumped whenever a queue passes a wait that
/// the CPU may have met in memory (`queue/behind.rs`, mirroring Port 7).
static FLOOR_NEXT: AtomicU64 = AtomicU64::new(1);
static QUEUE_FLOORS: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());

/// Current wait-floor generation for `queue`.
pub(crate) fn queue_floor(queue: usize) -> u64 {
    let floors = QUEUE_FLOORS.lock().unwrap_or_else(|e| e.into_inner());
    floors.iter().find(|f| f.0 == queue).map_or(0, |f| f.1)
}

/// Raises `queue`'s wait floor because `queue` just passed a wait that the CPU
/// may have met in memory. Any earlier `EarlyAsk` / `EarlyCopy` for `queue`
/// captured a smaller floor and will be invalidated at its turn.
pub(crate) fn raise_queue_floor(queue: usize) -> u64 {
    let next = FLOOR_NEXT.fetch_add(1, Ordering::AcqRel) + 1;
    let mut floors = QUEUE_FLOORS.lock().unwrap_or_else(|e| e.into_inner());
    match floors.iter_mut().find(|f| f.0 == queue) {
        Some(f) => f.1 = f.1.max(next),
        None => floors.push((queue, next)),
    }
    next
}

// ---------------------------------------------------------------------------
// M4 gap measurement & R2 counters.

/// M4 samples (microseconds between "submitted & translated" and "turn on the
/// lane") gathered since the last frame-rate line.
const M4_SAMPLE_CAP: usize = 4096;
static M4_SAMPLES: Mutex<Vec<u64>> = Mutex::new(Vec::new());
/// [0]: count, [1]: sum_us, [2]: count >= 2 ms, [3]: max_us.
static M4_STATS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Records one submission's M4 gap (microseconds).
pub(crate) fn record_m4_gap(gap_us: u64) {
    M4_STATS[0].fetch_add(1, Ordering::Relaxed);
    M4_STATS[1].fetch_add(gap_us, Ordering::Relaxed);
    if gap_us >= 2_000 {
        M4_STATS[2].fetch_add(1, Ordering::Relaxed);
    }
    M4_STATS[3].fetch_max(gap_us, Ordering::Relaxed);
    if let Ok(mut samples) = M4_SAMPLES.try_lock()
        && samples.len() < M4_SAMPLE_CAP
    {
        samples.push(gap_us);
    }
}

/// R2 counters since the last frame-rate line.
static R2_STATS: [AtomicU64; 18] = [const { AtomicU64::new(0) }; 18];
pub(crate) const S_QUEUED: usize = 0;
pub(crate) const S_DONE: usize = 1;
pub(crate) const S_CANCELLED: usize = 2;
pub(crate) const S_BEHIND_WAIT: usize = 3;
pub(crate) const S_FLOOR_STALE: usize = 4;
pub(crate) const S_ASK_REUSED: usize = 5;
pub(crate) const S_ASK_MISSING: usize = 6;
pub(crate) const S_ASK_DIRTY_BUCKET: usize = 7;
pub(crate) const S_CHECK_DIFFS: usize = 8;
pub(crate) const S_CHECK_PAGES: usize = 9;
pub(crate) const S_SHADOWS_COPIED: usize = 10;
pub(crate) const S_SHADOWS_HELD: usize = 11;
pub(crate) const S_TEXTURES_SKIPPED: usize = 12;
pub(crate) const S_FILLS_SKIPPED: usize = 13;
pub(crate) const S_FRONTS_REUSED: usize = 14;
pub(crate) const S_LANE_WAIT_NS: usize = 15;
pub(crate) const S_WORKER_US: usize = 16;
pub(crate) const S_PLAN_STALE: usize = 17;

#[inline]
pub(crate) fn stat_add(which: usize, n: u64) {
    R2_STATS[which].fetch_add(n, Ordering::Relaxed);
}

// ---------------------------------------------------------------------------
// The "ready at submission" object (shared foundation for R2 and R3 Stage 1).

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    /// Waiting for thin recordings to finish translating.
    WaitingTranslation,
    /// Enqueued in the prep pool (waiting for a worker).
    Queued,
    /// Worker is reading `HostList`s (`take_coming` + `list_front`).
    Planning,
    /// Worker is no longer touching `r.back()`; running `watch::ask_early_ranges`.
    Asking,
    /// Worker is running early copies for unheld shadows / safe textures / safe fills.
    Copying,
    /// Worker finished all stages it started.
    Done,
    /// Cancelled before starting `Planning` (lane reached it first).
    Cancelled,
}

enum PrepSource {
    /// `VICTORY_THIN=1`: recordings kept alive while `Planning` inspects their
    /// `back()` lists (`r.done()` is guaranteed true before `Planning` runs).
    Recordings(Arc<[Arc<crate::list::thin::Recording>]>),
    /// `VICTORY_THIN=0`: raw `*const HostList` pointers owned by `Job::Run`'s
    /// `Detached` lists (guaranteed alive because `HostList::drop` and
    /// `Host::submit` call `finish_for_turn` before freeing or recycling).
    Detached(Vec<usize>),
}

// SAFETY: `Recording` is Send+Sync and `HostList` pointers in `Detached` stay
// alive until `finish_for_turn` completes (enforced by `Host::submit` and
// `HostList::drop`).
unsafe impl Send for PrepSource {}

/// One list folded during `Planning`.
pub(super) struct FoldedList {
    pub(super) list_id: usize,
    pub(super) part_index: usize,
    pub(super) front: ListFront,
    pub(super) mark: (usize, usize),
    pub(super) has_title_write: bool,
}

/// Output produced by [`SubmissionPrep`] for the lane to consume at its turn.
#[derive(Default)]
pub(super) struct PrepResult {
    /// Pre-folded `ListFront`s per `HostList::id()`.
    pub(super) fronts: Vec<FoldedList>,
    /// Part 0's early write-watch asking (if eligible and completed).
    pub(super) early_ask: Option<crate::watch::EarlyAsk>,
    /// Queue wait-floor captured right before `early_ask` began.
    pub(super) wait_floor: u64,
    /// `watch::our_write_gen()` captured before early textures / early fills.
    pub(super) copy_write_gen: u64,
    /// Texture stagings refreshed early: `(staging_ptr, mem_start, mem_end)`.
    pub(super) early_textures: Vec<(usize, usize, usize)>,
    /// Upload fills copied early: `(list_id, step_index, src, len)`.
    pub(super) early_fills: Vec<(usize, usize, usize, usize)>,
    // R3 Stage 1 extension point:
    // Per-submission resolved descriptor tables, persistent view holds, and
    // refresh sets computed at submit+translated time belong right here.
}

/// One submission's "ready at submission" preparation handle.
pub(crate) struct SubmissionPrep {
    /// Order number from `queue::behind::Lane` (FIFO priority in the pool).
    pub(crate) seq: u64,
    /// Title queue address this submission belongs to.
    pub(crate) queue: usize,
    /// Monotonic microseconds when submitted (0 if unknown).
    submitted_at: u64,
    /// Monotonic microseconds when submitted AND translated (0 until ready).
    ready_at: AtomicU64,
    /// Ensures M4 gap is recorded once at the lane turn.
    turn_recorded: AtomicBool,
    /// True if this submission entered the queue behind an unmet wait
    /// (planning still runs; early ask/copy is skipped).
    behind_wait: bool,
    /// Set by the lane when this submission reaches its turn (or is dropped)
    /// so the worker stops promptly without stalling the lane.
    stop: AtomicBool,
    /// Source lists to inspect during `Planning`.
    source: Mutex<Option<PrepSource>>,
    /// Lifecycle state + condvar for synchronization with `unfold` / `Host::submit`.
    phase: Mutex<Phase>,
    moved: Condvar,
    /// Completed output (written by worker before `Done`, read by lane after `Done`).
    result: Mutex<PrepResult>,
}

impl SubmissionPrep {
    /// Creates a `SubmissionPrep` for a `VICTORY_THIN=1` submission (`Job::Lists`).
    /// Call [`SubmissionPrep::mark_ready`] once all recordings have `r.done() == true`.
    pub(crate) fn for_recordings(
        seq: u64,
        queue: usize,
        recordings: Option<Arc<[Arc<crate::list::thin::Recording>]>>,
        behind_wait: bool,
    ) -> Arc<Self> {
        let now = micros_now();
        Arc::new(Self {
            seq,
            queue,
            submitted_at: now,
            ready_at: AtomicU64::new(0),
            turn_recorded: AtomicBool::new(false),
            behind_wait,
            stop: AtomicBool::new(false),
            source: Mutex::new(recordings.map(PrepSource::Recordings)),
            phase: Mutex::new(Phase::WaitingTranslation),
            moved: Condvar::new(),
            result: Mutex::new(PrepResult::default()),
        })
    }

    /// Creates a `SubmissionPrep` for already-translated `Detached` lists (`VICTORY_THIN=0`),
    /// immediately marking it ready and enqueuing it if R2 is enabled.
    pub(crate) fn for_detached(
        seq: u64,
        queue: usize,
        lists: &[crate::list::Detached],
        behind_wait: bool,
    ) -> Arc<Self> {
        let now = micros_now();
        let ptrs: Vec<usize> = lists.iter().map(|d| std::ptr::from_ref(d.host()) as usize).collect();
        let prep = Arc::new(Self {
            seq,
            queue,
            submitted_at: now,
            ready_at: AtomicU64::new(now),
            turn_recorded: AtomicBool::new(false),
            behind_wait,
            stop: AtomicBool::new(false),
            source: Mutex::new(Some(PrepSource::Detached(ptrs))),
            phase: Mutex::new(Phase::Queued),
            moved: Condvar::new(),
            result: Mutex::new(PrepResult::default()),
        });
        if on() && !prep.stop.load(Ordering::Relaxed) {
            enqueue(prep.clone());
        } else {
            *prep.phase.lock().unwrap_or_else(|e| e.into_inner()) = Phase::Cancelled;
            *prep.source.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        prep
    }

    /// Called the instant all recordings of a `Job::Lists` have finished translating.
    /// Records `ready_at` (for M4) and enqueues this submission into the R2 worker pool.
    pub(crate) fn mark_ready(self: &Arc<Self>) {
        let now = micros_now();
        if self
            .ready_at
            .compare_exchange(0, now, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        if !on() || self.stop.load(Ordering::Acquire) {
            let mut p = self.phase.lock().unwrap_or_else(|e| e.into_inner());
            if *p == Phase::WaitingTranslation {
                *p = Phase::Cancelled;
                self.moved.notify_all();
            }
            *self.source.lock().unwrap_or_else(|e| e.into_inner()) = None;
            return;
        }
        let should_enqueue = {
            let mut p = self.phase.lock().unwrap_or_else(|e| e.into_inner());
            if *p == Phase::WaitingTranslation {
                *p = Phase::Queued;
                true
            } else {
                false
            }
        };
        if should_enqueue {
            enqueue(self.clone());
        }
    }

    /// Records the M4 gap (`turn - ready_at`) once when this submission reaches
    /// its turn on the lane.
    pub(crate) fn note_turn(&self) {
        if self.turn_recorded.swap(true, Ordering::AcqRel) {
            return;
        }
        let ready = self.ready_at.load(Ordering::Acquire);
        let ready = if ready != 0 { ready } else { self.submitted_at };
        let gap = micros_now().saturating_sub(ready);
        record_m4_gap(gap);
    }

    /// Called by `Job::Lists::unfold` just before calling `detach` / `detach_parts`
    /// on the recordings' `back()` lists. If the worker is still in `Planning`
    /// (reading `r.back()`), waits only until `Planning` hands off to `Asking`;
    /// if the worker hasn't started yet (`Queued` / `WaitingTranslation`),
    /// cancels it so the lane takes over immediately with zero wait.
    pub(crate) fn before_unfold(&self) {
        let mut p = self.phase.lock().unwrap_or_else(|e| e.into_inner());
        match *p {
            Phase::WaitingTranslation | Phase::Queued => {
                self.stop.store(true, Ordering::Release);
                *p = Phase::Cancelled;
                self.moved.notify_all();
                drop(p);
                *self.source.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            Phase::Planning => {
                let began = Instant::now();
                while *p == Phase::Planning {
                    p = self.moved.wait(p).unwrap_or_else(|e| e.into_inner());
                }
                stat_add(S_LANE_WAIT_NS, began.elapsed().as_nanos() as u64);
            }
            Phase::Asking | Phase::Copying | Phase::Done | Phase::Cancelled => {}
        }
    }

    /// Called at the start of `Host::submit` (or on `HostList::drop`): signals
    /// the worker to stop starting new optional work and waits until no worker
    /// touches this submission's data.
    pub(crate) fn finish_for_turn(&self) {
        self.stop.store(true, Ordering::Release);
        let mut p = self.phase.lock().unwrap_or_else(|e| e.into_inner());
        match *p {
            Phase::WaitingTranslation | Phase::Queued => {
                *p = Phase::Cancelled;
                self.moved.notify_all();
                drop(p);
                *self.source.lock().unwrap_or_else(|e| e.into_inner()) = None;
                stat_add(S_CANCELLED, 1);
            }
            Phase::Planning | Phase::Asking | Phase::Copying => {
                let began = Instant::now();
                while matches!(*p, Phase::Planning | Phase::Asking | Phase::Copying) {
                    p = self.moved.wait(p).unwrap_or_else(|e| e.into_inner());
                }
                stat_add(S_LANE_WAIT_NS, began.elapsed().as_nanos() as u64);
            }
            Phase::Done | Phase::Cancelled => {}
        }
    }

    /// Takes a pre-folded `ListFront` for `list` if its `steps_mark` still matches.
    pub(super) fn take_front(&self, list: &HostList) -> Option<ListFront> {
        let id = list.id();
        let mark = steps_mark(&list.deferred().copies);
        let mut res = self.result.lock().unwrap_or_else(|e| e.into_inner());
        let pos = res.fronts.iter().position(|f| f.list_id == id)?;
        if res.fronts[pos].mark != mark {
            stat_add(S_PLAN_STALE, 1);
            res.fronts.swap_remove(pos);
            return None;
        }
        stat_add(S_FRONTS_REUSED, 1);
        Some(res.fronts.swap_remove(pos).front)
    }

    /// Locks the completed result for inspection on the lane (after [`finish_for_turn`]).
    pub(super) fn result(&self) -> std::sync::MutexGuard<'_, PrepResult> {
        self.result.lock().unwrap_or_else(|e| e.into_inner())
    }
}

// ---------------------------------------------------------------------------
// Dedicated FIFO worker pool (`victory-prep-*`).

struct QueuedPrep(Arc<SubmissionPrep>);

impl PartialEq for QueuedPrep {
    fn eq(&self, other: &Self) -> bool {
        self.0.seq == other.0.seq
    }
}
impl Eq for QueuedPrep {}
impl PartialOrd for QueuedPrep {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for QueuedPrep {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.seq.cmp(&other.0.seq)
    }
}

struct Pool {
    /// Min-heap by `SubmissionPrep::seq` so the oldest ready submission is
    /// always prepared first.
    queue: Mutex<BinaryHeap<Reverse<QueuedPrep>>>,
    more: Condvar,
}

static POOL: OnceLock<Pool> = OnceLock::new();

fn threads_count() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| {
        std::env::var("VICTORY_SUBMIT_PREP_THREADS")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(4usize)
            .clamp(1, 8)
    })
}

fn pool() -> &'static Pool {
    POOL.get_or_init(|| {
        let count = threads_count();
        for i in 0..count {
            let _ = std::thread::Builder::new().name(format!("victory-prep-{i}")).spawn(worker_loop);
        }
        tracing::info!(
            threads = count,
            mode = ?mode(),
            check = check_on(),
            "submission-time preparation pool started (VICTORY_SUBMIT_PREP)"
        );
        Pool {
            queue: Mutex::new(BinaryHeap::new()),
            more: Condvar::new(),
        }
    })
}

fn enqueue(prep: Arc<SubmissionPrep>) {
    stat_add(S_QUEUED, 1);
    let pool = pool();
    pool.queue.lock().unwrap_or_else(|e| e.into_inner()).push(Reverse(QueuedPrep(prep)));
    pool.more.notify_one();
}

fn worker_loop() {
    crate::cores::keep_helper_on_fast_cores("victory-prep");
    crate::queue::no_drain_here();
    let pool = pool();
    loop {
        let prep = {
            let mut q = pool.queue.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(Reverse(QueuedPrep(prep))) = q.pop() {
                    break prep;
                }
                q = pool.more.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_prep(&prep))).is_err() {
            // Ensure no lane thread ever hangs waiting on this prep.
            let mut p = prep.phase.lock().unwrap_or_else(|e| e.into_inner());
            *p = Phase::Done;
            prep.moved.notify_all();
            tracing::warn!(seq = prep.seq, "a submission-prep worker panicked");
        }
    }
}

/// Runs the `Planning`, `Asking`, and `Copying` stages for one submission.
fn run_prep(prep: &SubmissionPrep) {
    let started = Instant::now();
    // Claim `Queued -> Planning`.
    {
        let mut p = prep.phase.lock().unwrap_or_else(|e| e.into_inner());
        if *p != Phase::Queued || prep.stop.load(Ordering::Acquire) {
            if *p == Phase::Queued {
                *p = Phase::Cancelled;
                prep.moved.notify_all();
            }
            drop(p);
            *prep.source.lock().unwrap_or_else(|e| e.into_inner()) = None;
            return;
        }
        *p = Phase::Planning;
    }

    let _span = crate::timeline::span("R2 prep: planning");
    let source = prep.source.lock().unwrap_or_else(|e| e.into_inner()).take();
    let textures_wide = wide_textures();
    let do_copy = early_copy() && !prep.behind_wait;

    let mut fronts: Vec<FoldedList> = Vec::new();
    // (list_id, step_index, dst, src, len) for safe early fills in part 0.
    let mut candidate_fills: Vec<(usize, usize, usize, usize, usize)> = Vec::new();
    let mut part0_saw_title_write = false;

    let mut plan_list = |list: &HostList, part_index: usize| {
        list.take_coming();
        let deferred = list.deferred();
        let front = list_front(&deferred.copies, textures_wide);
        let mark = steps_mark(&deferred.copies);
        let mut has_title_write = false;
        let list_id = list.id();
        if part_index == 0 {
            for (step_idx, step) in deferred.copies.iter().enumerate() {
                match step {
                    Step::Copy(..) | Step::Placed(..) | Step::Run(..) => {
                        has_title_write = true;
                        part0_saw_title_write = true;
                    }
                    &Step::Fill(dst, src, len, _) if do_copy && !part0_saw_title_write => {
                        candidate_fills.push((list_id, step_idx, dst, src, len));
                    }
                    _ => {}
                }
            }
        }
        drop(deferred);
        fronts.push(FoldedList { list_id, part_index, front, mark, has_title_write });
    };

    match source {
        Some(PrepSource::Recordings(recordings)) => {
            let lists: Vec<crate::object::This> = recordings.iter().map(|r| r.back()).collect();
            crate::list::for_each_host_part(&lists, |host, part_index| plan_list(host, part_index));
        }
        Some(PrepSource::Detached(ptrs)) => {
            for ptr in ptrs {
                // SAFETY: `Host::submit` and `HostList::drop` wait for `Phase::Done`
                // before recycling or dropping the `HostList`.
                let host = unsafe { &*(ptr as *const HostList) };
                plan_list(host, 0);
            }
        }
        None => {}
    }

    // Extract part-0 ask ranges, copy spans, and texture stagings from `fronts`
    // before handing `fronts` to `result` (which allows `unfold` to proceed).
    let part0_fronts: Vec<&ListFront> = fronts.iter().filter(|f| f.part_index == 0).map(|f| &f.front).collect();
    let ask_ranges: Vec<(usize, usize)> = if !prep.behind_wait && crate::watch::once() && !part0_fronts.is_empty() {
        let owned_slice: Vec<ListFront> = Vec::new();
        let _ = owned_slice;
        // Gather per-copy spans across part 0's `whole` entries.
        let mut by_copy: super::ByCopy<(usize, usize)> = super::ByCopy::default();
        for front in &part0_fronts {
            for (shadow, from, to) in &front.whole {
                if shadow.asked_ahead() {
                    let key = Arc::as_ptr(shadow) as usize;
                    by_copy
                        .entry(key)
                        .and_modify(|s| {
                            s.0 = s.0.min(*from);
                            s.1 = s.1.max(*to);
                        })
                        .or_insert((*from, *to));
                }
            }
        }
        by_copy.into_values().collect()
    } else {
        Vec::new()
    };

    // Prepare copy plan (shadow spans + texture stagings) for part 0 while we
    // still have `&fronts`, before storing `fronts` into `result`.
    let (copy_spans, copy_textures): (
        Vec<(Arc<crate::shadow::Shadow>, usize, usize)>,
        Vec<Arc<crate::texture::Staging>>,
    ) = if do_copy && !part0_fronts.is_empty() {
        // Build `ListFront` slice references via a quick join over part 0.
        let part0_owned: Vec<ListFront> = fronts
            .iter()
            .filter(|f| f.part_index == 0)
            .map(|f| ListFront {
                copies: f.front.copies.clone(),
                whole: f.front.whole.clone(),
                textures: Vec::new(),
                #[cfg(feature = "diagnostics")]
                exact: Vec::new(),
            })
            .collect();
        let mut spans = join_fronts(&part0_owned, &[]);
        super::longest_first(&mut spans);
        let mut seen_tex = std::collections::HashSet::new();
        let mut textures = Vec::new();
        for f in fronts.iter().filter(|f| f.part_index == 0) {
            if f.has_title_write {
                break;
            }
            for staging in &f.front.textures {
                if seen_tex.insert(Arc::as_ptr(staging) as usize) {
                    textures.push(staging.clone());
                }
            }
        }
        (spans, textures)
    } else {
        (Vec::new(), Vec::new())
    };

    {
        let mut res = prep.result.lock().unwrap_or_else(|e| e.into_inner());
        res.fronts = fronts;
    }

    // Done touching `r.back()`: transition `Planning -> Asking` (or `Done`)
    // and wake `unfold` immediately if it was waiting.
    if prep.behind_wait || prep.stop.load(Ordering::Acquire) || !crate::watch::once() {
        if prep.behind_wait {
            stat_add(S_BEHIND_WAIT, 1);
        }
        let mut p = prep.phase.lock().unwrap_or_else(|e| e.into_inner());
        *p = Phase::Done;
        prep.moved.notify_all();
        stat_add(S_DONE, 1);
        stat_add(S_WORKER_US, started.elapsed().as_micros() as u64);
        return;
    }

    {
        let mut p = prep.phase.lock().unwrap_or_else(|e| e.into_inner());
        *p = Phase::Asking;
        prep.moved.notify_all();
    }

    // Stage 2: Early write-watch asking.
    let wait_floor = queue_floor(prep.queue);
    let early_ask = {
        let _asking = crate::timeline::span("R2 prep: early ask");
        crate::watch::ask_early_ranges(&ask_ranges, &prep.stop)
    };
    let covered_for_copy = if do_copy && !prep.stop.load(Ordering::Acquire) {
        Some(early_ask.covered.clone())
    } else {
        None
    };
    {
        let mut res = prep.result.lock().unwrap_or_else(|e| e.into_inner());
        res.wait_floor = wait_floor;
        res.early_ask = Some(early_ask);
    }

    // Stage 3: Early copies (only in `Mode::Full`, only if not stopped).
    if let Some(covered) = covered_for_copy {
        {
            let mut p = prep.phase.lock().unwrap_or_else(|e| e.into_inner());
            *p = Phase::Copying;
        }
        let _copying = crate::timeline::span("R2 prep: early copy");
        let copy_write_gen = crate::watch::our_write_gen();
        let air = super::flying_written_snapshot();
        let mut shadows_copied = 0u64;
        let mut shadows_held = 0u64;
        let mut early_textures = Vec::new();
        let mut early_fills = Vec::new();

        crate::watch::with_local_ahead(&covered, || {
            // 3a. Buffer shadows that no active flight holds.
            for (shadow, from, to) in copy_spans {
                if prep.stop.load(Ordering::Relaxed) {
                    break;
                }
                if super::touches(&air, from, to) {
                    shadows_held += 1;
                    continue;
                }
                let Some(_early_lock) = shadow.try_early_lock() else {
                    shadows_held += 1;
                    continue;
                };
                if !shadow.nothing_new(from, to - from) {
                    let copied = shadow.update(from, to - from);
                    if copied > 0 {
                        shadows_copied += 1;
                    }
                }
            }

            // 3b. Safe texture staging refreshes.
            for staging in copy_textures {
                if prep.stop.load(Ordering::Relaxed) {
                    break;
                }
                let (mem_at, mem_len) = staging.memory();
                if mem_len == 0 || super::touches(&air, mem_at, mem_at + mem_len) {
                    continue;
                }
                staging.refresh();
                early_textures.push((Arc::as_ptr(&staging) as usize, mem_at, mem_at + mem_len));
            }

            // 3c. Safe upload-memory fills (`Step::Fill` into this list's own scratch).
            for (list_id, step_idx, dst, src, len) in candidate_fills {
                if prep.stop.load(Ordering::Relaxed) {
                    break;
                }
                if len == 0 || super::touches(&air, src, src + len) {
                    continue;
                }
                super::copy_mapped(dst as *mut u8, src as *const u8, len, false);
                early_fills.push((list_id, step_idx, src, len));
            }
        });

        stat_add(S_SHADOWS_COPIED, shadows_copied);
        stat_add(S_SHADOWS_HELD, shadows_held);
        let mut res = prep.result.lock().unwrap_or_else(|e| e.into_inner());
        res.copy_write_gen = copy_write_gen;
        res.early_textures = early_textures;
        res.early_fills = early_fills;
    }

    let mut p = prep.phase.lock().unwrap_or_else(|e| e.into_inner());
    *p = Phase::Done;
    prep.moved.notify_all();
    drop(p);
    stat_add(S_DONE, 1);
    stat_add(S_WORKER_US, started.elapsed().as_micros() as u64);
}

// ---------------------------------------------------------------------------
// Lane-side consumption helper: validate early asks across one or more joined
// submissions, install valid covered ranges, and ask only missing ranges.

/// Per-submission validated state on the lane for `Host::submit`.
pub(crate) struct TurnPrep {
    /// Early-refreshed texture staging pointers validated for this turn.
    pub(crate) valid_textures: std::collections::HashSet<usize>,
    /// Early upload fills `(list_id, step_index)` validated for this turn.
    pub(crate) valid_fills: std::collections::HashSet<(usize, usize)>,
}

impl TurnPrep {
    /// Validates `early_ask`, `early_textures`, and `early_fills` across all
    /// `runs` (each list carrying its `(Arc<SubmissionPrep>, part_index)`),
    /// installs the validated early ask ranges on the lane, and asks the kernel
    /// only for ranges that were missing or invalidated.
    ///
    /// Returns `None` if R2 ask reuse is off (in which case the caller runs
    /// `watch::ask_once(&ranges)` as before; check mode still runs its
    /// verification pass first!).
    pub(super) fn apply_for_turn(
        runs: &[&HostList],
        folded: &[ListFront],
        whole: &[(&Arc<crate::shadow::Shadow>, usize, usize)],
        air: &[(usize, usize)],
    ) -> Option<TurnPrep> {
        let cur_mode = mode();
        if cur_mode == Mode::Off {
            return None;
        }
        let check = check_on();
        let reuse_ask = use_ask();
        let reuse_copy = early_copy();

        // Collect unique preps and their per-queue floors.
        let mut valid_textures = std::collections::HashSet::new();
        let mut valid_fills = std::collections::HashSet::new();

        // Determine, for each list `i` in `runs`, whether its `EarlyAsk` is
        // valid (part_index == 0, finished with an EarlyAsk, queue floor unchanged).
        let mut valid_covered: Vec<(usize, usize)> = Vec::new();
        let mut missing_ranges: Vec<(usize, usize)> = Vec::new();
        let mut any_early_ask = false;

        // Track which `(Arc<SubmissionPrep> ptr)` we already validated for textures/fills.
        let mut seen_preps = std::collections::HashSet::new();
        // Track whether an earlier list in `runs` had a title-writing step.
        let mut saw_earlier_title_write = false;

        for (list, front) in runs.iter().zip(folded.iter()) {
            let prep_info = list.prep();
            let list_ranges = front.whole.iter().filter(|w| w.0.asked_ahead());

            let Some((prep, part_index)) = prep_info else {
                for &(_, from, to) in list_ranges {
                    if !crate::watch::skipped_by_kernel(from, to) {
                        missing_ranges.push((from, to));
                    }
                }
                continue;
            };

            let res = prep.result();
            let floor_ok = res.wait_floor == queue_floor(prep.queue);
            if part_index == 0 && res.early_ask.is_some() && !floor_ok {
                stat_add(S_FLOOR_STALE, 1);
            }

            if part_index == 0 && floor_ok
                && let Some(early) = &res.early_ask
            {
                any_early_ask = true;
                for &(_, from, to) in list_ranges {
                    if crate::watch::skipped_by_kernel(from, to) {
                        continue;
                    }
                    let (first, last) = (from / crate::watch::PAGE, to.div_ceil(crate::watch::PAGE));
                    if early.holds(first, last) {
                        if crate::watch::our_direct_writes_clean(first, last, early.our_write_gen) {
                            valid_covered.push((first, last));
                        } else {
                            stat_add(S_ASK_DIRTY_BUCKET, 1);
                            missing_ranges.push((from, to));
                        }
                    } else {
                        missing_ranges.push((from, to));
                    }
                }
                if reuse_copy && !saw_earlier_title_write && seen_preps.insert(Arc::as_ptr(&prep) as usize) {
                    for &(staging_ptr, mem_at, mem_end) in &res.early_textures {
                        if !super::touches(air, mem_at, mem_end)
                            && crate::watch::our_any_writes_clean(mem_at, mem_end, res.copy_write_gen)
                        {
                            valid_textures.insert(staging_ptr);
                        }
                    }
                    for &(list_id, step_idx, src, len) in &res.early_fills {
                        if !super::touches(air, src, src + len)
                            && crate::watch::our_any_writes_clean(src, src + len, res.copy_write_gen)
                        {
                            valid_fills.insert((list_id, step_idx));
                        }
                    }
                }
            } else {
                for &(_, from, to) in list_ranges {
                    if !crate::watch::skipped_by_kernel(from, to) {
                        missing_ranges.push((from, to));
                    }
                }
            }

            // If this list itself writes title memory, later joined lists cannot
            // reuse early textures or fills from before this write.
            if list.deferred().copies.iter().any(|s| matches!(s, Step::Copy(..) | Step::Placed(..) | Step::Run(..))) {
                saw_earlier_title_write = true;
            }
        }

        if !any_early_ask {
            return None;
        }

        // Any range present in `missing_ranges` (because a later joined part
        // needed it without its own valid EarlyAsk, or because a bucket was
        // dirtied) MUST NOT remain in `valid_covered` — otherwise `j.ahead`
        // could claim it was covered before `missing_ranges` is asked.
        let valid_covered = subtract_missing(valid_covered, &missing_ranges);

        if !reuse_ask {
            // `Mode::Check`: verify `valid_covered` against the kernel at the
            // turn and still perform the full `all_ranges` ask on the lane.
            let all_ranges: Vec<(usize, usize)> = whole.iter().filter(|w| w.0.asked_ahead()).map(|w| (w.1, w.2)).collect();
            let stats = crate::watch::install_early_and_ask(&valid_covered, &all_ranges, true);
            stat_add(S_ASK_REUSED, stats.reused_ranges);
            stat_add(S_ASK_MISSING, stats.missing_ranges);
            stat_add(S_CHECK_DIFFS, stats.check_diffs);
            stat_add(S_CHECK_PAGES, stats.check_pages);
            return Some(TurnPrep { valid_textures, valid_fills });
        }

        let stats = crate::watch::install_early_and_ask(&valid_covered, &missing_ranges, check);
        stat_add(S_ASK_REUSED, stats.reused_ranges);
        stat_add(S_ASK_MISSING, stats.missing_ranges);
        stat_add(S_CHECK_DIFFS, stats.check_diffs);
        stat_add(S_CHECK_PAGES, stats.check_pages);
        Some(TurnPrep { valid_textures, valid_fills })
    }
}

/// Removes any page range in `valid_covered` that overlaps any byte range in
/// `missing_ranges`, returning sorted, merged page ranges.
fn subtract_missing(mut valid_covered: Vec<(usize, usize)>, missing_ranges: &[(usize, usize)]) -> Vec<(usize, usize)> {
    valid_covered.retain(|r| r.0 < r.1);
    valid_covered.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(valid_covered.len());
    for (first, last) in valid_covered {
        match merged.last_mut() {
            Some(prev) if first <= prev.1 => prev.1 = prev.1.max(last),
            _ => merged.push((first, last)),
        }
    }
    if missing_ranges.is_empty() {
        return merged;
    }
    let mut miss: Vec<(usize, usize)> = missing_ranges
        .iter()
        .filter(|r| r.0 < r.1)
        .map(|&(s, e)| (s / crate::watch::PAGE, e.div_ceil(crate::watch::PAGE)))
        .collect();
    miss.sort_unstable();
    let mut out = Vec::with_capacity(merged.len());
    for (mut from, to) in merged {
        for &(mf, ml) in &miss {
            if ml <= from {
                continue;
            }
            if mf >= to {
                break;
            }
            if mf > from {
                out.push((from, mf));
            }
            from = from.max(ml);
            if from >= to {
                break;
            }
        }
        if from < to {
            out.push((from, to));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Frame-rate log line (M4 + R2).

pub(crate) fn line(frames: f64) {
    let f = frames.max(1.0);
    let m4_count = M4_STATS[0].swap(0, Ordering::Relaxed);
    let m4_sum = M4_STATS[1].swap(0, Ordering::Relaxed);
    let m4_ge2 = M4_STATS[2].swap(0, Ordering::Relaxed);
    let m4_max = M4_STATS[3].swap(0, Ordering::Relaxed);
    let mut samples = std::mem::take(&mut *M4_SAMPLES.lock().unwrap_or_else(|e| e.into_inner()));
    if m4_count > 0 {
        samples.sort_unstable();
        let mean_ms = m4_sum as f64 / m4_count as f64 / 1000.0;
        let median_ms = samples.get(samples.len() / 2).copied().unwrap_or(0) as f64 / 1000.0;
        let p90_ms = samples.get(samples.len() * 9 / 10).copied().unwrap_or(0) as f64 / 1000.0;
        let max_ms = m4_max as f64 / 1000.0;
        let pct_ge2 = 100.0 * m4_ge2 as f64 / m4_count as f64;
        tracing::info!(
            "M4 submit+translated -> turn gap: {:.1} submissions/frame, mean {mean_ms:.2} ms, median {median_ms:.2}, p90 {p90_ms:.2}, max {max_ms:.2} ({pct_ge2:.0}% >= 2 ms)",
            m4_count as f64 / f
        );
    }

    let s: [u64; 18] = std::array::from_fn(|i| R2_STATS[i].swap(0, Ordering::Relaxed));
    if !named() && s[S_QUEUED] == 0 {
        return;
    }
    tracing::info!(
        "R2 submission prep (VICTORY_SUBMIT_PREP={:?}, check={}) per frame: queued {:.1}, done {:.1}, cancelled {:.1}, behind wait {:.1}, \
         floor stale {:.1}; fronts reused {:.1} (stale {:.1}); ask ranges reused {:.1}, missing {:.1}, dirty bucket {:.1}; \
         check diffs {:.2} ({:.1} pages); early copies: shadows {:.1} (held {:.1}), textures skipped {:.1}, fills skipped {:.1}; \
         lane waited {:.2} ms, workers {:.2} ms",
        mode(),
        check_on(),
        s[S_QUEUED] as f64 / f,
        s[S_DONE] as f64 / f,
        s[S_CANCELLED] as f64 / f,
        s[S_BEHIND_WAIT] as f64 / f,
        s[S_FLOOR_STALE] as f64 / f,
        s[S_FRONTS_REUSED] as f64 / f,
        s[S_PLAN_STALE] as f64 / f,
        s[S_ASK_REUSED] as f64 / f,
        s[S_ASK_MISSING] as f64 / f,
        s[S_ASK_DIRTY_BUCKET] as f64 / f,
        s[S_CHECK_DIFFS] as f64 / f,
        s[S_CHECK_PAGES] as f64 / f,
        s[S_SHADOWS_COPIED] as f64 / f,
        s[S_SHADOWS_HELD] as f64 / f,
        s[S_TEXTURES_SKIPPED] as f64 / f,
        s[S_FILLS_SKIPPED] as f64 / f,
        s[S_LANE_WAIT_NS] as f64 / 1e6 / f,
        s[S_WORKER_US] as f64 / 1e3 / f,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtract_missing_removes_overlapping_page_ranges() {
        let p = crate::watch::PAGE;
        // Covered pages [0..10) and [20..30); missing bytes inside pages [3..5) and [25..35).
        let got = subtract_missing(vec![(0, 10), (20, 30)], &[(3 * p + 12, 4 * p + 64), (25 * p, 35 * p)]);
        assert_eq!(got, vec![(0, 3), (5, 10), (20, 25)]);
    }

    #[test]
    fn subtract_missing_merges_and_handles_empty() {
        assert_eq!(subtract_missing(vec![(5, 10), (1, 6), (20, 20)], &[]), vec![(1, 10)]);
    }

    #[test]
    fn queue_floor_is_monotonic_and_per_queue() {
        let q1 = 0xdead_0001usize;
        let q2 = 0xdead_0002usize;
        let f1_a = raise_queue_floor(q1);
        let f2_a = raise_queue_floor(q2);
        assert!(f2_a > f1_a);
        assert_eq!(queue_floor(q1), f1_a);
        assert_eq!(queue_floor(q2), f2_a);
        let f1_b = raise_queue_floor(q1);
        assert!(f1_b > f2_a);
        assert_eq!(queue_floor(q1), f1_b);
        assert_eq!(queue_floor(q2), f2_a);
    }

    #[test]
    fn fifo_heap_orders_submissions_by_lowest_seq_first() {
        let mut heap: BinaryHeap<Reverse<QueuedPrep>> = BinaryHeap::new();
        for seq in [42, 7, 19, 3, 100] {
            heap.push(Reverse(QueuedPrep(SubmissionPrep::for_recordings(seq, 1, None, false))));
        }
        let popped: Vec<u64> = std::iter::from_fn(|| heap.pop().map(|r| r.0.0.seq)).collect();
        assert_eq!(popped, vec![3, 7, 19, 42, 100]);
    }

    #[test]
    fn prep_cancel_and_turn_note_are_idempotent_and_non_blocking() {
        let prep = SubmissionPrep::for_recordings(1, 0x100, None, false);
        // Cancelling before translation finishes does not block and sets Cancelled.
        prep.before_unfold();
        assert_eq!(*prep.phase.lock().unwrap(), Phase::Cancelled);
        // Marking ready after cancel stays Cancelled.
        prep.mark_ready();
        assert_eq!(*prep.phase.lock().unwrap(), Phase::Cancelled);
        // `finish_for_turn` and `note_turn` are idempotent.
        prep.finish_for_turn();
        let before = M4_STATS[0].load(Ordering::Relaxed);
        prep.note_turn();
        prep.note_turn();
        assert_eq!(M4_STATS[0].load(Ordering::Relaxed), before + 1);
    }
}
