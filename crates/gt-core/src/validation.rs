//! Tests of a tune, as clients see them and as they are stored ("Milestone
//! 3: validation" in `docs/ARCHITECTURE.md`). Plain data and the rules that
//! need nothing else.
//!
//! A test is run by a client: it makes the load, and says what the load's
//! answers came to. The service keeps the record, watches the GPU meanwhile
//! and decides what the test came to.

use serde::{Deserialize, Serialize};

use crate::control::TuningValues;
use crate::identity::GpuId;
use crate::limiter::LimiterReason;

/// How long the stability test has to run to count (owner, 2026-12-21).
pub const STABILITY_SECONDS: u32 = 600;

/// The longest it runs: it goes on after [`STABILITY_SECONDS`] while the GPU
/// is still getting warmer, so that its end is as hot as the GPU gets.
pub const STABILITY_MOST_SECONDS: u32 = 1200;

/// The longest a comparison lasts, in seconds: a warm-up of at most five
/// minutes, eight pieces, and some for the changes in between.
pub const COMPARISON_SECONDS: u32 = 460;

/// How long one piece of a comparison is measured, in seconds.
pub const PIECE_SECONDS: u32 = 18;

/// The least a comparison can last: a warm-up of a minute, and the pieces.
const COMPARISON_LEAST_SECONDS: u32 = 204;

/// What a test asks. Serialised as a plain `snake_case` string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestKind {
    /// Does the GPU compute correctly?
    Stability,
    /// How fast is the tune against the GPU's own settings?
    Comparison,
    /// A step of the auto-tuner's search: a short stretch of the hard load.
    /// Only the service begins one, and it is no result of a profile's.
    Check,
}

/// How long a step of a search up the curve lasts, in seconds.
pub const CHECK_SECONDS: u32 = 60;

impl TestKind {
    /// How long it runs at most, in seconds.
    pub const fn seconds(self) -> u32 {
        match self {
            TestKind::Stability => STABILITY_MOST_SECONDS,
            TestKind::Comparison => COMPARISON_SECONDS,
            TestKind::Check => CHECK_SECONDS,
        }
    }

    /// How long it has to have run to say anything, in seconds.
    pub const fn least_seconds(self) -> u32 {
        match self {
            TestKind::Stability => STABILITY_SECONDS,
            TestKind::Comparison => COMPARISON_LEAST_SECONDS,
            TestKind::Check => CHECK_SECONDS,
        }
    }
}

/// What a test came to. Serialised as a plain `snake_case` string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestOutcome {
    /// It ran its whole length and nothing was wrong.
    Passed,
    /// An answer was wrong, or the driver or the machine went down.
    Failed,
    /// It ended before it could say anything: neither passed nor failed.
    NotFinished,
    /// A comparison ran to its end: there is nothing in it to pass.
    Measured,
}

/// One of the two settings a comparison measures in turn. Serialised as a
/// plain `snake_case` string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// The GPU's own settings: what was there before the tune.
    Own,
    /// The tune.
    Tune,
}

/// The pieces of a comparison, in order (the load's order:
/// `crates/gt-load/src/run/compare.rs`). It ends with the tune, which is
/// what is applied.
pub const COMPARISON_ORDER: [Side; 8] = [
    Side::Own,
    Side::Tune,
    Side::Tune,
    Side::Own,
    Side::Tune,
    Side::Own,
    Side::Own,
    Side::Tune,
];

/// How fast one piece of a comparison ran, by the GPU's own clock: rounds of
/// arithmetic a second, and bytes a second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PieceSpeeds {
    /// What was in force.
    pub side: Side,
    /// Under the full load.
    pub full: u64,
    /// Of work that leaves most of the GPU idle and so runs at the highest
    /// clock.
    pub narrow: u64,
    /// Of the memory.
    pub memory: u64,
}

/// What the load of a comparison measured, as the client hands it on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Measured {
    /// How long the warm-up took, in milliseconds.
    pub warm_up_ms: u64,
    /// Whether the speed held still at the end of the warm-up.
    pub settled: bool,
    /// The pieces, in order.
    pub pieces: Vec<PieceSpeeds>,
}

