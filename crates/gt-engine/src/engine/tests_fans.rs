//! The fans through the engine's one apply path, on a fake backend whose
//! fans live in memory: shown, checked, journaled first, written last, read
//! back, handed back to the driver by every put-back, watched and recovered
//! at start. No hardware is touched.

use gt_core::{
    ControlId, FanCurve, FanPoint, FanSetting, IncidentKind, ProfileDraft, ProfileState,
    TuningStatus, TuningValues,
};

use super::tests::{gpu, temp_dir, test_trust};
use super::tests_tuning::{id, start_in};
use super::*;
use crate::baseline_store::BaselineStore;
use crate::profiles::ProfileError;
use crate::testing::{Fake, FakeControls, FakeFans, FanDriver};
use crate::tuning::store::{self, Journal, Phase};
use crate::tuning::{TuningError, DROPPED_ON_TRIAL, UNVERIFIED_NOTE};

const FANS: ControlId = ControlId::Fans;
pub(super) const DRIVER: u32 = 0;
pub(super) const MANUAL: u32 = 1;

/// A set of values that names the fans alone.
pub(super) fn fans(setting: FanSetting) -> TuningValues {
    TuningValues { fans: Some(setting), ..TuningValues::default() }
}

pub(super) fn fixed(percent: u32) -> FanSetting {
    FanSetting::Fixed { percent }
}

pub(super) fn curve() -> FanSetting {
    let points = [
        FanPoint { temp_mc: 40_000, percent: 30 },
        FanPoint { temp_mc: 60_000, percent: 55 },
        FanPoint { temp_mc: 80_000, percent: 100 },
    ];
    FanSetting::Curve { points: FanCurve::new(&points).unwrap() }
}

pub(super) fn target() -> FanSetting {
    FanSetting::Target { temp_mc: 70_000, floor_percent: Some(30) }
}

/// An engine over one GPU, `g0`, with the development laptop's controls and
/// two fans, with its data folder in `dir`.
pub(super) struct FanRig {
    pub(super) dir: PathBuf,
    pub(super) controls: FakeControls,
    pub(super) fans: FakeFans,
    pub(super) engine: Engine,
    /// How many fan calls [`FanRig::calls`] has already shown.
    seen_calls: std::cell::Cell<usize>,
}

pub(super) fn engine_in(dir: &Path, controls: &FakeControls, fans: &FakeFans) -> Engine {
    let fake = Fake {
        name: "fake",
        controls: Some(controls.clone()),
        fans: Some(fans.clone()),
        ..Fake::default()
    };
    let store = BaselineStore::Dir { dir: dir.to_path_buf(), trust: test_trust() };
    start_in(vec![gpu("g0", fake)], store)
}

pub(super) fn rig_over(name: &str, fans: FakeFans) -> FanRig {
    let dir = temp_dir(name);
    let controls = FakeControls::laptop();
    let engine = engine_in(&dir, &controls, &fans);
    FanRig { dir, controls, fans, engine, seen_calls: Default::default() }
}

/// Two fans under the driver's control, range 30 to 100 %.
pub(super) fn rig(name: &str) -> FanRig {
    rig_over(name, FakeFans::new(2))
}

impl FanRig {
    pub(super) fn apply(&self, values: TuningValues) -> Result<gt_core::Applied, TuningError> {
        self.engine.apply(&id(), &values, crate::ApplyLevel::Tune)
    }

    pub(super) fn control(&self) -> gt_core::ControlInfo {
        let controls = self.engine.controls(&id()).unwrap();
        controls.into_iter().find(|info| info.id == FANS).expect("the fans are listed")
    }

    pub(super) fn state(&self) -> gt_core::TuningState {
        self.engine.tuning_state(&id())
    }

    pub(super) fn journal(&self) -> Journal {
        store::load_journal(&self.dir, &test_trust()).unwrap()
    }

    /// The fan calls made since the last look: the fan and the speed
    /// (`None`: given back to the driver).
    pub(super) fn calls(&self) -> Vec<(u32, Option<u32>)> {
        let calls = self.fans.calls();
        let seen = self.seen_calls.get();
        self.seen_calls.set(calls.len());
        calls[seen..].to_vec()
    }

    pub(super) fn save(&self, name: &str, values: TuningValues) -> Result<gt_core::Profile, ProfileError> {
        let draft =
            ProfileDraft { id: None, name: name.into(), gpu: Some(id()), values, automatic: gt_core::Automatic::NONE };
        self.engine.put_profile(&draft)
    }

