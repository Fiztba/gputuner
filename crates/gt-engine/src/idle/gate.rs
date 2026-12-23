//! The gate: the newest state of every GPU, worked out once per pass of
//! the sampler, which everything the engine does periodically asks before
//! it calls a GPU's backend; and the log's lines about each change.

use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gt_core::idle::{gpu_state, GpuFacts, KeepsAwake, IN_USE_BY_DRIVER_PERCENT};
use gt_core::{GpuId, GpuIdentity, GpuState};

use super::{change_line, Watch, WindowsGpuFacts, WindowsSays};

/// How long the log holds back a further line about a GPU after one about
/// it, in the sampler's time: a GPU whose state keeps changing gets at
/// most one line in this time, and the line after it says how many
/// changes it held back.
pub const QUIET_MS: u64 = 10_000;

/// Lines waiting for the service's log; the oldest go first beyond this.
const LINES_KEPT: usize = 256;

/// The state of one GPU for one pass, and what keeps it awake where only
/// this app's own work does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Verdict {
    pub state: GpuState,
    pub kept_awake_by: Option<KeepsAwake>,
}

/// Awake, and nothing to say about it: what every GPU is while nothing is
/// known.
pub(crate) const AWAKE: Verdict = Verdict { state: GpuState::Awake, kept_awake_by: None };

/// What the gate remembers of one GPU.
#[derive(Debug, Clone)]
struct Track {
    gpu: GpuId,
    /// For how long, in the sampler's time, it has been known to be unused.
    unused_ms: u64,
    /// How busy its driver said it was in the newest sample, if the pass
    /// before took one.
    driver_percent: Option<u32>,
    /// The newest verdict.
    now: Verdict,
    /// What Windows said in the newest pass.
    says: WindowsSays,
    /// The verdict the log said last; [`AWAKE`] before any line.
    said: Verdict,
    /// When, in the sampler's time, the log said something about it last.
    said_at_ms: Option<u64>,
    /// How many times its verdict changed since then.
    changes: u32,
}

impl Track {
    fn new(gpu: GpuId) -> Self {
        Self {
            gpu,
            unused_ms: 0,
            driver_percent: None,
            now: AWAKE,
            says: WindowsSays::default(),
            said: AWAKE,
            said_at_ms: None,
            changes: 0,
        }
    }

    fn unused_for_s(&self) -> u32 {
        u32::try_from(self.unused_ms / 1_000).unwrap_or(u32::MAX)
    }

    /// The line for the log after a pass at `clock_ms`, if one is due.
    fn line_due(&mut self, clock_ms: u64) -> Option<String> {
        let quiet = self.said_at_ms.is_some_and(|at| clock_ms.saturating_sub(at) < QUIET_MS);
        let due = (self.now != self.said || self.changes > 1) && self.changes > 0 && !quiet;
        if !due {
            return None;
        }
        let line = change_line(
            &self.gpu,
            self.now.state,
            self.now.kept_awake_by,
            &self.says,
            self.unused_for_s(),
            self.changes,
        );
        self.said = self.now;
        self.said_at_ms = Some(clock_ms);
        self.changes = 0;
        Some(line)
    }
}

/// What changes from pass to pass.
#[derive(Default)]
struct Passes {
    /// The sampler's time: the sum of the passes' lengths, in milliseconds.
    clock_ms: u64,
    tracks: Vec<Track>,
}

