//! The profiles follow what feeds the machine, through the engine, on fake
//! controls that live in memory: which one takes whose place, what is put
//! back, what waits, and what the boot guard and a lost tune take away. No
//! plug is pulled and no hardware is touched.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use gt_core::validation::TestKind;
use gt_core::{
    Automatic, IncidentKind, Profile, ProfileDraft, ProfileState, SystemSample, TuningSource,
    TuningState, TuningStatus, TuningValues,
};

use super::tests::{discovery_of, gpu, temp_dir, test_trust};
use super::tests_profiles::change_of;
use super::tests_startup::{MONDAY, TUESDAY};
use super::tests_tuning::id;
use super::*;
use crate::baseline_store::BaselineStore;
use crate::testing::{Fake, FakeControls, FakeSystem};
use crate::validation::Moment;
use crate::{ApplyLevel, Settle};

const MAINS: Automatic = Automatic { mains: true, battery: false };
const BATTERY: Automatic = Automatic { mains: false, battery: true };

/// A run of the service on a laptop whose power limit and memory clock can
/// be changed.
pub(super) struct Laptop {
    pub dir: PathBuf,
    pub controls: FakeControls,
    system: Arc<FakeSystem>,
    pub engine: Engine,
    seconds: Arc<AtomicU64>,
}

pub(super) fn supply(on_ac: bool) -> SystemSample {
    SystemSample { on_ac: Some(on_ac), battery_present: Some(true), ..SystemSample::empty(0) }
}

pub(super) fn power(mw: u32) -> TuningValues {
    TuningValues { power_limit_mw: Some(mw), ..TuningValues::default() }
}

pub(super) fn clock(khz: i32) -> TuningValues {
    TuningValues { memory_clock_offset_khz: Some(khz), ..TuningValues::default() }
}

fn engine_over(dir: &Path, controls: &FakeControls, system: &Arc<FakeSystem>, session: u64) -> Engine {
    let fake = Fake { name: "fake", controls: Some(controls.clone()), ..Fake::default() };
    let store = BaselineStore::Dir { dir: dir.to_path_buf(), trust: test_trust() };
    let config = SamplerConfig::new(5_000);
    let discovery = discovery_of(vec![gpu("g0", fake)]);
    let system: Arc<dyn SystemSource> = Arc::<FakeSystem>::clone(system);
    let mut engine =
        Engine::start_with(discovery, store, JournalFinding::default(), config, system).unwrap();
    engine.set_boot_session_source(Arc::new(move || Some(session)));
    engine
}

impl Laptop {
    /// On mains, with the profiles `Fast` for mains (the memory clock, past
    /// its test) and `Quiet` for the battery (the power limit), both kept,
    /// and nothing applied.
    pub(super) fn new(name: &str) -> (Self, Profile, Profile) {
        let dir = temp_dir(name);
        let controls = FakeControls::laptop_with_mem_clock();
        let system = Arc::new(FakeSystem::answering(Ok(supply(true))));
        let engine = engine_over(&dir, &controls, &system, MONDAY);
        let laptop = Self { dir, controls, system, engine, seconds: Arc::default() };
        laptop.wind();
        let fast = laptop.marked("Fast", clock(150_000), MAINS);
        let quiet = laptop.marked("Quiet", power(110_000), BATTERY);
        laptop.engine.start_up_apply();
        laptop.engine.settle_start_up_apply(Settle::Stopped);
        laptop.engine.revert(&id()).unwrap();
        (laptop, fast, quiet)
    }

    fn wind(&self) {
        let seconds = Arc::clone(&self.seconds);
        self.engine.use_test_clock(Arc::new(move || Moment {
            awake_ms: seconds.load(Ordering::SeqCst) * 1000,
            slept_ms: 0,
        }));
    }