/// How much faster the tune was than the GPU's own settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Difference {
    /// In hundredths of a percent; negative when the tune was slower.
    pub hundredths: i32,
    /// Whether every piece of the one side was faster than every piece of
    /// the other. Where the two overlap no difference was measured,
    /// whatever `hundredths` says.
    pub clear: bool,
}

impl Difference {
    /// The means of the two sides against each other; `None` when a side has
    /// no piece, or one that did nothing. Pure.
    pub fn of(own: &[u64], tune: &[u64]) -> Option<Self> {
        let ends = |side: &[u64]| Some((*side.iter().min()?, *side.iter().max()?));
        let (own_ends, tune_ends) = (ends(own)?, ends(tune)?);
        if own_ends.0 == 0 || tune_ends.0 == 0 {
            return None;
        }
        let mean = |side: &[u64]| {
            side.iter().map(|&speed| speed as f64).sum::<f64>() / side.len() as f64
        };
        let hundredths = ((mean(tune) / mean(own) - 1.0) * 10_000.0).round();
        Some(Self {
            hundredths: hundredths.clamp(-10_000.0, 1_000_000.0) as i32,
            clear: own_ends.1 < tune_ends.0 || tune_ends.1 < own_ends.0,
        })
    }

    /// In words, to a tenth of a percent: `1.8 % faster`. `None` when no
    /// difference was measured, or one that rounds to nothing. Pure.
    pub fn in_words(&self) -> Option<String> {
        let tenths = (self.hundredths.unsigned_abs() + 5) / 10;
        let word = if self.hundredths > 0 { "faster" } else { "slower" };
        (self.clear && tenths > 0).then(|| format!("{}.{} % {word}", tenths / 10, tenths % 10))
    }
}

/// What a comparison came to. The speeds are the load's; the powers and the
/// temperatures are the service's own readings under the full load.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comparison {
    /// Under the full load.
    pub full: Difference,
    /// At the highest clock.
    pub narrow: Difference,
    /// Of the memory.
    pub memory: Difference,
    /// The average power with the GPU's own settings, in milliwatts.
    pub power_own_mw: Option<u32>,
    /// The same with the tune.
    pub power_tune_mw: Option<u32>,
    /// The average core temperature with the GPU's own settings, in
    /// thousandths of a degree Celsius.
    pub core_temp_own_mc: Option<i32>,
    /// The same with the tune.
    pub core_temp_tune_mc: Option<i32>,
    /// How long the warm-up took, in seconds.
    pub warm_up_s: u32,
    /// Whether the GPU's speed held still when the measuring began. Without
    /// that a small difference is less certain.
    pub settled: bool,
    /// Whether the temperature limited the full load of both sides for most
    /// of the time: what a tune could gain there was not seen. False when it
    /// did not, and when it is not known.
    #[serde(default)]
    pub heat_limited: bool,
}

impl Measured {
    /// The three differences: full load, highest clock, memory. `None` when
    /// the pieces are not those of [`COMPARISON_ORDER`], or one did nothing.
    /// Pure.
    pub fn differences(&self) -> Option<[Difference; 3]> {
        if !self.pieces.iter().map(|piece| piece.side).eq(COMPARISON_ORDER) {
            return None;
        }
        let of = |speed: fn(&PieceSpeeds) -> u64| {
            let side = |side: Side| -> Vec<u64> {
                self.pieces.iter().filter(|piece| piece.side == side).map(speed).collect()
            };
            Difference::of(&side(Side::Own), &side(Side::Tune))
        };
        Some([of(|p| p.full)?, of(|p| p.narrow)?, of(|p| p.memory)?])
    }
}

/// How the load ended, as the client that ran it says. Serialised as a
/// plain `snake_case` string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoadEnd {
    /// Its time was up and every answer was right.
    Clean,
    /// An answer was wrong.
    Wrong,
    /// The device was lost: the driver was reset, or the GPU does not
    /// answer any more.
    Lost,
    /// The load crashed inside the graphics driver's libraries.
    Crashed,
    /// The load could not be run, or not any longer, for a reason that says
    /// nothing about the GPU.
    Unusable,
    /// It was stopped.
    Stopped,
}

