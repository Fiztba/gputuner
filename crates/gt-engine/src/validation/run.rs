//! A test under way: what the service gathers while it runs, when it ends
//! without the client saying so, and what it came to. Pure: the moments,
//! the samples and the ends come from the caller.
//!
//! The client's word is taken for the load's answers and for nothing else.
//! That the test ran its whole length, that the GPU was busy, and that what
//! is under test was in force from beginning to end is the service's own to
//! see.

use gt_core::validation::{
    lasted_words, Comparison, Difference, FailedIn, LoadEnd, Measured, Side, TestEnding, TestFigures,
    TestKind, TestOutcome, TestResult, TestRun, COMPARISON_ORDER, PIECE_SECONDS,
};
use gt_core::{GpuId, SystemSample, TelemetrySample, TuningValues};

use super::heat::{is_hot, Heat};
use super::silence::Silence;

/// How long the service waits for the next report. The client sends one a
/// second, also while its load says nothing: a GPU that hangs is not a client
/// that is gone.
pub(crate) const SILENT_AFTER_MS: u64 = 10_000;

/// How long it waits for the client to say that the load has ended, once the
/// load was told to stop.
pub(crate) const STOPS_WITHIN_MS: u64 = 10_000;

/// By how much a run may fall short of its length and still have had it: the
/// client counts from the load's start, the service from its own.
const SHORT_BY_MS: u64 = 3_000;

/// From which use on a GPU counts as busy, in percent. Only the voltage of
/// a busy one counts as tested: below that, the use of a second and the
/// voltage of an instant of it can belong to a load and to its pause.
const BUSY_PERCENT: u32 = 90;

/// How much of the samples has to show a busy GPU, in percent. The cycle of
/// the stability test rests in about a quarter of its time.
const BUSY_SHARE: u64 = 50;

/// The same for a step of a search, whose load rests more often.
const HARD_BUSY_SHARE: u64 = 25;

/// How much of the samples has to say how busy the GPU was at all, in
/// percent.
const KNOWN_SHARE: u64 = 50;

/// A moment on the clocks a test is timed by, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Moment {
    /// Of a clock that only runs while the machine is awake.
    pub awake_ms: u64,
    /// How long the machine has slept since Windows started.
    pub slept_ms: u64,
}

/// The profile under test, with the values it held when the test began: a
/// result is the profile's only while it holds them still.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tested {
    pub id: String,
    pub values: TuningValues,
}

/// What is under test, and on what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Subject {
    pub gpu: GpuId,
    pub kind: TestKind,
    /// The values applied; `None` for the GPU's own settings.
    pub values: Option<TuningValues>,
    /// When they were applied: tells an apply of the same values from this
    /// one.
    pub applied_at_unix_s: Option<u64>,
    /// The profile they are, when they are exactly a profile's, applied as it or by hand.
    pub profile: Option<Tested>,
    /// The power limit among the values, when it lies above the factory
    /// maximum.
    pub raised_power_limit_mw: Option<u32>,
    pub driver_version: Option<String>,
    pub vbios_version: Option<String>,
    pub load_version: String,
    /// For a step of a search: how long it runs at least and at most, in
    /// seconds. `None` for a test a client asked for.
    pub search_step: Option<(u32, u32)>,
}

impl Subject {
    /// How long its test runs at least and at most, in seconds.
    pub(crate) fn length(&self) -> (u32, u32) {
        self.search_step.unwrap_or((self.kind.least_seconds(), self.kind.seconds()))
    }
}