    /// A stored profile of `values`, kept, past its test, and marked.
    fn marked(&self, name: &str, values: TuningValues, automatic: Automatic) -> Profile {
        let draft = |id, automatic| ProfileDraft {
            id,
            name: name.to_owned(),
            gpu: Some(self::id()),
            values,
            automatic,
        };
        let profile = self.engine.put_profile(&draft(None, Automatic::NONE)).unwrap();
        self.engine.apply_profile(&id(), &profile.id, ApplyLevel::Tune).unwrap();
        self.engine.keep(&id()).unwrap();
        self.engine.pass_stability_test(&id());
        self.wind();
        self.engine.revert(&id()).unwrap();
        self.engine.put_profile(&draft(Some(profile.id), automatic)).unwrap()
    }

    /// `seconds` of samples that say what feeds the machine, and after each
    /// a look of the service's; the lines of all.
    pub(super) fn on(&self, mains: bool, seconds: u64) -> Vec<String> {
        self.system.set(Ok(supply(mains)));
        let mut lines = Vec::new();
        for _ in 0..seconds {
            self.seconds.fetch_add(1, Ordering::SeqCst);
            self.engine.supply_sample(&SampleEvent::System { sample: supply(mains) });
            lines.extend(self.engine.follow_supply());
        }
        lines
    }

    pub(super) fn state(&self) -> TuningState {
        self.engine.tuning_state(&id())
    }

    /// The profile that is applied, with where it came from and all that is
    /// applied.
    pub(super) fn applied(&self) -> (Option<String>, Option<TuningSource>, Option<TuningValues>) {
        let state = self.state();
        (state.profile, state.source, state.applied)
    }

    pub(super) fn profile(&self, id: &str) -> Profile {
        self.engine.profiles().into_iter().find(|profile| profile.id == id).expect("it is stored")
    }

    /// The machine goes down and Windows starts anew on `mains`; the
    /// start-up apply's lines.
    pub(super) fn crashed(self, mains: bool) -> (Self, Vec<String>) {
        let Self { dir, controls, system, engine, seconds } = self;
        drop(engine);
        controls.mem_clock().set_current(0);
        controls.power_limit().set_current(175_000);
        system.set(Ok(supply(mains)));
        let engine = engine_over(&dir, &controls, &system, TUESDAY);
        engine.recover_tuning_at_start();
        let laptop = Self { dir, controls, system, engine, seconds };
        laptop.wind();
        let lines = laptop.engine.start_up_apply();
        (laptop, lines)
    }

    /// What feeds the machine from now on; nobody has looked yet.
    pub(super) fn feed(&self, mains: bool) {
        self.system.set(Ok(supply(mains)));
    }

    /// The service, which runs in `process`, is asked to stop: what is
    /// applied is noted, and then put back.
    pub(super) fn stopped(&self, process: u32) {
        assert_eq!(self.engine.note_applied_at_stop(process), None);
        self.engine.settle_start_up_apply(Settle::Stopped);
        self.engine.revert(&id()).unwrap();
    }

    /// The service starts again in the run of Windows `session`, told that
    /// it replaces the one that ran in `replaces`; the start-up apply's
    /// lines.
    pub(super) fn started_again(self, session: u64, replaces: Option<u32>) -> (Self, Vec<String>) {
        let Self { dir, controls, system, engine, seconds } = self;
        drop(engine);
        let mut engine = engine_over(&dir, &controls, &system, session);
        if let Some(process) = replaces {
            engine.set_replaces(process);
        }
        engine.recover_tuning_at_start();
        let laptop = Self { dir, controls, system, engine, seconds };
        laptop.wind();
        let lines = laptop.engine.start_up_apply();
        (laptop, lines)
    }

    /// An update of the service that runs in `process`: both of the above.
    pub(super) fn updated(self, process: u32, session: u64, replaces: Option<u32>) -> (Self, Vec<String>) {
        self.stopped(process);
        self.started_again(session, replaces)
    }

    pub(super) fn finish(self) {
        drop(self.engine);
        std::fs::remove_dir_all(&self.dir).unwrap();
    }
}