/// What a test measured, by the service's own readings but for `checks` and
/// `memory_bytes`, which are the load's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestFigures {
    /// How long it ran, in seconds.
    pub lasted_s: u32,
    /// How many answers were checked.
    pub checks: u64,
    /// How much of the GPU's memory was tested, in bytes.
    pub memory_bytes: Option<u64>,
    /// The lowest core voltage the GPU was seen at while it was busy, in
    /// microvolts. A point of the V/F curve outside the two was not tested.
    pub voltage_min_uv: Option<u32>,
    /// The highest.
    pub voltage_max_uv: Option<u32>,
    /// The average power, in milliwatts.
    pub power_avg_mw: Option<u32>,
    /// The highest power.
    pub power_peak_mw: Option<u32>,
    /// The highest core temperature, in thousandths of a degree Celsius.
    pub core_temp_peak_mc: Option<i32>,
    /// The highest hotspot temperature.
    pub hotspot_temp_peak_mc: Option<i32>,
    /// Where a test failed; left out for one that did not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_in: Option<FailedIn>,
    /// How the GPU ran at the end of a stability test that was passed; left
    /// out for any other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ending: Option<TestEnding>,
}

/// What the GPU did when a test failed, as far as it was seen: what the load
/// last said, and the service's last reading before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailedIn {
    /// The part of the load, in its own word.
    pub phase: Option<String>,
    /// The core voltage, in microvolts.
    pub voltage_uv: Option<u32>,
}

/// How the GPU ran over the last two minutes of a stability test, by the
/// service's own readings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestEnding {
    /// Whether its temperatures had stopped rising; `None` when none could be
    /// read.
    pub settled: Option<bool>,
    /// The average power under the full load, in milliwatts.
    pub full_power_mw: Option<u32>,
    /// What limited the GPU for most of the full load: the temperature or
    /// the power; `None` when it was neither, or is not known.
    pub limited_by: Option<LimiterReason>,
    /// The power limit under test, in milliwatts, when it lies above the
    /// GPU's factory maximum.
    pub raised_power_limit_mw: Option<u32>,
    /// The average core temperature, in thousandths of a degree Celsius.
    pub core_temp_mc: Option<i32>,
    /// The average hotspot temperature.
    pub hotspot_temp_mc: Option<i32>,
    /// The average memory temperature.
    pub memory_temp_mc: Option<i32>,
    /// Whether the battery had to help: it gave power, on mains, for more
    /// than a tenth of the whole test.
    pub battery_helped: bool,
}

impl TestEnding {
    /// Whether the full load drew what the raised power limit allows, to a
    /// tenth; `None` when there is no such limit, or the power is not known.
    /// A pass says nothing of power that was never drawn. Pure.
    pub fn reached_the_raised_limit(&self) -> Option<bool> {
        let (limit, drawn) = (self.raised_power_limit_mw?, self.full_power_mw?);
        Some(u64::from(drawn) * 10 >= u64::from(limit) * 9)
    }
}

/// What one test came to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestResult {
    /// Which test.
    pub kind: TestKind,
    /// What it came to.
    pub outcome: TestOutcome,
    /// Why, as a plain sentence.
    pub detail: String,
    /// When it ended, in seconds since the Unix epoch.
    pub at_unix_s: u64,
    /// The graphics driver it ran on.
    pub driver_version: Option<String>,
    /// The GPU's firmware version.
    pub vbios_version: Option<String>,
    /// The version of the load.
    pub load_version: String,
    /// What was measured.
    pub figures: TestFigures,
    /// What a comparison came to; left out for any other test, and for one
    /// that did not run to its end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparison: Option<Comparison>,
}

impl TestResult {
    /// Whether it is a pass that still counts on this driver and firmware.
    /// A version that is not known, then or now, does not count: it cannot
    /// be told whether it is the same. Pure.
    pub fn counts_on(&self, driver: Option<&str>, vbios: Option<&str>) -> bool {
        let same = |then: &Option<String>, now: Option<&str>| then.is_some() && then.as_deref() == now;
        self.outcome == TestOutcome::Passed
            && same(&self.driver_version, driver)
            && same(&self.vbios_version, vbios)
    }
}