/// Why a test ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum End {
    /// The client said how its load ended.
    Load { end: LoadEnd, every_kind_checked: bool, detail: Option<String> },
    /// No report came any more.
    Silent,
    /// The machine slept.
    Slept,
    /// The power adapter was unplugged.
    OnBattery,
    /// What was applied was found gone while it was tested, with the
    /// incident's sentence.
    Gone(String),
    /// Something else changed what a step of a search has applied, with the
    /// sentence about it.
    Meddled(String),
    /// What was applied was put back or replaced on purpose.
    Changed,
    /// The test was cancelled, and the load did not say that it ended.
    Cancelled,
    /// What is applied could not be switched off or on for a comparison:
    /// why, and what became of it.
    NotSwitched(String),
    /// The service stops, or Windows shuts down: the words of the log.
    ServiceStops(String),
}

impl End {
    /// Whether the user stopped it: with `gputuner test cancel`, the window's
    /// Stop or Ctrl+C. Such a test says nothing and is not kept.
    pub(crate) fn by_the_user(&self) -> bool {
        matches!(self, Self::Cancelled | Self::Load { end: LoadEnd::Stopped, .. })
    }

    /// Whether the GPU or its driver went wrong under the load.
    pub(crate) fn is_trouble(&self) -> bool {
        let bad = |end: &LoadEnd| matches!(end, LoadEnd::Wrong | LoadEnd::Lost | LoadEnd::Crashed);
        matches!(self, Self::Load { end, .. } if bad(end))
    }
}

/// What the samples of a test come to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Gathered {
    samples: u64,
    use_known: u64,
    busy: u64,
    voltage: Option<(u32, u32)>,
    power_sum_mw: u64,
    power_samples: u64,
    power_peak_mw: Option<u32>,
    core_peak_mc: Option<i32>,
    hotspot_peak_mc: Option<i32>,
    /// The last voltage that was read, of a busy GPU or not.
    last_voltage_uv: Option<u32>,
}

/// An average.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Average {
    sum: u64,
    count: u64,
}

impl Average {
    fn add(&mut self, value: Option<u32>) {
        if let Some(value) = value {
            *self = Self { sum: self.sum + u64::from(value), count: self.count + 1 };
        }
    }

    fn value(self) -> Option<u32> {
        u32::try_from(self.sum.checked_div(self.count)?).ok()
    }
}

impl Gathered {
    fn add(&mut self, sample: &TelemetrySample) {
        let busy = sample.gpu_util_percent.is_some_and(|percent| percent >= BUSY_PERCENT);
        self.samples += 1;
        self.use_known += u64::from(sample.gpu_util_percent.is_some());
        self.busy += u64::from(busy);
        if let Some(uv) = sample.core_voltage_uv.filter(|_| busy) {
            let (low, high) = self.voltage.unwrap_or((uv, uv));
            self.voltage = Some((low.min(uv), high.max(uv)));
        }
        if let Some(mw) = sample.power_mw {
            self.power_sum_mw += u64::from(mw);
            self.power_samples += 1;
            self.power_peak_mw = self.power_peak_mw.max(Some(mw));
        }
        self.last_voltage_uv = sample.core_voltage_uv.or(self.last_voltage_uv);
        self.core_peak_mc = self.core_peak_mc.max(sample.core_temp_mc);
        self.hotspot_peak_mc = self.hotspot_peak_mc.max(sample.hotspot_temp_mc);
    }

    /// Why the samples do not show that the GPU was loaded, which `share` of
    /// them has to, in percent; `None` when they do.
    fn not_loaded(&self, share: u64) -> Option<&'static str> {
        if self.samples == 0 || self.use_known * 100 < self.samples * KNOWN_SHARE {
            return Some("how busy the GPU was could not be read, so it is not known that it was tested");
        }
        (self.busy * 100 < self.use_known * share)
            .then_some("the GPU was not busy for enough of the time, so it was not tested")
    }

    fn power_avg_mw(&self) -> Option<u32> {
        let average = self.power_sum_mw.checked_div(self.power_samples)?;
        u32::try_from(average).ok()
    }
}

/// The full load in the cycle of a stability test.
const HEAVY: &str = "heavy";

/// The part of that cycle that draws little, in which the clock is at its
/// highest.
const NARROW: &str = "narrow";

