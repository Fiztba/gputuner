//! The comparison of a tune with the GPU's own settings through the engine,
//! on fake controls that live in memory: what is in force for each piece,
//! what clients see meanwhile, and what becomes of the tune however it ends.
//! No load runs and no hardware is touched.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use gt_core::validation::{
    Difference, LoadEnd, Measured, PieceSpeeds, Side, TestKind, TestOutcome, TestResult,
    COMPARISON_ORDER, COMPARISON_SECONDS, PIECE_SECONDS,
};
use gt_core::{
    ControlId, GpuError, IncidentKind, LimiterReason, LimiterReasons, Profile, ProfileDraft, ProfileState, TelemetrySample,
    TuningState, TuningStatus, TuningValues, VfShapeSetting,
};

use super::tests::{gpu, temp_dir, test_trust};
use super::tests_fans::{curve as fan_curve, fans, MANUAL};
use super::tests_startup::{MONDAY, TUESDAY};
use super::tests_target::{laptop as raised_laptop, power_limit};
use super::tests_tuning::{id, start_in};
use super::*;
use crate::baseline_store::BaselineStore;
use crate::testing::FakeWrite::{Policy, Target};
use crate::testing::{Fake, FakeControls, FakeCurve, FakeFans};
use crate::tuning::store::{load_journal, JournalEntry, Phase};
use crate::validation::{LoadNext, LoadSaid, Moment, TestError};
use crate::ApplyLevel;

/// A run of the service over one GPU with every kind of control a tune can
/// name.
struct Rig {
    dir: PathBuf,
    controls: FakeControls,
    curve: FakeCurve,
    fans: FakeFans,
    engine: Engine,
    seconds: Arc<AtomicU64>,
    /// Whether the temperature limits the GPU.
    hot: Cell<bool>,
}

fn engine_over(dir: &Path, controls: &FakeControls, curve: &FakeCurve, fans: &FakeFans, session: u64) -> Engine {
    let fake = Fake {
        name: "fake",
        controls: Some(controls.clone()),
        curve: Some(curve.clone()),
        fans: Some(fans.clone()),
        ..Fake::default()
    };
    let store = BaselineStore::Dir { dir: dir.to_path_buf(), trust: test_trust() };
    let mut engine = start_in(vec![gpu("g0", fake)], store);
    engine.set_boot_session_source(Arc::new(move || Some(session)));
    engine
}

/// 45 MHz more at every point, a lower power limit and a fan curve.
fn tune() -> TuningValues {
    let shape = VfShapeSetting { offset_khz: 45_000, limit_uv: None };
    TuningValues { vf_curve: Some(shape.into()), power_limit_mw: Some(150_000), ..fans(fan_curve()) }
}

/// What the pieces ran at when the tune is 2 % faster at full load.
fn measured() -> Measured {
    let piece = |side| PieceSpeeds { side, full: if side == Side::Tune { 1_020 } else { 1_000 }, narrow: 50, memory: 90 };
    Measured { warm_up_ms: 60_000, settled: true, pieces: COMPARISON_ORDER.map(piece).to_vec() }
}

fn said(end: LoadEnd) -> LoadSaid {
    LoadSaid { end, detail: None, every_kind_checked: true, checks: 4_000, measured: Some(measured()), memory_bytes_per_s: None }
}

impl Rig {
    fn new(name: &str) -> Self {
        let dir = temp_dir(name);
        let (controls, curve) = (FakeControls::laptop_with_mem_clock(), FakeCurve::laptop());
        let fans = FakeFans::new(2);
        let engine = engine_over(&dir, &controls, &curve, &fans, MONDAY);
        let rig = Self { dir, controls, curve, fans, engine, seconds: Arc::default(), hot: Cell::new(false) };
        rig.wind();
        rig
    }

    fn wind(&self) {
        let seconds = Arc::clone(&self.seconds);
        self.engine.use_test_clock(Arc::new(move || Moment {
            awake_ms: seconds.load(Ordering::SeqCst) * 1000,
            slept_ms: 0,
        }));
    }

