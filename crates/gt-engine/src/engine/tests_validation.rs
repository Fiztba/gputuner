//! Tests of a tune through the engine, on fake controls that live in
//! memory: what a pass allows, what a failure takes away, and what a start
//! of the service finds. No load runs and no hardware is touched.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gt_core::validation::{LoadEnd, TestKind, TestOutcome, TestResult};
use gt_core::{
    IncidentKind, Profile, ProfileDraft, ProfileState, TelemetrySample, TuningStatus, TuningValues,
};

use super::tests::{gpu, temp_dir, test_trust};
use super::tests_startup::{MONDAY, TUESDAY};
use super::tests_tuning::{id, start_in};
use super::*;
use crate::baseline_store::BaselineStore;
use crate::testing::{Fake, FakeControls};
use crate::validation::{file, LoadNext, LoadSaid, Moment, TestError};
use crate::{ApplyLevel, Settle};

/// The clocks of a test, moved by the test: seconds awake.
#[derive(Clone, Default)]
struct Seconds(Arc<AtomicU64>);

/// A run of the service over one GPU whose memory clock can be changed.
struct TestRig {
    dir: PathBuf,
    controls: FakeControls,
    driver: Arc<Mutex<String>>,
    engine: Engine,
    seconds: Seconds,
}

fn engine_over(dir: &Path, controls: &FakeControls, driver: &Arc<Mutex<String>>, session: u64) -> Engine {
    let fake = Fake {
        name: "fake",
        controls: Some(controls.clone()),
        driver_now: Some(Arc::clone(driver)),
        ..Fake::default()
    };
    let store = BaselineStore::Dir { dir: dir.to_path_buf(), trust: test_trust() };
    let mut engine = start_in(vec![gpu("g0", fake)], store);
    engine.set_boot_session_source(Arc::new(move || Some(session)));
    engine
}

fn mem(khz: i32) -> TuningValues {
    TuningValues { memory_clock_offset_khz: Some(khz), ..TuningValues::default() }
}

fn said(end: LoadEnd) -> LoadSaid {
    LoadSaid { end, detail: None, every_kind_checked: true, checks: 4_000, measured: None, memory_bytes_per_s: None }
}

/// The profile `profile` with the mark "apply at start" or without it.
fn marked(profile: &Profile, apply_at_start: bool) -> ProfileDraft {
    ProfileDraft {
        id: Some(profile.id.clone()),
        name: profile.name.clone(),
        gpu: None,
        values: profile.values,
        automatic: apply_at_start.into(),
    }
}

impl TestRig {
    fn new(name: &str) -> Self {
        let dir = temp_dir(name);
        let controls = FakeControls::laptop_with_mem_clock();
        let driver = Arc::new(Mutex::new("621.47".to_owned()));
        let engine = engine_over(&dir, &controls, &driver, MONDAY);
        let rig = Self { dir, controls, driver, engine, seconds: Seconds::default() };
        rig.wind();
        rig
    }

    fn wind(&self) {
        let seconds = self.seconds.clone();
        self.engine.use_test_clock(Arc::new(move || Moment {
            awake_ms: seconds.0.load(Ordering::SeqCst) * 1000,
            slept_ms: 0,
        }));
    }

    /// The service is started again, in the run of Windows `session`; the
    /// tune is still with the driver when `held`. Everything the service
    /// does before it applies a profile at start is done.
    fn restarted(self, session: u64, held: bool) -> (Self, Vec<String>) {
        let Self { dir, controls, driver, engine, seconds } = self;
        drop(engine);
        if !held {
            controls.mem_clock().set_current(0);
        }
        let engine = engine_over(&dir, &controls, &driver, session);
        let rig = Self { dir, controls, driver, engine, seconds };
        rig.wind();
        rig.engine.recover_tuning_at_start();
        let lines = rig.engine.test_at_start();
        (rig, lines)
    }

    /// A profile that raises the memory clock, applied, and kept when
    /// `kept`.
    fn applied(&self, name: &str, khz: i32, kept: bool) -> Profile {
        let draft = ProfileDraft {
            id: None,
            name: name.to_owned(),
            gpu: Some(id()),
            values: mem(khz),
            automatic: gt_core::Automatic::NONE,
        };
        let profile = self.engine.put_profile(&draft).unwrap();
        self.engine.apply_profile(&id(), &profile.id, ApplyLevel::Tune).unwrap();
        if kept {
            self.engine.keep(&id()).unwrap();
        }
        self.profile(&profile.id)
    }