    /// The service is restarted over the same folder and hardware.
    fn restarted(self) -> FanRig {
        let FanRig { dir, controls, fans, engine, seen_calls } = self;
        drop(engine);
        FanRig { engine: engine_in(&dir, &controls, &fans), dir, controls, fans, seen_calls }
    }

    /// The one line recovery returns, and the newest incident's detail once
    /// the entry is closed.
    fn recover_closed(&self, kind: IncidentKind) -> String {
        let lines = self.engine.recover_tuning_at_start();
        assert_eq!(lines.len(), 1, "{lines:?}");
        let state = self.state();
        assert_eq!(state.status, TuningStatus::None);
        assert!(self.journal().entries.is_empty());
        let incident = state.last_incident.expect("an incident");
        assert_eq!(incident.kind, kind);
        incident.detail
    }

    pub(super) fn finish(self) {
        drop(self.engine);
        std::fs::remove_dir_all(&self.dir).unwrap();
    }
}

#[test]
fn the_fans_are_shown_last_in_percent_with_every_fan_and_start_unverified() {
    let rig = rig("fans-shown");
    let ids: Vec<ControlId> = rig.engine.controls(&id()).unwrap().iter().map(|i| i.id).collect();
    assert_eq!(ids.last(), Some(&FANS), "written last: {ids:?}");
    let info = rig.control();
    assert_eq!(info.state, CapabilityState::Unverified);
    assert_eq!(info.note.as_deref(), Some(UNVERIFIED_NOTE));
    assert_eq!((info.min, info.max, info.step), (Some(30), Some(100), Some(1)));
    assert_eq!((info.current, info.applied, info.unit), (None, None, gt_core::ControlUnit::Percent));
    let shown = info.fans.expect("what the fans hold");
    assert_eq!((shown.setting, shown.applied), (Some(FanSetting::Automatic), None));
    assert_eq!(shown.fans.len(), 2);
    assert!(rig.fans.calls().is_empty(), "looking wrote nothing");
    rig.finish();
}

#[test]
fn a_gpu_without_fans_or_without_a_set_call_refuses_them_with_the_reason() {
    let rig = rig_over("fans-none", FakeFans::new(0));
    assert_eq!(rig.control().state, CapabilityState::unavailable("this GPU reports no fans of its own"));
    let error = rig.apply(fans(fixed(60))).unwrap_err();
    assert!(matches!(error, TuningError::NotAvailable(_)), "{error:?}");
    assert_eq!(error.to_string(), "fan control cannot be changed here: this GPU reports no fans of its own");
    rig.finish();

    let rig = rig_over("fans-read-only", FakeFans::new(2).read_only());
    assert_eq!(rig.control().state, CapabilityState::ReadOnly);
    let error = rig.apply(fans(FanSetting::Max)).unwrap_err();
    assert!(error.to_string().ends_with("this graphics driver offers no way to set the fans"), "{error}");
    assert!(rig.fans.writes().is_empty());
    rig.finish();

    let rig = rig_over("fans-one-speed", FakeFans::new(2).with_range(100, 100));
    assert_eq!(rig.control().state, CapabilityState::ReadOnly);
    rig.finish();
}

#[test]
fn every_rule_of_a_fan_setting_is_checked_before_anything_is_written() {
    let rig = rig("fans-refused");
    let refused = |values: TuningValues, text: &str| {
        let error = rig.apply(values).unwrap_err();
        assert!(matches!(error, TuningError::OutOfRange(_)), "{error:?}");
        assert_eq!(error.to_string(), text);
    };
    refused(
        fans(fixed(20)),
        "a fixed speed of 20 % is outside the 30 % to 100 % this GPU allows for its fans",
    );
    refused(
        fans(FanSetting::Target { temp_mc: 78_000, floor_percent: None }),
        "a temperature target of 78 C is above 77 C: it must stay at least 10 C under the GPU \
         temperature limit of 87 C",
    );
    // The limit named in the same apply is the one that counts.
    let both = TuningValues {
        gpu_temp_limit_mc: Some(80_000),
        ..fans(FanSetting::Target { temp_mc: 71_000, floor_percent: None })
    };
    refused(
        both,
        "a temperature target of 71 C is above 70 C: it must stay at least 10 C under the GPU \
         temperature limit of 80 C",
    );
    let falling = [FanPoint { temp_mc: 40_000, percent: 60 }, FanPoint { temp_mc: 80_000, percent: 50 }];
    refused(
        fans(FanSetting::Curve { points: FanCurve::new(&falling).unwrap() }),
        "the speed of a fan curve may not fall as the temperature rises: point 2 asks for 50 %, \
         below the 60 % of point 1",
    );
    assert!(rig.fans.writes().is_empty() && rig.controls.writes().is_empty());
    assert!(rig.journal().entries.is_empty());
    rig.finish();
}