    /// The service is started again, as after a crash of it or, with another
    /// `session`, of the machine, which leaves the driver's own settings.
    fn restarted(self, session: u64) -> (Self, Vec<String>) {
        let Self { dir, controls, curve, fans, engine, seconds, hot } = self;
        drop(engine);
        if session != MONDAY {
            curve.reset();
            controls.power_limit().set_current(175_000);
        }
        let engine = engine_over(&dir, &controls, &curve, &fans, session);
        let rig = Self { dir, controls, curve, fans, engine, seconds, hot };
        rig.wind();
        let mut lines = rig.engine.recover_tuning_at_start();
        lines.extend(rig.engine.test_at_start());
        (rig, lines)
    }

    /// The profile "Fast" with the values of [`tune`], applied and on trial.
    fn applied(&self) -> Profile {
        let draft = ProfileDraft {
            id: None,
            name: "Fast".to_owned(),
            gpu: Some(id()),
            values: tune(),
            automatic: gt_core::Automatic::NONE,
        };
        let profile = self.engine.put_profile(&draft).unwrap();
        self.engine.apply_profile(&id(), &profile.id, ApplyLevel::Tune).unwrap();
        self.profile()
    }

    fn profile(&self) -> Profile {
        self.engine.profiles().pop().expect("it is stored")
    }

    fn state(&self) -> TuningState {
        self.engine.tuning_state(&id())
    }

    fn on_disk(&self) -> Option<JournalEntry> {
        load_journal(&self.dir, &test_trust()).unwrap().entry(&id()).cloned()
    }

    fn begin(&self) -> u64 {
        self.engine.start_test(&id(), TestKind::Comparison, "0.1.0").unwrap().id
    }

    /// `seconds` of the load in `phase`, with the GPU at `power_mw`.
    fn go_on(&self, test: u64, seconds: u64, phase: &str, power_mw: u32) {
        for _ in 0..seconds {
            self.seconds.fetch_add(1, Ordering::SeqCst);
            assert_eq!(self.engine.report_test(test, phase, 1, None).unwrap(), LoadNext::GoOn);
            let limit = if self.hot.get() { LimiterReason::Thermal } else { LimiterReason::Power };
            let sample = TelemetrySample {
                limiter: Some(LimiterReasons::new([limit], 1)),
                gpu_util_percent: Some(100),
                power_mw: Some(power_mw),
                core_temp_mc: Some(80_000),
                ..TelemetrySample::empty(0)
            };
            self.engine.test_sample(&SampleEvent::Gpu { gpu: id(), sample });
            assert_eq!(self.engine.test_tick(), Vec::<String>::new());
            // What the watch finds gone is in the one or in the other.
            assert_eq!(self.engine.check_applied_logged(), (Vec::new(), Vec::new()));
        }
    }

    /// The offset of the curve's points and the power limit, as the hardware
    /// holds them.
    fn holds(&self) -> (i32, Option<i64>) {
        let offsets = self.curve.offsets();
        let middle = offsets.points()[60].offset_khz;
        (middle, self.controls.power_limit().current())
    }

    /// Whether the fans are still run by the tune.
    fn fans_are_ours(&self) -> bool {
        self.fans.now().iter().all(|(mode, _)| *mode == MANUAL)
    }

    /// A comparison up to and into piece `piece`.
    fn up_to(&self, piece: u32) -> u64 {
        let test = self.begin();
        self.go_on(test, 60, "warm-up", 150_000);
        for (number, side) in (1..=piece).zip(COMPARISON_ORDER) {
            assert_eq!(self.engine.switch_test(test, number, side).unwrap().0, false);
            self.go_on(test, 8, "full", if side == Side::Own { 160_000 } else { 145_000 });
            if number < piece {
                self.go_on(test, 10, "memory", 100_000);
            }
        }
        test
    }

    fn end(&self, test: u64, end: LoadEnd) -> TestResult {
        self.engine.end_test(test, said(end)).unwrap().0
    }

    fn finish(self) {
        drop(self.engine);
        std::fs::remove_dir_all(&self.dir).unwrap();
    }
}

const TUNED: (i32, Option<i64>) = (45_000, Some(150_000));
const OWN: (i32, Option<i64>) = (0, Some(175_000));