    fn profile(&self, id: &str) -> Profile {
        self.engine.profiles().into_iter().find(|profile| profile.id == id).expect("it is stored")
    }

    fn begin(&self) -> u64 {
        self.engine.start_test(&id(), TestKind::Stability, "0.1.0").unwrap().id
    }

    /// `seconds` of a test under way: a busy GPU and a report a second.
    fn go_on(&self, test: u64, seconds: u64) {
        for _ in 0..seconds {
            self.seconds.0.fetch_add(1, Ordering::SeqCst);
            let sample = TelemetrySample {
                gpu_util_percent: Some(100),
                core_voltage_uv: Some(900_000),
                ..TelemetrySample::empty(0)
            };
            self.engine.test_sample(&SampleEvent::Gpu { gpu: id(), sample });
            assert_ne!(self.engine.report_test(test, "heavy", 1, None).unwrap(), LoadNext::Stop);
            assert_eq!(self.engine.test_tick(), Vec::<String>::new());
        }
    }

    /// A whole test that ends as `end`.
    fn tested(&self, end: LoadEnd) -> TestResult {
        let test = self.begin();
        self.go_on(test, 600);
        self.engine.end_test(test, said(end)).unwrap().0
    }

    fn file(&self) -> file::ValidationFile {
        file::load(&self.dir, &test_trust()).unwrap()
    }

    fn offset(&self) -> Option<i64> {
        self.controls.mem_clock().current()
    }

    fn finish(self) {
        drop(self.engine);
        std::fs::remove_dir_all(&self.dir).unwrap();
    }
}

#[test]
fn a_kept_profile_that_passed_may_be_applied_at_start_and_is() {
    let rig = TestRig::new("test-passed");
    let profile = rig.applied("Fast", 150_000, true);
    assert!(!profile.can_apply_automatically);
    let refused = rig.engine.put_profile(&marked(&profile, true)).unwrap_err().to_string();
    assert!(refused.contains("have it pass the stability test"), "{refused}");

    let result = rig.tested(LoadEnd::Clean);
    assert_eq!((result.outcome, result.figures.checks), (TestOutcome::Passed, 4_000));
    assert_eq!(rig.offset(), Some(150_000), "a pass changes nothing on the GPU");
    let profile = rig.profile(&profile.id);
    assert_eq!((profile.state, profile.can_apply_automatically), (ProfileState::Kept, true));
    assert_eq!(profile.tests.stability.as_ref(), Some(&result));
    let profile = rig.engine.put_profile(&marked(&profile, true)).unwrap();
    assert!(profile.automatic.any());

    // The service stops, and Windows starts anew.
    rig.engine.revert(&id()).unwrap();
    let (rig, lines) = rig.restarted(TUESDAY, false);
    assert!(lines.is_empty(), "{lines:?}");
    let lines = rig.engine.start_up_apply();
    assert_eq!(rig.offset(), Some(150_000), "{lines:?}");
    rig.engine.settle_start_up_apply(Settle::Stopped);
    rig.finish();
}

#[test]
fn a_result_is_of_the_values_whatever_profile_holds_them_and_however_they_were_applied() {
    let rig = TestRig::new("test-same-values");
    let fast = rig.applied("Fast", 150_000, true);
    rig.engine.revert(&id()).unwrap();
    let twin = rig.engine.put_profile(&ProfileDraft { id: None, name: "Twin".into(), gpu: Some(id()), ..marked(&fast, false) });
    let twin = twin.unwrap();
    let other = rig.applied("Other", 120_000, false);
    rig.engine.revert(&id()).unwrap();
    // By hand, with the values of two of them.
    rig.engine.apply(&id(), &mem(150_000), ApplyLevel::Tune).unwrap();
    rig.tested(LoadEnd::Clean);
    let passed = |id: &str| rig.profile(id).tests.stability_passed();
    assert_eq!((passed(&fast.id), passed(&twin.id), passed(&other.id)), (true, true, false));
    rig.engine.put_profile(&marked(&fast, true)).unwrap();

    // It fails the next time: nothing that holds these values is started with Windows any more.
    let test = rig.begin();
    rig.go_on(test, 30);
    rig.engine.end_test(test, said(LoadEnd::Wrong)).unwrap();
    for profile in [rig.profile(&fast.id), rig.profile(&twin.id)] {
        assert_eq!((profile.state, profile.automatic.any()), (ProfileState::Failed, false), "{}", profile.name);
    }
    assert_eq!(rig.profile(&other.id).state, ProfileState::Untested);
    rig.finish();
}