#[test]
fn a_curve_or_a_target_is_written_as_its_first_speed_and_journaled_as_itself() {
    let rig = rig("fans-loop-first");
    // The GPU is at 55 C: the curve reads 48.75 % there, rounded to 49 %.
    let applied = rig.apply(fans(curve())).unwrap();
    assert_eq!(rig.fans.writes(), [fixed(49)], "the backend never sees a curve");
    assert_eq!(rig.calls(), [(0, Some(49)), (1, Some(49))]);
    assert_eq!(applied.first_confirmed, [FANS]);
    let entry = rig.journal().entry(&id()).cloned().expect("an entry");
    assert_eq!((entry.phase, entry.applied.fans), (Phase::Applied, Some(curve())));
    let shown = rig.control().fans.unwrap();
    assert_eq!((shown.applied, shown.commanded_percent), (Some(curve()), Some(49)));
    assert!(!shown.guard_holds);
    // A target starts where the fans are: under manual control, at the
    // speed they are driven to (49 % now).
    let same = rig.apply(fans(target())).unwrap();
    assert_eq!(rig.fans.writes()[1..], [fixed(49)]);
    assert!(same.first_confirmed.is_empty(), "the fans held 49 % already");
    let entry = rig.journal().entry(&id()).cloned().unwrap();
    assert_eq!(entry.applied.fans, Some(target()));
    assert_eq!(rig.control().fans.unwrap().commanded_percent, Some(49));
    rig.engine.revert(&id()).unwrap();
    // From the driver's control, driven to 49 % as the sample says, with a
    // floor of 50 %: the floor.
    let floored = FanSetting::Target { temp_mc: 70_000, floor_percent: Some(50) };
    rig.apply(fans(floored)).unwrap();
    assert_eq!(rig.fans.writes().last(), Some(&fixed(50)));
    rig.engine.revert(&id()).unwrap();
    // Under manual control, the highest speed the fans are driven to.
    rig.fans.set_fan(0, MANUAL, 62);
    rig.fans.set_fan(1, MANUAL, 58);
    rig.apply(fans(target())).unwrap();
    assert_eq!(rig.fans.writes().last(), Some(&fixed(62)));
    rig.finish();
}

#[test]
fn a_speed_is_refused_where_the_temperature_or_its_limit_cannot_be_read() {
    let rig = rig("fans-no-temperature");
    rig.fans.set_temps(None, Some(87_000));
    let error = rig.apply(fans(fixed(60))).unwrap_err();
    assert!(matches!(error, TuningError::NotAvailable(_)), "{error:?}");
    assert_eq!(
        error.to_string(),
        "the fans are not set to fixed 60 % here, because the GPU's temperature cannot be read: a \
         speed this app holds has to be watched against the temperature. Automatic and maximum \
         need no temperature"
    );
    // Maximum and automatic need none.
    rig.apply(fans(FanSetting::Max)).unwrap();
    rig.apply(fans(FanSetting::Automatic)).unwrap();
    rig.finish();
}

#[test]
fn a_fixed_speed_is_journaled_first_written_read_back_confirmed_and_handed_back() {
    let rig = rig("fans-fixed");
    let applied = rig.apply(fans(fixed(60))).unwrap();
    assert_eq!(rig.calls(), [(0, Some(60)), (1, Some(60))]);
    assert_eq!(rig.fans.now(), [(MANUAL, 60), (MANUAL, 60)]);
    assert_eq!(applied.first_confirmed, [FANS]);
    assert!(applied.notes.is_empty(), "an exact read-back says nothing");
    let entry = rig.journal().entry(&id()).cloned().expect("an entry");
    assert_eq!(entry.phase, Phase::Applied);
    assert_eq!((entry.applied.fans, entry.before.fans), (Some(fixed(60)), Some(FanSetting::Automatic)));
    let info = rig.control();
    assert_eq!(info.state, CapabilityState::Available);
    let shown = info.fans.unwrap();
    assert_eq!((shown.setting, shown.applied), (Some(fixed(60)), Some(fixed(60))));
    // A revert gives every fan back to the driver.
    let reverted = rig.engine.revert(&id()).unwrap();
    assert_eq!(reverted.restored, fans(FanSetting::Automatic));
    assert_eq!(rig.calls(), [(0, None), (1, None)]);
    assert_eq!(rig.fans.now(), [(DRIVER, 60), (DRIVER, 60)]);
    assert!(rig.journal().entries.is_empty());
    rig.finish();
}