#[test]
fn each_piece_has_its_settings_in_force_and_clients_see_the_tune_as_applied_throughout() {
    let rig = Rig::new("compare-whole");
    rig.applied();
    let before = rig.state();
    assert_eq!((rig.holds(), before.status), (TUNED, TuningStatus::Applied));
    let test = rig.begin();
    rig.go_on(test, 60, "warm-up", 150_000);
    let run = rig.engine.test_state().run.unwrap();
    assert_eq!((rig.holds(), run.piece, run.left_s), (TUNED, None, COMPARISON_SECONDS - 60));
    for (number, side) in (1..).zip(COMPARISON_ORDER) {
        let (stop, change) = rig.engine.switch_test(test, number, side).unwrap();
        assert_eq!((stop, change.lines.len()), (false, 0));
        let phase = if side == Side::Own { Phase::Pending } else { Phase::Applied };
        assert_eq!((rig.holds(), rig.on_disk().unwrap().phase), (if side == Side::Own { OWN } else { TUNED }, phase));
        assert!(rig.fans_are_ours(), "the fans stay as they are");
        // Nobody took it away: the state, its age and the trial are as before.
        assert_eq!(rig.state(), before);
        assert_eq!(rig.profile().state, ProfileState::OnTrial);
        let left = (9 - number) * PIECE_SECONDS;
        assert_eq!(rig.engine.test_state().run.unwrap().left_s, left);
        rig.go_on(test, 8, "full", if side == Side::Own { 160_000 } else { 145_000 });
        assert_eq!(rig.engine.test_state().run.unwrap().left_s, left - 8);
        rig.go_on(test, 10, "memory", 100_000);
        let run = rig.engine.test_state().run.unwrap();
        assert_eq!((run.piece, run.left_s), (Some(number), left - 18));
    }
    // Asked for once more, nothing is written.
    let writes = rig.controls.writes().len();
    rig.engine.switch_test(test, 8, Side::Tune).unwrap();
    assert_eq!(rig.controls.writes().len(), writes);

    let result = rig.end(test, LoadEnd::Clean);
    assert_eq!(result.outcome, TestOutcome::Measured, "{}", result.detail);
    assert_eq!(result.detail, "at full load it is 2.0 % faster than the GPU's own settings");
    let found = result.comparison.clone().unwrap();
    assert_eq!(found.full, Difference { hundredths: 200, clear: true });
    assert_eq!(found.narrow, Difference { hundredths: 0, clear: false });
    // Only the full load counts, and not its first two seconds.
    assert_eq!((found.power_own_mw, found.power_tune_mw), (Some(160_000), Some(145_000)));
    assert_eq!((found.core_temp_own_mc, found.settled, found.warm_up_s), (Some(80_000), true, 60));
    assert!(!found.heat_limited);
    // The tune is as it was, and the profile holds the result, which is no pass.
    assert_eq!((rig.holds(), rig.state()), (TUNED, before));
    let profile = rig.profile();
    assert_eq!((profile.state, profile.can_apply_automatically), (ProfileState::OnTrial, false));
    assert_eq!((profile.tests.comparison.as_ref(), profile.tests.stability), (Some(&result), None));
    rig.finish();
}

#[test]
fn that_the_heat_held_back_is_said_only_when_it_held_both() {
    for (own, tune) in [(true, true), (true, false), (false, true)] {
        let rig = Rig::new("compare-heat");
        rig.applied();
        let test = rig.begin();
        rig.go_on(test, 60, "warm-up", 150_000);
        for (number, side) in (1..).zip(COMPARISON_ORDER) {
            rig.engine.switch_test(test, number, side).unwrap();
            rig.hot.set(if side == Side::Own { own } else { tune });
            rig.go_on(test, 8, "full", 150_000);
            // The narrow work and the memory say nothing of it.
            rig.hot.set(!rig.hot.get());
            rig.go_on(test, 10, "memory", 100_000);
        }
        let found = rig.end(test, LoadEnd::Clean).comparison.unwrap();
        assert_eq!(found.heat_limited, own && tune, "{own} {tune}");
        rig.finish();
    }
}