/// How often the battery gave power while the machine was on mains.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Battery {
    known: u32,
    helped: u32,
}

/// What the load is to do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadNext {
    /// To go on.
    GoOn,
    /// To end as one whose time is up: it has run long enough.
    Finish,
    /// To stop: the test was cancelled, or has ended already.
    Stop,
}

/// The phase of the load whose power and temperature a comparison compares:
/// the full load.
const FULL: &str = "full";

/// How long after its beginning such a phase counts, as the load counts it.
const COUNTS_AFTER_MS: u64 = 2_000;

/// The service's readings of one side of a comparison, under the full load.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Seen {
    power_mw: (u64, u32),
    core_temp_mc: (i64, u32),
    /// How many readings there were, and in how many of them the temperature
    /// was what limited the GPU.
    limited: (u32, u32),
}

impl Seen {
    fn add(&mut self, sample: &TelemetrySample) {
        if let Some(mw) = sample.power_mw {
            self.power_mw = (self.power_mw.0 + u64::from(mw), self.power_mw.1 + 1);
        }
        if let Some(mc) = sample.core_temp_mc {
            let (sum, count) = self.core_temp_mc;
            self.core_temp_mc = (sum + i64::from(mc), count + 1);
        }
        self.limited = (self.limited.0 + 1, self.limited.1 + u32::from(is_hot(sample)));
    }

    /// Whether the temperature limited it for most of the time.
    fn is_heat_limited(&self) -> bool {
        let (readings, hot) = self.limited;
        hot * 2 > readings
    }

    fn power(&self) -> Option<u32> {
        let average = self.power_mw.0.checked_div(u64::from(self.power_mw.1))?;
        u32::try_from(average).ok()
    }

    fn core_temp(&self) -> Option<i32> {
        let average = self.core_temp_mc.0.checked_div(i64::from(self.core_temp_mc.1))?;
        i32::try_from(average).ok()
    }
}

/// What a comparison has come to so far.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Compared {
    /// The piece under way and what is in force for it; `None` before the
    /// first, during the warm-up, when the tune is in force.
    piece: Option<(u32, Side)>,
    /// Since when that is in force.
    since: Moment,
    own: Seen,
    tune: Seen,
    /// What the load measured, once it ran to its end.
    measured: Option<Measured>,
}

/// A test under way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Run {
    pub id: u64,
    pub subject: Subject,
    pub started_at_unix_s: u64,
    began: Moment,
    silence: Silence,
    told_to_stop: Option<Moment>,
    phase: Option<String>,
    /// Since when it reports that phase.
    phase_since: Moment,
    checks: u64,
    memory_bytes: Option<u64>,
    gathered: Gathered,
    heat: Heat,
    battery: Battery,
    compared: Compared,
    /// The core clock under the full load, and where it is at its highest.
    clocks: (Average, Average),
    /// How fast the memory was, in bytes a second, once the load has said it.
    memory_per_s: Option<u64>,
}

/// What a client says that its load counted and measured.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Counted {
    /// How many answers it checked.
    pub checks: u64,
    /// What a comparison measured.
    pub measured: Option<Measured>,
    /// How fast the memory was, in bytes a second.
    pub memory_per_s: Option<u64>,
}

impl Run {
    pub(crate) fn new(id: u64, subject: Subject, started_at_unix_s: u64, now: Moment) -> Self {
        Self {
            id,
            subject,
            started_at_unix_s,
            began: now,
            silence: Silence::broken(now),
            told_to_stop: None,
            phase: None,
            phase_since: now,
            checks: 0,
            memory_bytes: None,
            gathered: Gathered::default(),
            heat: Heat::default(),
            battery: Battery::default(),
            compared: Compared::default(),
            clocks: Default::default(),
            memory_per_s: None,
        }
    }

    fn lasted_ms(&self, now: Moment) -> u64 {
        now.awake_ms.saturating_sub(self.began.awake_ms)
    }