#[test]
fn a_profile_that_passed_and_is_not_kept_cannot_be_marked() {
    let rig = TestRig::new("test-not-kept");
    let profile = rig.applied("Fast", 150_000, false);
    rig.tested(LoadEnd::Clean);
    let refused = rig.engine.put_profile(&marked(&profile, true)).unwrap_err().to_string();
    assert!(refused.contains("it has to be kept as well"), "{refused}");
    assert_eq!(rig.profile(&profile.id).state, ProfileState::OnTrial, "a pass keeps nothing");
    rig.finish();
}

#[test]
fn a_pass_of_another_driver_or_firmware_still_starts_with_windows_and_is_said() {
    let rig = TestRig::new("test-driver");
    let profile = rig.applied("Fast", 150_000, true);
    rig.tested(LoadEnd::Clean);
    rig.engine.put_profile(&marked(&profile, true)).unwrap();
    rig.engine.revert(&id()).unwrap();
    *rig.driver.lock().unwrap() = "625.10".to_owned();
    let (rig, _) = rig.restarted(TUESDAY, false);
    let line = rig.engine.start_up_apply().join(" ");
    // The owner, 2026-12-21: testing again after a driver update is optional.
    assert!(line.contains("was applied"), "{line}");
    assert!(line.contains("passed on another graphics driver (621.47; now 625.10)"), "{line}");
    assert_eq!(rig.offset(), Some(150_000));
    assert_eq!(rig.engine.tuning_state(&id()).last_incident, None);
    assert!(rig.profile(&profile.id).automatic.any());
    // After a new pass there is nothing to say any more.
    rig.engine.settle_start_up_apply(Settle::Stopped);
    rig.tested(LoadEnd::Clean);
    rig.engine.revert(&id()).unwrap();
    let (rig, _) = rig.restarted(TUESDAY + 1, false);
    let line = rig.engine.start_up_apply().join(" ");
    assert!(line.contains("was applied") && !line.contains("another graphics driver"), "{line}");
    rig.engine.settle_start_up_apply(Settle::Stopped);
    rig.finish();
}

#[test]
fn a_failure_puts_the_tune_back_and_takes_the_mark_away() {
    let rig = TestRig::new("test-failed");
    let profile = rig.applied("Fast", 150_000, true);
    rig.tested(LoadEnd::Clean);
    rig.engine.put_profile(&marked(&profile, true)).unwrap();

    let test = rig.begin();
    rig.go_on(test, 30);
    let wrong = LoadSaid { detail: Some("a float answer".into()), ..said(LoadEnd::Wrong) };
    let (result, change) = rig.engine.end_test(test, wrong).unwrap();
    assert_eq!(result.outcome, TestOutcome::Failed);
    assert_eq!(
        result.detail,
        "the GPU gave a wrong answer after 30 s: a float answer. What was applied was put back"
    );
    assert_eq!(rig.offset(), Some(0));
    assert!(change.lines.iter().any(|line| line.contains("FAILED")), "{:?}", change.lines);
    let state = rig.engine.tuning_state(&id());
    assert_eq!(state.status, TuningStatus::None);
    let incident = state.last_incident.unwrap();
    assert_eq!((incident.kind, incident.detail.contains("a float answer")), (IncidentKind::TestFailed, true));
    // Kept until now, it is failed; and it stays so in the file.
    let check = |profile: Profile| {
        assert_eq!((profile.state, profile.automatic.any()), (ProfileState::Failed, false));
        assert!(!profile.can_apply_automatically);
        assert!(profile.state_detail.unwrap().contains("a test of it failed"));
        assert_eq!(profile.tests.stability.unwrap().outcome, TestOutcome::Failed);
    };
    check(rig.profile(&profile.id));
    let (rig, _) = rig.restarted(TUESDAY, false);
    check(rig.profile(&profile.id));
    assert_eq!(rig.engine.test_state().results.len(), 1);
    rig.finish();
}