#[test]
fn maximum_is_the_top_of_the_range_and_over_fans_already_there_confirms_nothing() {
    let rig = rig_over("fans-max", FakeFans::new(2).with_range(20, 90));
    rig.fans.set_all(MANUAL, 90);
    let same = rig.apply(fans(FanSetting::Max)).unwrap();
    assert_eq!(rig.calls(), [(0, Some(90)), (1, Some(90))]);
    assert!(same.first_confirmed.is_empty(), "nothing changed");
    assert_eq!(rig.control().state, CapabilityState::Unverified);
    rig.engine.revert(&id()).unwrap();
    // From the driver's control it changes the fans: the control's test.
    let changed = rig.apply(fans(FanSetting::Max)).unwrap();
    assert_eq!(changed.first_confirmed, [FANS]);
    rig.finish();
}

#[test]
fn automatic_over_fans_the_driver_holds_confirms_nothing() {
    let rig = rig("fans-automatic");
    let same = rig.apply(fans(FanSetting::Automatic)).unwrap();
    assert_eq!(rig.calls(), [(0, None), (1, None)]);
    assert!(same.first_confirmed.is_empty());
    assert_eq!(same.state.status, TuningStatus::Applied);
    rig.finish();
}

#[test]
fn fans_at_no_one_setting_are_recorded_as_automatic_and_any_apply_over_them_is_a_change() {
    let rig = rig("fans-not-one");
    rig.fans.set_fan(0, MANUAL, 60);
    let shown = rig.control().fans.unwrap();
    assert_eq!(shown.setting, None, "not one setting");
    let applied = rig.apply(fans(fixed(60))).unwrap();
    assert_eq!(applied.first_confirmed, [FANS]);
    let entry = rig.journal().entry(&id()).cloned().unwrap();
    assert_eq!(entry.before.fans, Some(FanSetting::Automatic));
    rig.finish();
}

#[test]
fn a_speed_another_program_held_is_recorded_and_the_fans_go_to_the_driver_all_the_same() {
    let rig = rig("fans-held-before");
    rig.fans.set_all(MANUAL, 70);
    rig.apply(fans(fixed(60))).unwrap();
    let entry = rig.journal().entry(&id()).cloned().unwrap();
    assert_eq!(entry.before.fans, Some(fixed(70)), "the journal records what was there");
    rig.calls();
    rig.engine.revert(&id()).unwrap();
    assert_eq!(rig.calls(), [(0, None), (1, None)], "handed to the driver, not back to 70 %");
    assert_eq!(rig.fans.now(), [(DRIVER, 60), (DRIVER, 60)]);
    rig.finish();
}

#[test]
fn a_driver_that_rounds_by_one_percent_is_in_place_and_said_once() {
    let rig = rig_over("fans-rounds", FakeFans::new(2).with_driver(FanDriver::RoundsByOne));
    let applied = rig.apply(fans(fixed(60))).unwrap();
    assert_eq!(applied.state.status, TuningStatus::Applied);
    assert_eq!(
        applied.notes,
        ["the fans were set to 60 % and fan 0 reads 59 %, fan 1 reads 59 %: taken as in place, \
          since a driver may round a speed by one percent"]
    );
    // The watch takes it as in place too.
    assert!(rig.engine.check_applied().is_empty());
    rig.finish();
}