/// The newest result of each test a profile has, for the values it holds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileTests {
    /// Of the stability test. One that was not finished is never kept here.
    /// A wrong answer found during a comparison is kept here too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stability: Option<TestResult>,
    /// Of the comparison, when it ran to its end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparison: Option<TestResult>,
}

impl ProfileTests {
    /// Whether there is no result at all.
    pub fn is_empty(&self) -> bool {
        self.stability.is_none() && self.comparison.is_none()
    }

    /// Whether the newest stability test was passed, on whatever driver.
    pub fn stability_passed(&self) -> bool {
        self.stability.as_ref().is_some_and(|result| result.outcome == TestOutcome::Passed)
    }
}

/// A test under way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestRun {
    /// Its number, which the client that runs it names.
    pub id: u64,
    /// The GPU it runs on.
    pub gpu: GpuId,
    /// Which test.
    pub kind: TestKind,
    /// The id of the profile under test; `None` for values applied by hand
    /// and for the GPU's own settings.
    pub profile: Option<String>,
    /// The values under test; `None` for the GPU's own settings.
    pub values: Option<TuningValues>,
    /// When it began, in seconds since the Unix epoch.
    pub started_at_unix_s: u64,
    /// How long it is to run, in seconds.
    pub seconds: u32,
    /// How long it has run.
    pub lasted_s: u32,
    /// How long it still takes, in seconds; with `at_most`, at most.
    #[serde(default)]
    pub left_s: u32,
    /// Whether it may end sooner than `left_s` says: during the warm-up of a
    /// comparison, which is over when the GPU's speed holds still, and in a
    /// stability test that has had its [`STABILITY_SECONDS`] and goes on
    /// until the heat has settled.
    #[serde(default)]
    pub at_most: bool,
    /// What the load does now, in its own word; `None` before its first
    /// report.
    pub phase: Option<String>,
    /// How many answers were checked so far, all of them right.
    pub checks: u64,
    /// Whether it has been told to stop.
    pub stopping: bool,
    /// A comparison: the piece under way, counted from 1; left out during
    /// its warm-up and for any other test. There are as many as
    /// [`COMPARISON_ORDER`] has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub piece: Option<u32>,
}

/// A result on one GPU, of either the GPU's own settings or of values of this
/// app's, whichever way they were applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredTest {
    /// The GPU.
    pub gpu: GpuId,
    /// The id of the profile that was under test, when it was one.
    pub profile: Option<String>,
    /// The values that were under test; `None` for the GPU's own settings.
    pub values: Option<TuningValues>,
    /// What the test came to.
    pub result: TestResult,
}

/// A test under way, and the newest results of each GPU.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestState {
    /// The test under way; at most one on the machine.
    pub run: Option<TestRun>,
    /// Of each GPU the newest of its own settings and the newest of values of
    /// this app's that passed or failed, and after either one that was not
    /// finished since. A test the user stopped is not among them.
    pub results: Vec<StoredTest>,
}