#[test]
fn a_tune_lost_under_the_test_fails_whatever_the_load_says() {
    let rig = TestRig::new("test-lost");
    let profile = rig.applied("Fast", 150_000, true);
    let test = rig.begin();
    rig.go_on(test, 20);
    // The driver was reset, and the watch finds it.
    rig.controls.mem_clock().set_current(0);
    assert_eq!(rig.engine.check_applied().len(), 1);
    let lines = rig.engine.test_tick().join(" ");
    assert!(lines.contains("what was applied was lost after 20 s"), "{lines}");
    assert_eq!(rig.profile(&profile.id).state, ProfileState::Failed);
    // The client learns it with its next word, and its own end changes
    // nothing any more.
    assert_eq!(rig.engine.report_test(test, "heavy", 2, None).unwrap(), LoadNext::Stop);
    let (result, change) = rig.engine.end_test(test, said(LoadEnd::Clean)).unwrap();
    assert_eq!((result.outcome, change.lines.len()), (TestOutcome::Failed, 0));
    rig.finish();
}

#[test]
fn a_clean_end_of_a_tune_that_is_gone_is_no_pass() {
    // The load ends in the moment between the reset and the watch's look.
    let rig = TestRig::new("test-lost-late");
    let profile = rig.applied("Fast", 150_000, true);
    let test = rig.begin();
    rig.go_on(test, 600);
    rig.controls.mem_clock().set_current(0);
    rig.engine.check_applied();
    let (result, _) = rig.engine.end_test(test, said(LoadEnd::Clean)).unwrap();
    assert_eq!(result.outcome, TestOutcome::Failed);
    assert_eq!(rig.profile(&profile.id).state, ProfileState::Failed);
    rig.finish();
}

#[test]
fn a_tune_the_user_takes_away_ends_the_test_and_says_nothing_of_the_profile() {
    let rig = TestRig::new("test-changed");
    let profile = rig.applied("Fast", 150_000, true);
    let passed = rig.tested(LoadEnd::Clean);
    let test = rig.begin();
    rig.go_on(test, 20);
    rig.engine.revert(&id()).unwrap();
    let lines = rig.engine.test_tick().join(" ");
    assert!(lines.contains("not finished") && lines.contains("was changed after 20 s"), "{lines}");
    // The pass from before stands.
    let profile = rig.profile(&profile.id);
    assert_eq!((profile.state, profile.tests.stability), (ProfileState::Kept, Some(passed)));
    rig.finish();
}

#[test]
fn a_machine_that_went_down_under_a_test_fails_a_kept_profile_before_it_is_applied_at_start() {
    let rig = TestRig::new("test-went-down");
    let profile = rig.applied("Fast", 150_000, true);
    rig.tested(LoadEnd::Clean);
    rig.engine.put_profile(&marked(&profile, true)).unwrap();
    let test = rig.begin();
    rig.go_on(test, 20);
    assert!(rig.file().under_way.is_some(), "stamped");
    let (rig, lines) = rig.restarted(TUESDAY, false);
    let lines = lines.join(" ");
    assert!(lines.contains("the machine went down while the test ran"), "{lines}");
    let profile = rig.profile(&profile.id);
    assert_eq!((profile.state, profile.automatic.any()), (ProfileState::Failed, false));
    rig.engine.start_up_apply();
    assert_eq!(rig.offset(), Some(0));
    assert!(rig.file().under_way.is_none());
    // Said once.
    let (rig, lines) = rig.restarted(TUESDAY + 1, false);
    assert!(lines.is_empty(), "{lines:?}");
    rig.finish();
}

#[test]
fn a_service_that_ended_alone_under_a_test_says_nothing_of_the_tune() {
    let rig = TestRig::new("test-service-died");
    let profile = rig.applied("Fast", 150_000, true);
    let passed = rig.tested(LoadEnd::Clean);
    let test = rig.begin();
    rig.go_on(test, 20);
    let (rig, lines) = rig.restarted(MONDAY, true);
    assert!(lines.join(" ").contains("the service ended while the test ran"), "{lines:?}");
    // Put back by the recovery, which makes it suspect as ever.
    assert_eq!(rig.offset(), Some(0));
    let profile = rig.profile(&profile.id);
    assert_eq!((profile.state, profile.tests.stability), (ProfileState::Suspect, Some(passed)));
    rig.finish();
}