#[test]
fn a_driver_that_ignores_the_set_fails_the_read_back_and_nothing_stays_applied() {
    let rig = rig_over("fans-ignored", FakeFans::new(2).with_driver(FanDriver::Ignores));
    let error = rig.apply(fans(fixed(60))).unwrap_err();
    assert!(matches!(error, TuningError::ReadbackMismatch(_)), "{error:?}");
    assert_eq!(
        error.to_string(),
        "fan control was written as fixed 60 % but reads back as automatic; it was put back and \
         nothing stays applied"
    );
    assert_eq!(rig.state().status, TuningStatus::None);
    assert!(rig.journal().entries.is_empty());
    assert_eq!(rig.control().state, CapabilityState::ReadOnly, "read-only for this run");
    rig.finish();
}

#[test]
fn a_driver_that_takes_the_first_fan_and_refuses_the_second_is_handed_back() {
    let rig = rig("fans-second-refused");
    let refused = GpuError::InvalidArgument { what: "the driver refused it".into() };
    rig.fans.fail_fan(1, refused);
    let error = rig.apply(fans(fixed(60))).unwrap_err();
    assert!(matches!(error, TuningError::Backend(_)), "{error:?}");
    let detail = rig.state().last_incident.expect("an incident").detail;
    assert!(
        detail.starts_with(
            "fan control could not be set to fixed 60 %: the driver did not accept the write \
             (setting fan 1 to 60 % failed: invalid argument: the driver refused it)"
        ),
        "{detail}"
    );
    assert!(detail.ends_with("; it was put back and nothing stays applied"), "{detail}");
    // Fan 0 took it; both are handed to the driver.
    assert_eq!(rig.calls(), [(0, Some(60)), (1, Some(60)), (0, None), (1, None)]);
    assert_eq!(rig.fans.now(), [(DRIVER, 60), (DRIVER, 40)]);
    assert!(rig.journal().entries.is_empty());
    rig.finish();
}

#[test]
fn a_later_apply_that_fails_hands_the_fans_back_with_everything_else() {
    let rig = rig("fans-later-failure");
    rig.apply(fans(fixed(60))).unwrap();
    rig.calls();
    rig.controls.power_limit().fail_next_writes(1, GpuError::vendor_call("NVAPI", -5));
    let error = rig.apply(TuningValues { power_limit_mw: Some(100_000), ..TuningValues::default() });
    assert!(error.is_err());
    // What the entry names from before is put back: the power limit, and
    // the fans to the driver.
    assert_eq!(rig.calls(), [(0, None), (1, None)]);
    assert_eq!(rig.fans.now(), [(DRIVER, 60), (DRIVER, 60)]);
    assert_eq!(rig.controls.power_limit().current(), Some(175_000));
    assert!(rig.journal().entries.is_empty());
    rig.finish();
}

#[test]
fn a_profile_on_trial_that_is_put_back_hands_the_fans_to_the_driver() {
    let rig = rig("fans-trial");
    let profile = rig.save("Quiet", fans(fixed(40))).unwrap();
    rig.engine.apply_profile(&id(), &profile.id, crate::ApplyLevel::Tune).unwrap();
    let listed = rig.engine.profiles().into_iter().find(|p| p.id == profile.id).unwrap();
    assert_eq!(listed.state, ProfileState::OnTrial);
    rig.calls();
    // The trial fails or runs out: what was there is put back.
    rig.engine.revert(&id()).unwrap();
    assert_eq!(rig.calls(), [(0, None), (1, None)]);
    let listed = rig.engine.profiles().into_iter().find(|p| p.id == profile.id).unwrap();
    assert_eq!(listed.state, ProfileState::Untested);
    rig.finish();
}

#[test]
fn fans_found_changed_are_dropped_with_what_they_read_and_nothing_is_written() {
    let rig = rig("fans-dropped");
    let profile = rig.save("Steady", fans(fixed(60))).unwrap();
    rig.engine.apply_profile(&id(), &profile.id, crate::ApplyLevel::Tune).unwrap();
    rig.calls();
    assert!(rig.engine.check_applied().is_empty(), "still in place");
    rig.fans.set_all(DRIVER, 45);
    let dropped = rig.engine.check_applied();
    let incident = dropped[0].last_incident.clone().unwrap();
    assert_eq!(incident.kind, IncidentKind::Dropped);
    assert_eq!(
        incident.detail,
        "fan control reads automatic where fixed 60 % was applied: the driver was reset or \
         another program changed it"
    );
    assert!(rig.calls().is_empty(), "nothing is written");
    let listed = rig.engine.profiles().into_iter().find(|p| p.id == profile.id).unwrap();
    assert_eq!((listed.state, listed.state_detail), (ProfileState::Failed, Some(DROPPED_ON_TRIAL.to_owned())));
    rig.finish();
}