    fn lasted_s(&self, now: Moment) -> u32 {
        u32::try_from(self.lasted_ms(now) / 1000).unwrap_or(u32::MAX)
    }

    /// Takes a report of the client. What the load is to do next.
    pub(crate) fn report(
        &mut self,
        phase: String,
        checks: u64,
        memory_bytes: Option<u64>,
        now: Moment,
    ) -> LoadNext {
        self.silence = Silence::broken(now);
        // Without one, the load has not said yet what it does.
        let phase = Some(phase).filter(|phase| !phase.is_empty());
        if self.phase != phase {
            self.phase_since = now;
        }
        self.phase = phase;
        self.checks = self.checks.max(checks);
        self.memory_bytes = memory_bytes.or(self.memory_bytes);
        if self.told_to_stop.is_some() {
            LoadNext::Stop
        } else if self.has_run_enough(now) {
            LoadNext::Finish
        } else {
            LoadNext::GoOn
        }
    }

    /// Whether a test of the answers has run long enough: its least time,
    /// and until the heat has settled, but not past its longest. A comparison
    /// ends by itself.
    fn has_run_enough(&self, now: Moment) -> bool {
        let (least, most) = self.subject.length();
        let has_had = |seconds: u32| self.lasted_ms(now) >= u64::from(seconds) * 1000;
        self.subject.kind != TestKind::Comparison
            && has_had(least)
            && (self.heat.has_settled(now.awake_ms) != Some(false) || has_had(most))
    }

    /// The core clock under the full load of the cycle, and where it was at
    /// its highest, in kHz.
    pub(crate) fn clocks_khz(&self) -> (Option<u32>, Option<u32>) {
        (self.clocks.0.value(), self.clocks.1.value())
    }

    /// Has the load told to stop with the next report. False when it has
    /// been already.
    pub(crate) fn cancel(&mut self, now: Moment) -> bool {
        let first = self.told_to_stop.is_none();
        self.told_to_stop.get_or_insert(now);
        first
    }

    pub(crate) fn sample(&mut self, sample: &TelemetrySample, now: Moment) {
        self.gathered.add(sample);
        let since = now.awake_ms.saturating_sub(self.phase_since.awake_ms);
        let heavy = self.phase.as_deref() == Some(HEAVY) && since >= COUNTS_AFTER_MS;
        self.heat.add(sample, heavy, now.awake_ms);
        if heavy {
            self.clocks.0.add(sample.core_clock_khz);
        }
        if self.phase.as_deref() == Some(NARROW) && since >= COUNTS_AFTER_MS {
            self.clocks.1.add(sample.core_clock_khz);
        }
        if self.phase.as_deref() != Some(FULL) || since < COUNTS_AFTER_MS {
            return;
        }
        match self.compared.piece {
            Some((_, Side::Own)) => self.compared.own.add(sample),
            Some((_, Side::Tune)) => self.compared.tune.add(sample),
            None => {}
        }
    }

    /// Gathers one sample of the machine's.
    pub(crate) fn system_sample(&mut self, sample: &SystemSample) {
        self.battery.known += u32::from(sample.battery_assist.is_some());
        self.battery.helped += u32::from(sample.battery_assist == Some(true));
    }

    /// Notes that `side` is in force for `piece` of a comparison. The change
    /// counts as a word of the client's.
    pub(crate) fn switched(&mut self, piece: u32, side: Side, now: Moment) {
        self.silence = Silence::broken(now);
        self.phase = None;
        self.compared.piece = Some((piece, side));
        self.compared.since = now;
    }

    /// Whether what is applied is switched off for the piece under way.
    pub(crate) fn on_its_own(&self) -> bool {
        matches!(self.compared.piece, Some((_, Side::Own)))
    }

    /// Whether it has been told to stop.
    pub(crate) fn is_stopping(&self) -> bool {
        self.told_to_stop.is_some()
    }