#[test]
fn a_comparison_needs_something_that_makes_a_difference() {
    let rig = Rig::new("compare-nothing");
    let refused = |rig: &Rig| match rig.engine.start_test(&id(), TestKind::Comparison, "0.1.0") {
        Err(TestError::NotAvailable(why)) => why,
        other => panic!("{other:?}"),
    };
    assert!(refused(&rig).contains("nothing is applied"));
    rig.engine.apply(&id(), &fans(fan_curve()), ApplyLevel::Tune).unwrap();
    assert!(refused(&rig).contains("only the fans are set"));
    // A stability test changes nothing on the way.
    let test = rig.engine.start_test(&id(), TestKind::Stability, "0.1.0").unwrap().id;
    let error = rig.engine.switch_test(test, 1, Side::Own).unwrap_err();
    assert!(error.to_string().contains("does not change what is applied"), "{error}");
    assert!(matches!(rig.engine.switch_test(test + 9, 1, Side::Own), Err(TestError::NoSuchTest(_))));
    rig.finish();
}

#[test]
fn whatever_ends_it_in_between_the_tune_is_in_force_again() {
    let ends: [(&str, fn(&Rig, u64) -> String); 4] = [
        ("stopped", |rig, test| rig.end(test, LoadEnd::Stopped).detail),
        ("unusable", |rig, test| rig.end(test, LoadEnd::Unusable).detail),
        ("silent", |rig, _| {
            let second = |_| {
                rig.seconds.fetch_add(1, Ordering::SeqCst);
                rig.engine.test_tick().join(" ")
            };
            (0..10).map(second).last().unwrap()
        }),
        ("cancelled", |rig, test| {
            rig.engine.cancel_test("me").unwrap();
            // The next piece is not begun any more.
            assert!(rig.engine.switch_test(test, 2, Side::Tune).unwrap().0);
            assert_eq!(rig.holds(), OWN);
            rig.end(test, LoadEnd::Stopped).detail
        }),
    ];
    for (name, end) in ends {
        let rig = Rig::new(&format!("compare-{name}"));
        rig.applied();
        let before = rig.state();
        let test = rig.up_to(1);
        assert_eq!(rig.holds(), OWN, "{name}");
        let words = end(&rig, test);
        assert!(!words.contains("What was applied"), "{name}: {words}");
        assert_eq!((rig.holds(), rig.state()), (TUNED, before), "{name}");
        assert_eq!(rig.on_disk().unwrap().phase, Phase::Applied, "{name}");
        assert_eq!(rig.profile().state, ProfileState::OnTrial, "{name}");
        // It is watched again.
        rig.curve.reset();
        rig.engine.check_applied();
        let state = rig.state();
        let incident = state.last_incident.map(|incident| incident.kind);
        assert_eq!((state.status, incident), (TuningStatus::None, Some(IncidentKind::Dropped)), "{name}");
        rig.finish();
    }
}

#[test]
fn a_gpu_that_goes_wrong_with_its_own_settings_says_nothing_against_the_tune() {
    for end in [LoadEnd::Wrong, LoadEnd::Lost, LoadEnd::Crashed] {
        let rig = Rig::new("compare-own-wrong");
        rig.applied();
        let test = rig.up_to(1);
        let result = rig.end(test, end);
        assert_eq!(result.outcome, TestOutcome::NotFinished);
        assert!(result.detail.contains("with its own settings"), "{}", result.detail);
        assert!(result.detail.ends_with("What was applied stays off"), "{}", result.detail);
        // A tune is not written to a GPU that has just gone wrong, and the
        // fans are the driver's again.
        assert_eq!((rig.holds(), rig.state().status), (OWN, TuningStatus::None));
        assert!(rig.fans.now().iter().all(|(mode, _)| *mode != MANUAL));
        assert!(rig.on_disk().is_none());
        let profile = rig.profile();
        assert_eq!((profile.state, profile.tests.stability), (ProfileState::Untested, None));
        rig.finish();
    }
}