/// A run that set the fans to 60 % and ended without putting them back;
/// the rig that comes back is the next run, before recovery.
fn after_a_crash(name: &str) -> FanRig {
    let first = rig(name);
    first.apply(fans(fixed(60))).unwrap();
    let next = first.restarted();
    next.calls();
    next
}

#[test]
fn fans_still_held_at_start_are_handed_to_the_driver() {
    let rig = after_a_crash("fans-recover-still");
    let detail = rig.recover_closed(IncidentKind::RevertedAtStart);
    assert_eq!(
        detail,
        "fan control set to fixed 60 % was still applied when the service started, with nobody \
         watching it; it was put back to automatic"
    );
    assert_eq!(rig.calls(), [(0, None), (1, None)]);
    assert_eq!(rig.fans.now(), [(DRIVER, 60), (DRIVER, 60)]);
    rig.finish();
}

#[test]
fn fans_back_with_the_driver_at_start_close_the_entry_as_lost() {
    let rig = after_a_crash("fans-recover-lost");
    rig.fans.set_all(DRIVER, 40);
    let detail = rig.recover_closed(IncidentKind::Lost);
    assert_eq!(
        detail,
        "fan control set to fixed 60 %, applied earlier, is gone (fan control reads automatic): \
         Windows or the driver restarted; the journal entry was closed as lost and nothing was \
         written"
    );
    assert!(rig.calls().is_empty());
    rig.finish();
}

#[test]
fn fans_at_another_speed_at_start_are_left_alone() {
    let rig = after_a_crash("fans-recover-other");
    rig.fans.set_all(MANUAL, 80);
    let detail = rig.recover_closed(IncidentKind::UnresolvedAtStart);
    assert_eq!(
        detail,
        "fan control set to fixed 60 %, applied earlier, could not be accounted for at start: fan \
         control reads fixed 80 %, which is neither what was applied (fixed 60 %) nor what was \
         there before (automatic); nothing was written and the journal entry was closed"
    );
    assert!(rig.calls().is_empty());
    assert_eq!(rig.fans.now(), [(MANUAL, 80), (MANUAL, 80)]);
    rig.finish();
}

#[test]
fn profiles_hold_all_five_modes_and_each_may_be_applied_and_marked_for_start() {
    let rig = rig("fans-profiles");
    for (name, setting) in [
        ("Auto", FanSetting::Automatic),
        ("Fixed", fixed(60)),
        ("Max", FanSetting::Max),
        ("Curve", curve()),
        ("Target", target()),
    ] {
        let saved = rig.save(name, fans(setting)).unwrap();
        assert_eq!(saved.values.fans, Some(setting));
        assert!(saved.can_apply_automatically, "{name}: the guard watches every speed this app holds");
    }
    // A profile is checked the way an apply checks it, numbers only.
    let error = rig.save("Bad", fans(fixed(10))).unwrap_err();
    assert!(matches!(error, ProfileError::OutOfRange(_)), "{error:?}");
    // A curve is applied, at its first speed.
    let listed = rig.engine.profiles();
    let curve_profile = listed.iter().find(|p| p.name == "Curve").unwrap();
    rig.engine.apply_profile(&id(), &curve_profile.id, crate::ApplyLevel::Tune).unwrap();
    assert_eq!(rig.fans.writes(), [fixed(49)]);
    // The mark to apply at start is taken.
    let fixed_profile = listed.iter().find(|p| p.name == "Fixed").unwrap();
    let marked = ProfileDraft {
        id: Some(fixed_profile.id.clone()),
        name: fixed_profile.name.clone(),
        gpu: None,
        values: fixed_profile.values,
        automatic: gt_core::Automatic::BOTH,
    };
    let marked = rig.engine.put_profile(&marked).unwrap();
    assert!(marked.automatic.any());
    // With a value that is not safe at start, it is not.
    let both = TuningValues { memory_clock_offset_khz: Some(0), ..fans(fixed(60)) };
    let draft = ProfileDraft { id: None, name: "Both".into(), gpu: Some(id()), values: both, automatic: gt_core::Automatic::BOTH };
    let error = rig.engine.put_profile(&draft).unwrap_err();
    assert!(matches!(error, ProfileError::Invalid(_)), "{error:?}");
    rig.finish();
}