    /// Takes what the load counted and measured, once it has ended.
    pub(crate) fn counted(&mut self, counted: Counted) {
        self.checks = self.checks.max(counted.checks);
        self.compared.measured = counted.measured;
        self.memory_per_s = counted.memory_per_s;
    }

    /// How fast the memory was, in bytes a second, where the load said it.
    pub(crate) fn memory_per_s(&self) -> Option<u64> {
        self.memory_per_s
    }

    /// What the load of a comparison measured, once it ran to its end.
    pub(crate) fn speeds(&self) -> Option<&Measured> {
        self.compared.measured.as_ref()
    }

    /// What a comparison came to; `None` when it did not run to its end.
    fn comparison(&self) -> Option<Comparison> {
        let Compared { own, tune, measured, .. } = &self.compared;
        let measured = measured.as_ref()?;
        let [full, narrow, memory] = measured.differences()?;
        Some(Comparison {
            full,
            narrow,
            memory,
            power_own_mw: own.power(),
            power_tune_mw: tune.power(),
            core_temp_own_mc: own.core_temp(),
            core_temp_tune_mc: tune.core_temp(),
            warm_up_s: u32::try_from(measured.warm_up_ms / 1000).unwrap_or(u32::MAX),
            settled: measured.settled,
            heat_limited: own.is_heat_limited() && tune.is_heat_limited(),
        })
    }

    /// The end that nobody reports: the reports stopped, the machine slept,
    /// or the load did not stop when it was told to.
    pub(crate) fn overdue(&mut self, now: Moment) -> Option<End> {
        let silent_ms = self.silence.look(now);
        // The jitter of the two counts is far below a second.
        if now.slept_ms > self.began.slept_ms + 1000 {
            return Some(End::Slept);
        }
        let since = |then: Moment| now.awake_ms.saturating_sub(then.awake_ms);
        if self.told_to_stop.is_some_and(|told| since(told) >= STOPS_WITHIN_MS) {
            return Some(End::Cancelled);
        }
        (silent_ms >= SILENT_AFTER_MS).then_some(End::Silent)
    }

    /// How long it still takes, in seconds, and whether that is at most: what
    /// is left of a stability test's least time, then of its longest; of a
    /// comparison what is left of its longest while it warms up, then of its
    /// pieces.
    fn left(&self, now: Moment) -> (u32, bool) {
        let ((least, most), lasted) = (self.subject.length(), self.lasted_s(now));
        if self.subject.kind != TestKind::Comparison && lasted < least {
            return (least - lasted, false);
        }
        let Some((piece, _)) = self.compared.piece else {
            return (most.saturating_sub(lasted), true);
        };
        let into = now.awake_ms.saturating_sub(self.compared.since.awake_ms) / 1000;
        let after = (COMPARISON_ORDER.len() as u32).saturating_sub(piece) * PIECE_SECONDS;
        (after + PIECE_SECONDS.saturating_sub(u32::try_from(into).unwrap_or(u32::MAX)), false)
    }

    /// The test as clients see it.
    pub(crate) fn seen(&self, now: Moment) -> TestRun {
        let (left_s, at_most) = self.left(now);
        let (_, most) = self.subject.length();
        TestRun {
            id: self.id,
            gpu: self.subject.gpu.clone(),
            kind: self.subject.kind,
            profile: self.subject.profile.as_ref().map(|profile| profile.id.clone()),
            values: self.subject.values,
            started_at_unix_s: self.started_at_unix_s,
            seconds: most,
            lasted_s: self.lasted_s(now).min(most),
            left_s,
            at_most,
            phase: self.phase.clone(),
            checks: self.checks,
            stopping: self.told_to_stop.is_some(),
            piece: self.compared.piece.map(|(piece, _)| piece),
        }
    }