#[test]
fn a_wrong_answer_of_the_tune_is_a_failure_as_in_the_stability_test() {
    let rig = Rig::new("compare-tune-wrong");
    rig.applied();
    let test = rig.up_to(2);
    let result = rig.end(test, LoadEnd::Wrong);
    assert_eq!((result.outcome, result.comparison.clone()), (TestOutcome::Failed, None));
    assert!(result.detail.ends_with("What was applied was put back"), "{}", result.detail);
    assert_eq!((rig.holds(), rig.state().status), (OWN, TuningStatus::None));
    assert_eq!(rig.state().last_incident.unwrap().kind, IncidentKind::TestFailed);
    let profile = rig.profile();
    assert_eq!(profile.state, ProfileState::Failed);
    assert_eq!((profile.tests.stability, profile.tests.comparison), (Some(result), None));
    rig.finish();
}

#[test]
fn a_change_that_fails_ends_it_and_leaves_nothing_half_applied() {
    let refused = || GpuError::other("the driver refused it");
    // Off: the power limit does not go back, and is tried once more by the
    // ordinary way back.
    let rig = Rig::new("compare-off-fails");
    rig.applied();
    let test = rig.begin();
    rig.go_on(test, 60, "warm-up", 150_000);
    rig.controls.power_limit().fail_next_writes(1, refused());
    let (stop, change) = rig.engine.switch_test(test, 1, Side::Own).unwrap();
    let line = change.lines.join(" ");
    assert!(stop && line.contains("could not be switched"), "{line}");
    assert!(line.contains("what was applied was put back"), "{line}");
    assert_eq!((rig.holds(), rig.state().status), (OWN, TuningStatus::None));
    assert!(rig.on_disk().is_none() && rig.engine.test_state().run.is_none());
    // Its own word about the end changes nothing any more.
    assert_eq!(rig.end(test, LoadEnd::Stopped).outcome, TestOutcome::NotFinished);
    assert_eq!(rig.profile().state, ProfileState::Untested, "nothing speaks against it");
    rig.finish();

    // On again: as an apply that failed, nothing stays applied.
    let rig = Rig::new("compare-on-fails");
    rig.applied();
    let test = rig.up_to(1);
    rig.controls.power_limit().fail_next_writes(1, refused());
    let (stop, change) = rig.engine.switch_test(test, 2, Side::Tune).unwrap();
    let line = change.lines.join(" ");
    assert!(stop && line.contains("the driver refused it"), "{line}");
    assert_eq!((rig.holds(), rig.state().status), (OWN, TuningStatus::None));
    assert!(rig.on_disk().is_none());
    assert_eq!(rig.state().last_incident.unwrap().kind, IncidentKind::ApplyFailed);
    rig.finish();
}

#[test]
fn nothing_is_applied_on_top_and_a_put_back_ends_it() {
    let rig = Rig::new("compare-meanwhile");
    rig.applied();
    let test = rig.up_to(1);
    let more = TuningValues { memory_clock_offset_khz: Some(100_000), ..TuningValues::default() };
    let error = rig.engine.apply(&id(), &more, ApplyLevel::Tune).unwrap_err().to_string();
    assert!(error.contains("a comparison is under way"), "{error}");
    // Keeping the profile is possible in between.
    assert_eq!(rig.engine.keep(&id()).unwrap().0.state, ProfileState::Kept);
    // The user puts it back while it is laid aside.
    rig.engine.revert(&id()).unwrap();
    assert_eq!((rig.holds(), rig.state().status), (OWN, TuningStatus::None));
    assert!(rig.engine.switch_test(test, 2, Side::Tune).unwrap().0, "nothing is switched on again");
    let lines = rig.engine.test_tick().join(" ");
    assert!(lines.contains("not finished") && lines.contains("was changed"), "{lines}");
    assert_eq!((rig.holds(), rig.on_disk()), (OWN, None));
    // And now something can be applied again.
    rig.engine.apply(&id(), &more, ApplyLevel::Tune).unwrap();
    rig.finish();
}