#[test]
fn each_supply_brings_its_profile_and_takes_the_other_away() {
    let (laptop, fast, quiet) = Laptop::new("switch-both");
    // Nine seconds of battery are not enough, and the tenth is.
    assert_eq!(laptop.on(false, 10), Vec::<String>::new());
    let lines = laptop.on(false, 1);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("profiles for g0: the machine went on battery, and the profile `Quiet`"), "{lines:?}");
    assert_eq!(laptop.applied(), (Some(quiet.id.clone()), Some(TuningSource::OnBattery), Some(power(110_000))));
    assert_eq!(laptop.on(false, 60), Vec::<String>::new(), "once");

    // Back on mains nothing of the other is left: the clock is up and the
    // power limit is what it was.
    let lines = laptop.on(true, 11);
    assert!(lines[0].contains("was plugged in, and the profile `Fast`"), "{lines:?}");
    assert!(lines[0].contains("applied until then: the power limit of 110.0 W"), "{lines:?}");
    assert_eq!(laptop.applied(), (Some(fast.id.clone()), Some(TuningSource::PluggedIn), Some(clock(150_000))));
    assert_eq!(laptop.controls.power_limit().current(), Some(175_000));
    // Each apply has its two minutes; the replaced one was settled.
    assert_eq!((laptop.engine.start_up_applies_pending(), laptop.engine.automatic_applies_made()), (1, 3));
    let lines = laptop.engine.settle_start_up_apply(Settle::Survived);
    assert!(lines[0].starts_with("apply when plugged in for g0: the profile"), "{lines:?}");
    assert!(lines[0].contains("is recorded as survived"), "{lines:?}");
    laptop.finish();
}

#[test]
fn a_tune_applied_by_hand_makes_way_for_a_marked_profile_and_only_for_one() {
    let (laptop, fast, quiet) = Laptop::new("switch-by-hand");
    let both = TuningValues { power_limit_mw: Some(150_000), ..clock(75_000) };
    laptop.engine.apply(&id(), &both, ApplyLevel::Tune).unwrap();
    laptop.on(false, 11);
    // All of it is gone, also the clock that `Quiet` does not name.
    assert_eq!(laptop.applied().2, Some(power(110_000)));
    assert_eq!(laptop.controls.mem_clock().current(), Some(0));

    // Nothing marked for mains: what was applied by hand stays.
    let unmarked = ProfileDraft { automatic: Automatic::NONE, ..change_of(&fast) };
    laptop.engine.put_profile(&unmarked).unwrap();
    laptop.engine.apply(&id(), &both, ApplyLevel::Tune).unwrap();
    assert_eq!(laptop.on(true, 11), Vec::<String>::new());
    assert_eq!(laptop.applied(), (None, Some(TuningSource::Manual), Some(both)));
    // A profile marked for the other one alone goes, whoever applied it.
    laptop.on(false, 11);
    laptop.engine.apply_profile(&id(), &quiet.id, ApplyLevel::Tune).unwrap();
    let lines = laptop.on(true, 11);
    assert!(lines[0].contains("`Quiet`") && lines[0].contains("was put back: it is marked for the other one"), "{lines:?}");
    assert_eq!(laptop.state().status, TuningStatus::None);
    laptop.finish();
}

#[test]
fn a_profile_marked_for_both_stays_through_every_change() {
    let (laptop, fast, _) = Laptop::new("switch-one-for-both");
    let both = ProfileDraft { automatic: Automatic::BOTH, ..change_of(&fast) };
    laptop.engine.put_profile(&both).unwrap();
    laptop.on(false, 11);
    let since = laptop.state().applied_at_unix_s;
    let writes = laptop.controls.writes().len();
    let lines = laptop.on(true, 11);
    assert!(lines[0].ends_with("is applied already"), "{lines:?}");
    assert_eq!((laptop.controls.writes().len(), laptop.state().applied_at_unix_s), (writes, since));
    laptop.finish();
}