#[test]
fn an_orderly_stop_ends_the_test_and_leaves_no_stamp() {
    let rig = TestRig::new("test-stop");
    let profile = rig.applied("Fast", 150_000, true);
    let test = rig.begin();
    rig.go_on(test, 20);
    let lines = rig.engine.end_test_for_stop("for a stop of the service").join(" ");
    assert!(lines.contains("it ended after 20 s for a stop of the service"), "{lines}");
    assert_eq!(rig.offset(), Some(150_000), "the stop puts it back itself");
    assert!(rig.file().under_way.is_none());
    rig.engine.revert(&id()).unwrap();
    let (rig, lines) = rig.restarted(TUESDAY, false);
    assert!(lines.is_empty(), "{lines:?}");
    assert_eq!(rig.profile(&profile.id).state, ProfileState::Kept);
    rig.finish();
}

#[test]
fn changed_values_take_the_results_and_the_mark_with_them() {
    let rig = TestRig::new("test-values");
    let profile = rig.applied("Fast", 150_000, true);
    rig.tested(LoadEnd::Clean);
    let profile = rig.engine.put_profile(&marked(&profile, true)).unwrap();
    // A new name takes neither.
    let renamed = ProfileDraft { name: "Faster".into(), ..marked(&profile, true) };
    let profile = rig.engine.put_profile(&renamed).unwrap();
    assert!(profile.automatic.any() && profile.tests.stability_passed());
    // New values are stored, and take both.
    let changed = ProfileDraft { values: mem(200_000), ..marked(&profile, true) };
    let profile = rig.engine.put_profile(&changed).unwrap();
    assert_eq!((profile.state, profile.automatic.any()), (ProfileState::Untested, false));
    assert!(profile.tests.is_empty() && !profile.can_apply_automatically);
    assert!(profile.state_detail.unwrap().contains("has to pass the stability test"));
    rig.finish();
}

#[test]
fn a_test_of_other_values_beside_the_profile_is_not_the_profiles() {
    let rig = TestRig::new("test-beside");
    let limit = TuningValues { power_limit_mw: Some(120_000), ..TuningValues::default() };
    rig.engine.apply(&id(), &limit, ApplyLevel::Tune).unwrap();
    let profile = rig.applied("Fast", 150_000, false);
    let applied = rig.engine.tuning_state(&id()).applied.unwrap();
    assert_eq!(applied.controls().len(), 2, "{applied:?}");
    let result = rig.tested(LoadEnd::Clean);
    assert_eq!(result.outcome, TestOutcome::Passed);
    assert!(rig.profile(&profile.id).tests.is_empty());
    let kept = &rig.engine.test_state().results[0];
    assert_eq!((kept.profile.as_ref(), kept.values), (None, Some(applied)));
    rig.finish();
}

#[test]
fn the_gpus_own_settings_are_tested_too_and_a_failure_there_writes_nothing() {
    let rig = TestRig::new("test-own");
    let own = rig.tested(LoadEnd::Clean);
    assert_eq!(own.outcome, TestOutcome::Passed);
    let test = rig.begin();
    let (result, _) = rig.engine.end_test(test, said(LoadEnd::Lost)).unwrap();
    assert_eq!(result.outcome, TestOutcome::Failed);
    assert!(!result.detail.contains("put back"), "{}", result.detail);
    assert!(rig.controls.writes().is_empty());
    assert_eq!(rig.engine.tuning_state(&id()).last_incident, None);
    // One result of its own settings, and one of a tune beside it.
    rig.applied("Fast", 150_000, false);
    rig.tested(LoadEnd::Clean);
    let results = rig.engine.test_state().results;
    let of = |values: bool| results.iter().filter(|test| test.values.is_some() == values).count();
    assert_eq!((of(true), of(false)), (1, 1));
    rig.finish();
}