    /// What the test came to, when it ended as `end` at `now`.
    pub(crate) fn result(&self, end: &End, now: Moment, at_unix_s: u64) -> TestResult {
        let (outcome, detail) = self.verdict(end, now);
        let comparison = self.comparison().filter(|_| outcome == TestOutcome::Measured);
        let ending = (self.subject.kind == TestKind::Stability && outcome == TestOutcome::Passed)
            .then(|| self.ending(now));
        let failed_in = (outcome == TestOutcome::Failed)
            .then(|| FailedIn {
                phase: self.phase.clone(),
                voltage_uv: self.gathered.last_voltage_uv,
            })
            .filter(|seen| seen.phase.is_some() || seen.voltage_uv.is_some());
        let figures = TestFigures { ending, failed_in, ..self.figures(now) };
        TestResult { comparison, ..result_of(&self.subject, outcome, detail, at_unix_s, figures) }
    }

    /// How the GPU ran over the last two minutes.
    fn ending(&self, now: Moment) -> TestEnding {
        let full = self.heat.under_full_load(now.awake_ms);
        let [core_temp_mc, hotspot_temp_mc, memory_temp_mc] = self.heat.temps_mc(now.awake_ms);
        TestEnding {
            settled: self.heat.has_settled(now.awake_ms),
            full_power_mw: full.power_mw,
            limited_by: full.limited_by,
            raised_power_limit_mw: self.subject.raised_power_limit_mw,
            core_temp_mc,
            hotspot_temp_mc,
            memory_temp_mc,
            battery_helped: self.battery.helped * 10 > self.battery.known,
        }
    }

    fn figures(&self, now: Moment) -> TestFigures {
        let gathered = &self.gathered;
        TestFigures {
            lasted_s: self.lasted_s(now),
            checks: self.checks,
            memory_bytes: self.memory_bytes,
            voltage_min_uv: gathered.voltage.map(|(low, _)| low),
            voltage_max_uv: gathered.voltage.map(|(_, high)| high),
            power_avg_mw: gathered.power_avg_mw(),
            power_peak_mw: gathered.power_peak_mw,
            core_temp_peak_mc: gathered.core_peak_mc,
            hotspot_temp_peak_mc: gathered.hotspot_peak_mc,
            failed_in: None,
            ending: None,
        }
    }