#[test]
fn it_waits_for_a_test_and_does_nothing_when_the_supply_is_back_by_then() {
    let (laptop, fast, _) = Laptop::new("switch-waits");
    laptop.engine.apply_profile(&id(), &fast.id, ApplyLevel::Tune).unwrap();
    let test = laptop.engine.start_test(&id(), TestKind::Stability, "0.1.0").unwrap().id;
    assert_eq!(laptop.on(false, 20), Vec::<String>::new());
    assert!(laptop.engine.supply_changed(), "it is owed");
    assert_eq!(laptop.applied().0, Some(fast.id.clone()));
    // Plugged in again before the test has ended.
    assert_eq!(laptop.on(true, 11), Vec::<String>::new());
    laptop.engine.cancel_test("a test").unwrap();
    laptop.engine.end_test_for_stop("the test is over");
    let lines = laptop.on(true, 1);
    assert!(lines[0].contains("`Fast`") && lines[0].ends_with("is applied already"), "{lines:?} {test}");
    laptop.finish();
}

#[test]
fn a_machine_that_goes_down_under_it_finds_nothing_applied_and_the_marks_gone() {
    let (laptop, fast, quiet) = Laptop::new("switch-crash");
    laptop.on(false, 11);
    laptop.on(true, 11);
    assert_eq!(laptop.applied().0, Some(fast.id.clone()));
    let (laptop, lines) = laptop.crashed(true);
    assert!(lines[0].contains("the boot guard tripped"), "{lines:?}");
    assert_eq!(laptop.state().status, TuningStatus::None);
    let after = laptop.profile(&fast.id);
    assert_eq!((after.state, after.automatic), (ProfileState::Suspect, Automatic::NONE));
    // The other one follows the supply as before.
    let lines = laptop.on(false, 11);
    assert!(lines[0].contains("`Quiet`"), "{lines:?}");
    assert_eq!(laptop.applied().0, Some(quiet.id));
    laptop.finish();
}

#[test]
fn a_profile_lost_under_way_is_not_applied_by_itself_again_until_it_was_by_hand() {
    let (laptop, fast, _) = Laptop::new("switch-lost");
    laptop.on(false, 11);
    laptop.on(true, 11);
    laptop.engine.settle_start_up_apply(Settle::Survived);
    // The driver was reset: the clock is gone while it was watched.
    laptop.controls.mem_clock().set_current(0);
    assert_eq!(laptop.engine.check_applied().len(), 1);
    laptop.on(false, 11);
    let lines = laptop.on(true, 11);
    assert!(lines[0].contains("`Fast`") && lines[0].contains("its values were lost while they were applied"), "{lines:?}");
    let state = laptop.state();
    let incident = state.last_incident.unwrap();
    assert_eq!(incident.kind, IncidentKind::SwitchRefused);
    assert!(incident.detail.starts_with("the profile `Fast` (p-"), "{}", incident.detail);
    // The report leaves the machine, so the name stays out of it.
    let reported = laptop.engine.report("t").gpus[0].last_incident.clone().unwrap();
    assert_eq!(reported.detail, incident.detail.replace("`Fast` ", ""));
    // What is meant for the battery goes all the same.
    assert_eq!(state.status, TuningStatus::None);

    laptop.engine.apply_profile(&id(), &fast.id, ApplyLevel::Tune).unwrap();
    laptop.on(false, 11);
    laptop.on(true, 11);
    assert_eq!(laptop.applied().0, Some(fast.id));
    laptop.finish();
}

#[test]
fn a_start_applies_the_profile_of_the_supply_of_that_moment() {
    let (laptop, _, quiet) = Laptop::new("switch-at-start");
    let (laptop, lines) = laptop.crashed(false);
    assert!(lines[0].contains("`Quiet`") && lines[0].contains("was applied"), "{lines:?}");
    assert_eq!(laptop.applied().1, Some(TuningSource::StartUp));
    assert_eq!(laptop.applied().0, Some(quiet.id));
    // It follows that supply: nothing changes while it lasts.
    assert_eq!(laptop.on(false, 30), Vec::<String>::new());
    laptop.finish();
}