#[test]
fn a_test_begins_only_when_it_can_say_something() {
    let rig = TestRig::new("test-refused");
    let start = || rig.engine.start_test(&id(), TestKind::Stability, "0.1.0");
    let unknown = rig.engine.start_test(&GpuId::new("g9"), TestKind::Stability, "0.1.0");
    assert!(matches!(unknown, Err(TestError::UnknownGpu(_))));
    let test = rig.begin();
    let refused = start().unwrap_err().to_string();
    assert!(refused.contains("under way already"), "{refused}");
    // Its number is not another's.
    assert!(matches!(rig.engine.report_test(test + 1, "x", 1, None), Err(TestError::NoSuchTest(_))));
    // Unplugged, it ends.
    {
        let (home, targets) = (rig.engine.tuning_home(), rig.engine.tuning_targets());
        let lines = rig.engine.tuning.tick_test(&home, &targets, true).join(" ");
        assert!(lines.contains("the power adapter was unplugged"), "{lines}");
        // And with a reason of the engine's not to, none begins.
        let (kind, why) = (TestKind::Stability, Some("a test needs the power adapter".to_owned()));
        let begun = rig.engine.tuning.begin_test(&home, &targets[0], kind, "0.1.0", None, why);
        assert!(matches!(begun, Err(TestError::NotAvailable(_))));
    }
    // A record that cannot be read is not written over, and nothing begins.
    let path = rig.dir.join(file::VALIDATION_FILE);
    let (rig, _) = {
        std::fs::write(&path, "not json").unwrap();
        rig.restarted(MONDAY, false)
    };
    let refused = rig.engine.start_test(&id(), TestKind::Stability, "0.1.0").unwrap_err();
    assert!(refused.to_string().contains("the record of tests cannot be read"), "{refused}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "not json");
    assert!(rig.engine.cancel_test("me").is_err(), "none is under way");
    rig.finish();
}

#[test]
fn a_cancelled_test_is_told_to_stop_and_ends_unfinished() {
    let rig = TestRig::new("test-cancel");
    let test = rig.begin();
    rig.go_on(test, 5);
    let change = rig.engine.cancel_test("me").unwrap();
    assert!(change.state.run.unwrap().stopping);
    assert_eq!(rig.engine.report_test(test, "heavy", 9, None).unwrap(), LoadNext::Stop);
    let (result, change) = rig.engine.end_test(test, said(LoadEnd::Stopped)).unwrap();
    assert_eq!((result.outcome, result.detail.as_str()), (TestOutcome::NotFinished, "it was stopped after 5 s"));
    // Its client is told; nothing is kept of it.
    assert!(change.state.run.is_none() && change.state.results.is_empty());
    let record = std::fs::read_to_string(rig.dir.join(file::VALIDATION_FILE)).unwrap();
    let record: file::ValidationFile = serde_json::from_str(&record).unwrap();
    assert_eq!(record, file::ValidationFile::default());
    rig.finish();
}

#[test]
fn a_test_that_was_not_finished_leaves_the_last_result_in_place() {
    let rig = TestRig::new("test-keeps");
    let outcomes = |rig: &TestRig| {
        rig.engine.test_state().results.iter().map(|test| test.result.outcome).collect::<Vec<_>>()
    };
    let whole = |end| {
        let test = rig.begin();
        rig.go_on(test, 600);
        rig.engine.end_test(test, said(end)).unwrap();
    };
    whole(LoadEnd::Clean);
    assert_eq!(outcomes(&rig), [TestOutcome::Passed]);
    // Stopped by the user: nothing is kept. Ended by something else: both.
    whole(LoadEnd::Stopped);
    assert_eq!(outcomes(&rig), [TestOutcome::Passed]);
    whole(LoadEnd::Unusable);
    whole(LoadEnd::Unusable);
    assert_eq!(outcomes(&rig), [TestOutcome::Passed, TestOutcome::NotFinished]);
    // The next one that says something takes the place of both.
    whole(LoadEnd::Clean);
    assert_eq!(outcomes(&rig), [TestOutcome::Passed]);
    rig.finish();
}

#[test]
fn a_test_goes_on_in_the_engine_that_replaces_another() {
    let rig = TestRig::new("test-swap");
    let test = rig.begin();
    rig.go_on(test, 5);
    let next = engine_over(&rig.dir, &rig.controls, &rig.driver, MONDAY);
    assert!(next.test_at_start().is_empty(), "it is under way, not left behind");
    assert_eq!(next.test_state().run.map(|run| run.id), Some(test));
    assert_eq!(next.report_test(test, "heavy", 9, None).unwrap(), LoadNext::GoOn);
    drop(next);
    rig.finish();
}