/// The newest state of every GPU, shared by the sampler (which works it
/// out) and the engine (which asks it).
#[derive(Default)]
pub(crate) struct Gate {
    facts: Mutex<Option<Arc<dyn WindowsGpuFacts>>>,
    watch: Mutex<Option<Arc<dyn Watch>>>,
    /// The GPUs as the seam needs them, in any order.
    gpus: Mutex<Vec<GpuIdentity>>,
    passes: Mutex<Passes>,
    lines: Mutex<VecDeque<String>>,
    /// Whether a GPU that was left alone is awake again since it was last
    /// asked.
    woke: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Gate {
    /// The seam from now on. Until it is given one, every GPU is awake.
    pub(crate) fn use_facts(&self, facts: Arc<dyn WindowsGpuFacts>) {
        *lock(&self.facts) = Some(facts);
    }

    /// Who tells whether a GPU is watched. Without one, none is.
    pub(crate) fn use_watch(&self, watch: Arc<dyn Watch>) {
        *lock(&self.watch) = Some(watch);
    }

    /// The identities the seam is asked about.
    pub(crate) fn set_gpus(&self, gpus: Vec<GpuIdentity>) {
        *lock(&self.gpus) = gpus;
    }

    /// Whether the engine's own periodic work may ask the backend of `gpu`
    /// now: whether the newest pass found it awake. True for a GPU no pass
    /// has judged yet.
    pub(crate) fn may_ask(&self, gpu: &GpuId) -> bool {
        self.state_of(gpu) == GpuState::Awake
    }

    /// The newest state of `gpu`; awake for one no pass has judged.
    pub(crate) fn state_of(&self, gpu: &GpuId) -> GpuState {
        let passes = lock(&self.passes);
        let track = passes.tracks.iter().find(|track| &track.gpu == gpu);
        track.map_or(GpuState::Awake, |track| track.now.state)
    }

    /// Notes how busy the driver of `gpu` said it was in the sample just
    /// taken, for the next pass.
    pub(crate) fn saw(&self, gpu: &GpuId, driver_percent: Option<u32>) {
        let mut passes = lock(&self.passes);
        if let Some(track) = passes.tracks.iter_mut().find(|track| &track.gpu == gpu) {
            track.driver_percent = driver_percent;
        }
    }

    /// The GPUs the newest pass found not awake.
    pub(crate) fn left_alone(&self) -> Vec<GpuId> {
        let passes = lock(&self.passes);
        let alone = passes.tracks.iter().filter(|track| track.now.state != GpuState::Awake);
        alone.map(|track| track.gpu.clone()).collect()
    }

    /// Whether a GPU that was left alone came to be awake again since the
    /// last call: what is on it has not been looked at since.
    pub(crate) fn take_woke(&self) -> bool {
        self.woke.swap(false, Ordering::SeqCst)
    }

    /// The lines for the log since the last call, oldest first.
    pub(crate) fn take_lines(&self) -> Vec<String> {
        lock(&self.lines).drain(..).collect()
    }

    /// What Windows says of `ids`, in the same order: all unknown without
    /// a seam, for a GPU whose identity is not known, and when the seam
    /// panics.
    fn read(&self, facts: &dyn WindowsGpuFacts, ids: &[GpuId]) -> Vec<WindowsSays> {
        let known: Vec<GpuIdentity> = {
            let gpus = lock(&self.gpus);
            ids.iter().filter_map(|id| gpus.iter().find(|gpu| &gpu.id == id).cloned()).collect()
        };
        let said = catch_unwind(AssertUnwindSafe(|| facts.read(&known))).unwrap_or_default();
        ids.iter()
            .map(|id| {
                let at = known.iter().position(|gpu| &gpu.id == id);
                at.and_then(|at| said.get(at).copied()).unwrap_or_default()
            })
            .collect()
    }

    /// Works out the state of every GPU of `ids` for a pass that stands
    /// for `pass_ms` of the sampler's time, remembers it, and queues the
    /// log's lines about what changed. Without a seam every GPU is awake
    /// and nothing is remembered. A watch that panics keeps its GPU awake.
    pub(crate) fn judge(&self, ids: &[GpuId], pass_ms: u64) -> Vec<Verdict> {
        let Some(facts) = lock(&self.facts).clone() else {
            return vec![AWAKE; ids.len()];
        };
        let says = self.read(&*facts, ids);
        let watch = lock(&self.watch).clone();
        let mut passes = lock(&self.passes);
        passes.clock_ms = passes.clock_ms.saturating_add(pass_ms);
        let clock_ms = passes.clock_ms;
        let mut verdicts = Vec::with_capacity(ids.len());
        let mut lines = Vec::new();
        for (id, says) in ids.iter().zip(says) {
            let index = match passes.tracks.iter().position(|track| &track.gpu == id) {
                Some(index) => index,
                None => {
                    passes.tracks.push(Track::new(id.clone()));
                    passes.tracks.len() - 1
                }
            };
            let track = &mut passes.tracks[index];
            // Windows' counters can read nothing of a GPU at full load, as
            // seen after a reset of its driver: then the driver is believed.
            let by_driver = track.driver_percent.take();
            let busy = by_driver.is_some_and(|percent| percent >= IN_USE_BY_DRIVER_PERCENT);
            let in_use = if busy { Some(true) } else { says.in_use };
            track.unused_ms = match in_use {
                Some(false) => track.unused_ms.saturating_add(pass_ms),
                _ => 0,
            };
            track.says = says;
            let mut facts = GpuFacts {
                device_on: says.device_on,
                in_use,
                has_display: says.has_display,
                watched: None,
                unused_for_s: track.unused_for_s(),
            };
            let (mut state, mut kept) = gpu_state(&facts);
            // Whether it is watched matters only where it would not be
            // awake by what Windows says, so it is asked only there: that
            // may read a file.
            if state != GpuState::Awake {
                let watched = watch.as_ref().map(|watch| {
                    catch_unwind(AssertUnwindSafe(|| watch.watched(id, says.device_on)))
                        .map_err(|_| ())
                });
                match watched {
                    Some(Err(())) => (state, kept) = (GpuState::Awake, None),
                    Some(Ok(watched)) => {
                        facts.watched = watched;
                        (state, kept) = gpu_state(&facts);
                    }
                    None => {}
                }
            }
            let verdict = Verdict { state, kept_awake_by: kept };
            if verdict != track.now {
                track.changes = track.changes.saturating_add(1);
            }
            if state == GpuState::Awake && track.now.state != GpuState::Awake {
                self.woke.store(true, Ordering::SeqCst);
                if let Some(watch) = &watch {
                    let _ = catch_unwind(AssertUnwindSafe(|| watch.woke(id)));
                }
            }
            track.now = verdict;
            lines.extend(track.line_due(clock_ms));
            verdicts.push(verdict);
        }
        drop(passes);
        if !lines.is_empty() {
            let mut queue = lock(&self.lines);
            queue.extend(lines);
            while queue.len() > LINES_KEPT {
                queue.pop_front();
            }
        }
        verdicts
    }
}
