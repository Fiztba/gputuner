//! The engine's calls for a test of a tune. Thin: the rules are in
//! [`crate::validation`]. Two of them write to hardware: a test that failed
//! puts back what is applied, and a comparison switches it off and on.

use gt_core::validation::{Side, TestKind, TestResult, TestState};
use gt_core::GpuId;

use super::Engine;
use crate::sampler::SampleEvent;
use crate::validation::{LoadNext, LoadSaid, TestBegun, TestChange, TestError};

impl Engine {
    /// The test under way, and the newest results. From memory.
    pub fn test_state(&self) -> TestState {
        self.tuning.validation.state()
    }

    /// Whether a test is under way. From memory.
    pub fn test_under_way(&self) -> bool {
        self.tuning.validation.under_way()
    }

    /// Begins a test of what is applied to `gpu` now, or of its own settings
    /// when nothing is. The client then runs the load. Writes the record of
    /// tests and nothing else.
    ///
    /// Refused, with a sentence that says what to do: on battery, while a
    /// calibration or another test is under way, while the adapter restarts,
    /// while what is applied is not known, and for an engine that keeps no
    /// record.
    pub fn start_test(
        &self,
        gpu: &GpuId,
        kind: TestKind,
        load_version: &str,
    ) -> Result<TestBegun, TestError> {
        let found = self.gpus.iter().find(|candidate| &candidate.identity.id == gpu);
        let found = found.ok_or_else(|| TestError::UnknownGpu(gpu.clone()))?;
        let why_not = if self.is_closed() {
            Some(crate::ADAPTER_RESTARTING.to_owned())
        } else if self.on_battery() {
            Some("a test needs the power adapter: plug it in and start again".to_owned())
        } else if self.calibration_under_way() {
            Some("a calibration of the adapter budget is under way; start the test after it".to_owned())
        } else {
            None
        };
        let (home, target) = (self.tuning_home(), self.tuning_target(found));
        let session = (self.boot_session)();
        self.tuning.begin_test(&home, &target, kind, load_version, session, why_not)
    }

    /// Takes a report of the test `id`; what its load is to do next.
    pub fn report_test(
        &self,
        id: u64,
        phase: &str,
        checks: u64,
        memory_bytes: Option<u64>,
    ) -> Result<LoadNext, TestError> {
        self.tuning.report_test(&self.tuning_home(), id, phase, checks, memory_bytes)
    }

    /// Has the settings in force that `piece` of the comparison `id`
    /// measures, and answers whether its load is to stop instead. **Writes to
    /// hardware**: what is applied, or what was there before it.
    pub fn switch_test(
        &self,
        id: u64,
        piece: u32,
        side: Side,
    ) -> Result<(bool, TestChange), TestError> {
        self.tuning.switch_test(&self.tuning_home(), &self.tuning_targets(), id, piece, side)
    }

    /// Ends the test `id` as the client that ran its load says, and answers
    /// what it came to. **A failure puts back what is applied**, which
    /// writes to hardware, and makes its profile `failed`.
    pub fn end_test(&self, id: u64, said: LoadSaid) -> Result<(TestResult, TestChange), TestError> {
        let home = self.tuning_home();
        let mut ended = self.tuning.end_test_as_reported(&home, &self.tuning_targets(), id, said)?;
        ended.1.lines.extend(self.settle_search());
        Ok(ended)
    }

    /// Has the test under way stopped, for the client `who`.
    pub fn cancel_test(&self, who: &str) -> Result<TestChange, TestError> {
        let cancelled = self.tuning.cancel_test(&self.tuning_home(), who);
        cancelled.ok_or_else(|| TestError::NotAvailable("no test is under way".to_owned()))
    }

    /// Hands a test under way one of the sampler's samples.
    pub fn test_sample(&self, event: &SampleEvent) {
        match event {
            SampleEvent::Gpu { gpu, sample } => self.tuning.sample_test(gpu, sample),
            SampleEvent::System { sample } => self.tuning.system_sample_test(sample),
        }
    }

    /// One look at a test under way, which may end it. **One that failed
    /// puts back what is applied**, which writes to hardware. Returns the
    /// lines for the log. With none under way it costs one look at memory.
    pub fn test_tick(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if self.test_under_way() {
            let (home, targets) = (self.tuning_home(), self.tuning_targets());
            lines.extend(self.tuning.tick_test(&home, &targets, self.on_battery()));
        }
        lines.extend(self.settle_search());
        lines
    }

    /// Ends a test under way for a stop of the service or a shutdown of
    /// Windows; `why` in the words of the log. Files only.
    pub fn end_test_for_stop(&self, why: &str) -> Vec<String> {
        let home = self.tuning_home();
        let mut lines = self.tuning.end_search_for_stop(&home, why);
        lines.extend(self.tuning.end_test_for_stop(&home, why));
        lines
    }

    /// What a start of the service finds of a test or a search that did not
    /// end, and what an engine that replaces another does of a search: after
    /// the recovery of what is applied, before anything is applied at start.
    /// Files only. Returns the lines for the log.
    pub fn test_at_start(&self) -> Vec<String> {
        let (home, session) = (self.tuning_home(), (self.boot_session)());
        let mut lines = self.tuning.test_at_start(&home, session);
        lines.extend(self.tuning.search_at_start(&home, session));
        lines
    }

    /// Whether [`Engine::test_tick`] has anything to do: a test or a search
    /// is under way, or one has left lines for the log. From memory.
    pub fn wants_test_tick(&self) -> bool {
        self.test_under_way() || self.search_under_way() || self.tuning.search.has_lines()
    }

    /// Whether the newest system sample says that the machine runs on its
    /// battery.
    pub(super) fn on_battery(&self) -> bool {
        self.latest_system().is_some_and(|sample| sample.on_ac == Some(false))
    }

    /// Has what is applied to `gpu` pass a stability test, without a load and
    /// in no time, for a test.
    #[cfg(any(test, feature = "testing"))]
    pub fn pass_stability_test(&self, gpu: &GpuId) -> TestResult {
        use std::sync::atomic::{AtomicU64, Ordering};
        let seconds = std::sync::Arc::new(AtomicU64::new(0));
        let read = std::sync::Arc::clone(&seconds);
        self.use_test_clock(std::sync::Arc::new(move || crate::validation::Moment {
            awake_ms: read.load(Ordering::SeqCst) * 1000,
            slept_ms: 0,
        }));
        let test = self.start_test(gpu, TestKind::Stability, "0.1.0").expect("it begins").id;
        for _ in 0..TestKind::Stability.least_seconds() {
            seconds.fetch_add(1, Ordering::SeqCst);
            let sample = gt_core::TelemetrySample {
                gpu_util_percent: Some(100),
                ..gt_core::TelemetrySample::empty(0)
            };
            self.test_sample(&SampleEvent::Gpu { gpu: gpu.clone(), sample });
            self.report_test(test, "heavy", 1, None).expect("it is under way");
        }
        let said = LoadSaid {
            end: gt_core::validation::LoadEnd::Clean,
            detail: None,
            every_kind_checked: true,
            checks: 1,
            measured: None,
            memory_bytes_per_s: None,
        };
        self.end_test(test, said).expect("it is under way").0
    }

    /// Gives the tests a clock of their own, for a test.
    #[cfg(any(test, feature = "testing"))]
    pub fn use_test_clock(&self, clock: crate::validation::TestClock) {
        self.tuning.validation.use_clock(clock);
    }
}