#[test]
fn a_service_that_died_in_between_leaves_the_gpu_with_its_own_settings() {
    let rig = Rig::new("compare-service-died");
    rig.applied();
    rig.up_to(1);
    let (rig, lines) = rig.restarted(MONDAY);
    assert!(lines.join(" ").contains("the service ended while the test ran"), "{lines:?}");
    assert_eq!((rig.holds(), rig.state().status), (OWN, TuningStatus::None));
    assert!(rig.on_disk().is_none());
    assert_eq!(rig.engine.test_state().results[0].result.outcome, TestOutcome::NotFinished);
    rig.finish();
}

#[test]
fn a_machine_that_went_down_blames_the_tune_only_when_it_was_in_force() {
    for (piece, outcome, words) in [
        (1, TestOutcome::NotFinished, "says nothing against the tune"),
        (2, TestOutcome::Failed, "the machine went down while the test ran"),
        (4, TestOutcome::NotFinished, "says nothing against the tune"),
    ] {
        let rig = Rig::new("compare-went-down");
        rig.applied();
        rig.up_to(piece);
        let (rig, lines) = rig.restarted(TUESDAY);
        assert!(lines.join(" ").contains(words), "{piece}: {lines:?}");
        assert_eq!(rig.engine.test_state().results[0].result.outcome, outcome, "{piece}");
        assert_eq!((rig.holds(), rig.state().status), (OWN, TuningStatus::None), "{piece}");
        rig.finish();
    }
}

#[test]
fn a_stop_of_the_service_in_between_puts_everything_back() {
    let rig = Rig::new("compare-stop");
    rig.applied();
    rig.up_to(1);
    let lines = rig.engine.end_test_for_stop("for a stop of the service").join(" ");
    assert!(lines.contains("not finished"), "{lines}");
    // The stop then puts back what is applied, as ever: it still counts as that.
    assert_eq!(rig.state().status, TuningStatus::Applied);
    rig.engine.revert(&id()).unwrap();
    assert_eq!((rig.holds(), rig.state().status), (OWN, TuningStatus::None));
    assert!(rig.fans.now().iter().all(|(mode, _)| *mode != MANUAL), "the fans are the driver's");
    assert!(rig.on_disk().is_none());
    rig.finish();
}

#[test]
fn a_comparison_that_was_cut_short_measures_nothing() {
    let rig = Rig::new("compare-short");
    rig.applied();
    // Fewer pieces than there are.
    let test = rig.up_to(8);
    rig.go_on(test, 10, "memory", 100_000);
    let mut few = said(LoadEnd::Clean);
    few.measured.as_mut().unwrap().pieces.pop();
    let (result, _) = rig.engine.end_test(test, few).unwrap();
    assert_eq!(result.outcome, TestOutcome::NotFinished);
    assert!(result.detail.contains("did not measure every piece"), "{}", result.detail);
    // Sooner than it can be done.
    let test = rig.up_to(2);
    let result = rig.end(test, LoadEnd::Clean);
    assert_eq!(result.outcome, TestOutcome::NotFinished);
    assert!(result.detail.contains("before its 3 min 24 s were up"), "{}", result.detail);
    assert_eq!(rig.holds(), TUNED);
    rig.finish();
}

#[test]
fn a_raised_limit_goes_through_the_platform_controller_both_ways() {
    let (machine, platform) = raised_laptop("compare-raised");
    let engine = machine.engine();
    engine.apply(&id(), &power_limit(190_000), ApplyLevel::Override).unwrap();
    let test = engine.start_test(&id(), TestKind::Comparison, "0.1.0").unwrap().id;
    platform.forget_writes();
    assert!(!engine.switch_test(test, 1, Side::Own).unwrap().0);
    assert_eq!(platform.order(), [Target(175_000), Policy(175_000)]);
    assert_eq!(engine.check_applied(), []);
    platform.forget_writes();
    assert!(!engine.switch_test(test, 2, Side::Tune).unwrap().0);
    assert_eq!(platform.order(), [Target(190_000), Policy(190_000)]);
    assert_eq!((platform.target(), machine.limit.current()), (Some(190_000), Some(190_000)));
    // It is still known as raised, so a stop puts it back as one.
    assert_eq!(engine.platform_target_before(&id()), Some(175_000));
    let state = engine.tuning_state(&id());
    assert_eq!(state.applied.unwrap().value(ControlId::PowerLimit), Some(190_000));
}