/// A length of time in words: `45 s`, `3 min 12 s`, `10 min`.
pub fn lasted_words(seconds: u32) -> String {
    match (seconds / 60, seconds % 60) {
        (0, s) => format!("{s} s"),
        (min, 0) => format!("{min} min"),
        (min, s) => format!("{min} min {s} s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(outcome: TestOutcome) -> TestResult {
        TestResult {
            kind: TestKind::Stability,
            outcome,
            detail: "every answer was right".into(),
            at_unix_s: 1,
            driver_version: Some("621.47".into()),
            vbios_version: Some("95.03.40.00.12".into()),
            load_version: "0.1.0".into(),
            figures: TestFigures::default(),
            comparison: None,
        }
    }

    /// Pieces whose full load runs at these speeds.
    fn measured(full: [u64; 8]) -> Measured {
        let piece = |(side, full)| PieceSpeeds { side, full, narrow: 500, memory: 900 };
        let pieces = COMPARISON_ORDER.into_iter().zip(full).map(piece).collect();
        Measured { warm_up_ms: 60_000, settled: true, pieces }
    }

    #[test]
    fn a_difference_is_clear_only_when_the_two_sides_lie_apart() {
        // own, tune, tune, own, tune, own, own, tune
        let [full, narrow, memory] =
            measured([1000, 1020, 1021, 1001, 1019, 999, 1000, 1020]).differences().unwrap();
        assert_eq!(full, Difference { hundredths: 200, clear: true });
        assert_eq!((narrow, narrow), (memory, Difference { hundredths: 0, clear: false }));
        let [slower, ..] =
            measured([1000, 980, 981, 1001, 979, 999, 1000, 980]).differences().unwrap();
        assert_eq!(slower, Difference { hundredths: -200, clear: true });
        let words = |hundredths, clear| Difference { hundredths, clear }.in_words();
        assert_eq!(words(127, true).as_deref(), Some("1.3 % faster"));
        assert_eq!(words(-1204, true).as_deref(), Some("12.0 % slower"));
        assert_eq!((words(127, false), words(4, true)), (None, None));
        // One piece among the others' and it is not.
        let [overlaps, ..] =
            measured([1000, 1020, 1000, 1001, 1019, 999, 1000, 1020]).differences().unwrap();
        assert!(!overlaps.clear && overlaps.hundredths > 0);
    }

    #[test]
    fn pieces_that_are_not_the_comparisons_give_no_difference() {
        let whole = measured([1000; 8]);
        let mut short = whole.clone();
        short.pieces.pop();
        assert_eq!(short.differences(), None);
        let mut turned = whole.clone();
        turned.pieces.swap(0, 1);
        assert_eq!(turned.differences(), None);
        let mut idle = whole;
        idle.pieces[3].memory = 0;
        assert_eq!(idle.differences(), None);
        assert_eq!(Difference::of(&[], &[1]), None);
    }

    #[test]
    fn a_pass_counts_only_on_the_driver_and_firmware_it_was_made_on() {
        let passed = result(TestOutcome::Passed);
        let (driver, vbios) = (Some("621.47"), Some("95.03.40.00.12"));
        assert!(passed.counts_on(driver, vbios));
        assert!(!passed.counts_on(Some("625.10"), vbios));
        assert!(!passed.counts_on(driver, Some("95.03.40.00.13")));
        assert!(!passed.counts_on(None, vbios) && !passed.counts_on(driver, None));
        let unknown = TestResult { driver_version: None, ..passed };
        assert!(!unknown.counts_on(None, vbios) && !unknown.counts_on(driver, vbios));
        for outcome in [TestOutcome::Failed, TestOutcome::NotFinished] {
            assert!(!result(outcome).counts_on(driver, vbios));
        }
    }

    #[test]
    fn a_profile_without_results_says_nothing_of_them_on_the_wire() {
        let none = ProfileTests::default();
        assert!(none.is_empty() && !none.stability_passed());
        assert_eq!(serde_json::to_string(&none).unwrap(), "{}");
        let some = ProfileTests { stability: Some(result(TestOutcome::Passed)), comparison: None };
        assert!(!some.is_empty() && some.stability_passed());
        let back: ProfileTests =
            serde_json::from_str(&serde_json::to_string(&some).unwrap()).unwrap();
        assert_eq!(back, some);
    }

    #[test]
    fn a_raised_limit_is_reached_within_a_tenth() {
        let of = |limit, drawn| {
            TestEnding { raised_power_limit_mw: limit, full_power_mw: drawn, ..Default::default() }
                .reached_the_raised_limit()
        };
        assert_eq!(of(Some(225_000), Some(202_500)), Some(true));
        assert_eq!(of(Some(225_000), Some(202_499)), Some(false));
        assert_eq!((of(None, Some(150_000)), of(Some(225_000), None)), (None, None));
    }

    #[test]
    fn a_length_of_time_reads_as_people_say_it() {
        assert_eq!(lasted_words(0), "0 s");
        assert_eq!(lasted_words(59), "59 s");
        assert_eq!(lasted_words(60), "1 min");
        assert_eq!(lasted_words(192), "3 min 12 s");
        assert_eq!(lasted_words(STABILITY_SECONDS), "10 min");
    }
}