    fn verdict(&self, end: &End, now: Moment) -> (TestOutcome, String) {
        use TestOutcome::{Failed, Measured, NotFinished, Passed};
        let after = match self.lasted_s(now) {
            0 => "in the first second".to_owned(),
            seconds => format!("after {}", lasted_words(seconds)),
        };
        let said = |detail: &Option<String>| match detail {
            Some(detail) => format!(": {detail}"),
            None => String::new(),
        };
        // With the GPU's own settings in force the tune is not to blame.
        let (failed, alone) = if self.on_its_own() {
            (NotFinished, " with its own settings, so that says nothing against the tune")
        } else {
            (Failed, "")
        };
        match end {
            End::Load { end: LoadEnd::Clean, every_kind_checked, .. } => {
                let (least, _) = self.subject.length();
                if self.lasted_ms(now) + SHORT_BY_MS < u64::from(least) * 1000 {
                    let due = lasted_words(least);
                    return (NotFinished, format!("the load ended {after}, before its {due} were up"));
                }
                if !every_kind_checked {
                    return (NotFinished, "the load did not check every kind of work".to_owned());
                }
                let hard = self.subject.kind == TestKind::Check;
                let share = if hard { HARD_BUSY_SHARE } else { BUSY_SHARE };
                if let Some(why) = self.gathered.not_loaded(share) {
                    return (NotFinished, why.to_owned());
                }
                match (self.subject.kind, self.comparison()) {
                    (TestKind::Stability | TestKind::Check, _) => {
                        // The load's count may end a moment before the service's.
                        let minutes = (self.lasted_ms(now) + SHORT_BY_MS) / 60_000;
                        let whole = lasted_words(u32::try_from(minutes * 60).unwrap_or(u32::MAX));
                        (Passed, format!("every answer was right for {whole}"))
                    }
                    (TestKind::Comparison, Some(found)) => (Measured, compared_words(found.full)),
                    (TestKind::Comparison, None) => {
                        (NotFinished, "the load did not measure every piece".to_owned())
                    }
                }
            }
            End::Load { end: LoadEnd::Wrong, detail, .. } => {
                (failed, format!("the GPU gave a wrong answer {after}{alone}{}", said(detail)))
            }
            End::Load { end: LoadEnd::Lost, detail, .. } => {
                (failed, format!("the GPU stopped answering {after}{alone}{}", said(detail)))
            }
            End::Load { end: LoadEnd::Crashed, detail, .. } => {
                let what = "the load crashed inside the graphics driver";
                (failed, format!("{what} {after}{alone}{}", said(detail)))
            }
            End::Load { end: LoadEnd::Unusable, detail, .. } => {
                (NotFinished, format!("the load could not go on {after}{}", said(detail)))
            }
            End::Load { end: LoadEnd::Stopped, .. } | End::Cancelled => {
                (NotFinished, format!("it was stopped {after}"))
            }
            End::NotSwitched(why) => {
                (NotFinished, format!("what is applied could not be switched {after}: {why}"))
            }
            End::Silent => {
                (NotFinished, format!("the program that ran the load was not heard of any more {after}"))
            }
            End::Slept => (NotFinished, format!("the machine went to sleep {after}")),
            End::OnBattery => (NotFinished, format!("the power adapter was unplugged {after}")),
            End::Gone(incident) => {
                (Failed, format!("what was applied was lost {after}: {incident}"))
            }
            End::Meddled(what) => {
                (NotFinished, format!("something else changed what was applied {after}: {what}"))
            }
            End::Changed => (NotFinished, format!("what was applied was changed {after}")),
            End::ServiceStops(why) => (NotFinished, format!("it ended {after} {why}")),
        }
    }
}

/// What a comparison found under the full load, as a sentence. Pure.
pub(crate) fn compared_words(full: Difference) -> String {
    match full.in_words() {
        Some(words) => format!("at full load it is {words} than the GPU's own settings"),
        None => "at full load no difference to the GPU's own settings was measured".to_owned(),
    }
}

/// What a test found under way at a start of the service in the same run of
/// Windows came to.
const SERVICE_DIED: &str = "the service ended while the test ran";

/// What one found in another run of Windows came to.
const WENT_DOWN: &str = "the machine went down while the test ran";

/// The same, when what is applied was switched off for a comparison.
const WENT_DOWN_ALONE: &str = "the machine went down while the GPU ran with its own settings, so \
                               that says nothing against the tune";

/// A result of `subject`.
fn result_of(
    subject: &Subject,
    outcome: TestOutcome,
    detail: String,
    at_unix_s: u64,
    figures: TestFigures,
) -> TestResult {
    TestResult {
        kind: subject.kind,
        outcome,
        detail,
        at_unix_s,
        driver_version: subject.driver_version.clone(),
        vbios_version: subject.vbios_version.clone(),
        load_version: subject.load_version.clone(),
        figures,
        comparison: None,
    }
}

/// What a test of `subject` came to that a start of the service found under
/// way: in the same run of Windows (`same_run`) the service had ended, in
/// another one the machine had. `laid_aside` says that the subject was
/// switched off at that moment.
pub(crate) fn found_at_start(
    subject: &Subject,
    same_run: bool,
    laid_aside: bool,
    at_unix_s: u64,
) -> TestResult {
    let (outcome, detail) = match (same_run, laid_aside) {
        (true, _) => (TestOutcome::NotFinished, SERVICE_DIED),
        (false, true) => (TestOutcome::NotFinished, WENT_DOWN_ALONE),
        (false, false) => (TestOutcome::Failed, WENT_DOWN),
    };
    result_of(subject, outcome, detail.to_owned(), at_unix_s, TestFigures::default())
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
