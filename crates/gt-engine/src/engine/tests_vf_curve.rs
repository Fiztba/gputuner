//! The V/F curve through the engine's one apply path, on a fake backend whose
//! curve lives in memory: shown with its step and its range brought inward,
//! checked (a curve that fails validation never reaches the write),
//! journaled first, written, read back, put back by every put-back, watched
//! and recovered at start, held by profiles and never applied at start; a
//! shape made into offsets at each apply and named by itself while they
//! stay. Each of the fake's five drivers is met. No hardware is touched.

use gt_core::{
    limit_shape, shape_of, ControlId, IncidentKind, ProfileDraft, ProfileState, TuningSource,
    TuningStatus, TuningValues, VfOffset, VfOffsets, VfSetting, VfShape, VfShapeSetting,
};

use super::tests::{gpu, temp_dir, test_trust};
use super::tests_tuning::{id, start_in};
use super::*;
use crate::baseline_store::BaselineStore;
use crate::profiles::ProfileError;
use crate::testing::{CurveDriver, Fake, FakeControls, FakeCurve};
use crate::tuning::store::{self, Journal, JournalEntry, Phase};
use crate::tuning::{TuningError, DROPPED_ON_TRIAL, UNVERIFIED_NOTE};

const VF: ControlId = ControlId::VfCurve;
/// The fake laptop's step, in kHz.
const STEP: i64 = 15_000;

/// Offsets of `khz` at points 1 to `last` of the laptop's curve, and 0 at
/// the rest.
fn up_to(last: u32, khz: i32) -> VfOffsets {
    let points: Vec<VfOffset> = (1..127)
        .map(|index| VfOffset { index, offset_khz: if index <= last { khz } else { 0 } })
        .collect();
    VfOffsets::new(&points).unwrap()
}

/// Offsets of 0 below point `first` of the laptop's curve, and `khz` from
/// it on.
fn from(first: u32, khz: i32) -> VfOffsets {
    let points: Vec<VfOffset> = (1..127)
        .map(|index| VfOffset { index, offset_khz: if index >= first { khz } else { 0 } })
        .collect();
    VfOffsets::new(&points).unwrap()
}

/// One offset of `khz` at every changeable point of the laptop's curve.
fn flat(khz: i32) -> VfOffsets {
    up_to(126, khz)
}

/// A set of values that names the V/F curve alone, as points.
fn vf(offsets: VfOffsets) -> TuningValues {
    TuningValues { vf_curve: Some(offsets.into()), ..TuningValues::default() }
}

/// A shape of the curve.
fn shape(offset_khz: i32, limit_uv: Option<u32>) -> VfShapeSetting {
    VfShapeSetting { offset_khz, limit_uv }
}

/// A set of values that names the V/F curve alone, as a shape.
fn vf_shape(offset_khz: i32, limit_uv: Option<u32>) -> TuningValues {
    TuningValues { vf_curve: Some(shape(offset_khz, limit_uv).into()), ..TuningValues::default() }
}

/// +45 MHz with a limit asked at 1002 mV: taken at point 78, at 1000 mV.
const LIMIT_ASKED: u32 = 1_002_000;
const LIMIT_TAKEN: u32 = 1_000_000;

struct CurveRig {
    dir: PathBuf,
    controls: FakeControls,
    curve: FakeCurve,
    engine: Engine,
}

fn engine_in(dir: &Path, controls: &FakeControls, curve: &FakeCurve) -> Engine {
    let fake = Fake {
        name: "fake",
        controls: Some(controls.clone()),
        curve: Some(curve.clone()),
        ..Fake::default()
    };
    let store = BaselineStore::Dir { dir: dir.to_path_buf(), trust: test_trust() };
    start_in(vec![gpu("g0", fake)], store)
}

/// The development laptop's controls, and `curve`.
fn rig_over(name: &str, curve: FakeCurve) -> CurveRig {
    let dir = temp_dir(name);
    let controls = FakeControls::laptop();
    let engine = engine_in(&dir, &controls, &curve);
    CurveRig { dir, controls, curve, engine }
}

/// The laptop's curve, every offset 0, with a driver that takes sets.
fn rig(name: &str) -> CurveRig {
    rig_over(name, FakeCurve::laptop())
}

impl CurveRig {
    fn apply(&self, values: TuningValues) -> Result<gt_core::Applied, TuningError> {
        self.engine.apply(&id(), &values, crate::ApplyLevel::Tune)
    }

    fn control(&self) -> gt_core::ControlInfo {
        let controls = self.engine.controls(&id()).unwrap();
        controls.into_iter().find(|info| info.id == VF).expect("the V/F curve is listed")
    }

    /// What the curve is called now, as a client works it out from what
    /// it is shown.
    fn name(&self) -> Option<VfShape> {
        let info = self.control();
        info.vf_curve.unwrap().name(info.step.unwrap())
    }

    fn state(&self) -> gt_core::TuningState {
        self.engine.tuning_state(&id())
    }

    fn journal(&self) -> Journal {
        store::load_journal(&self.dir, &test_trust()).unwrap()
    }

    fn entry(&self) -> JournalEntry {
        self.journal().entry(&id()).cloned().expect("an entry")
    }

    fn save(&self, name: &str, values: TuningValues) -> Result<gt_core::Profile, ProfileError> {
        let draft =
            ProfileDraft { id: None, name: name.into(), gpu: Some(id()), values, apply_at_start: false };
        self.engine.put_profile(&draft)
    }

    fn profile_state(&self, profile: &str) -> (ProfileState, Option<String>) {
        let found = self.engine.profiles().into_iter().find(|listed| listed.id == profile).unwrap();
        (found.state, found.state_detail)
    }

    fn restarted(self) -> CurveRig {
        let CurveRig { dir, controls, curve, engine } = self;
        drop(engine);
        CurveRig { engine: engine_in(&dir, &controls, &curve), dir, controls, curve }
    }

    /// The newest incident's detail, once recovery closed the one entry.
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

    /// The GPU's own curve moves as it did between two days on the laptop:
    /// some points a step lower, the top of the curve a step higher. The
    /// offsets are left as they are.
    fn move_own_curve(&self) {
        for index in [5, 8, 11, 14, 20] {
            self.curve.shift_own(index, -15_000);
        }
        for index in 100..127 {
            self.curve.shift_own(index, 15_000);
        }
    }

    fn finish(self) {
        drop(self.engine);
        std::fs::remove_dir_all(&self.dir).unwrap();
    }
}

#[test]
fn the_curve_is_shown_after_the_temperature_limit_with_its_step_and_every_point_and_starts_unverified() {
    let rig = rig("vf-shown");
    let ids: Vec<ControlId> = rig.engine.controls(&id()).unwrap().iter().map(|i| i.id).collect();
    assert_eq!(ids[..2], [ControlId::GpuTempLimit, VF], "in the order they are written in");
    let info = rig.control();
    assert_eq!(info.state, CapabilityState::Unverified);
    assert_eq!(info.note.as_deref(), Some(UNVERIFIED_NOTE));
    // The curve's step, and -1000 to +1000 MHz brought inward to it.
    assert_eq!((info.min, info.max, info.step), (Some(-990_000), Some(990_000), Some(STEP)));
    assert_eq!((info.current, info.applied, info.unit), (None, None, gt_core::ControlUnit::Kilohertz));
    let shown = info.vf_curve.expect("the curve");
    assert_eq!(shown.points.len(), 127);
    assert_eq!((shown.offsets, shown.applied), (Some(flat(0)), None));
    assert_eq!(shown.graphics_clock_offset_khz, Some(0));
    assert!(rig.curve.writes().is_empty(), "looking wrote nothing");
    rig.finish();
}

#[test]
fn a_curve_that_fails_validation_never_reaches_the_write() {
    let rig = rig("vf-refused");
    let refused = |values: TuningValues, text: &str| {
        let error = rig.apply(values).unwrap_err();
        assert!(matches!(error, TuningError::OutOfRange(_)), "{error:?}");
        assert_eq!(error.to_string(), text);
    };
    refused(
        vf(flat(50_000)),
        "the V/F curve moves in steps of 15 MHz on this GPU: the offset of point 1 (460 mV), +50 \
         MHz, is not one (the nearest are +45 MHz and +60 MHz)",
    );
    refused(
        vf(flat(1_005_000)),
        "the offset of point 1 (460 mV), +1005 MHz, is outside the -990 MHz to +990 MHz this GPU \
         allows for the V/F curve",
    );
    // A curve that leaves out point 126.
    let short = VfOffsets::new(&flat(0).points()[..125]).unwrap();
    refused(
        vf(short),
        "a V/F curve names every point of this GPU's curve that can be changed, once each and in \
         order (126 points, 1 to 126); this one names 125 points",
    );
    // A curve whose frequency falls as the voltage rises.
    let falling = VfOffsets::new(&{
        let mut points = flat(0).points().to_vec();
        points[1].offset_khz = -105_000;
        points
    })
    .unwrap();
    refused(
        vf(falling),
        "the V/F curve may not fall: point 2 (470 mV) would run at 135 MHz, below the 225 MHz of \
         point 1 (460 mV)",
    );
    // A shape off the step, under the curve, or whose flat part the range
    // refuses.
    refused(
        vf_shape(50_000, None),
        "the V/F curve moves in steps of 15 MHz on this GPU: the offset of point 1 (460 mV), +50 \
         MHz, is not one (the nearest are +45 MHz and +60 MHz)",
    );
    refused(
        vf_shape(45_000, Some(300_000)),
        "the V/F curve cannot be set to offset +45 MHz, voltage limit 300 mV: no point of the V/F \
         curve that can be changed is at or under 300 mV: the lowest is at 460 mV",
    );
    let error = rig.apply(vf_shape(0, Some(900_000))).unwrap_err();
    assert!(matches!(error, TuningError::OutOfRange(_)), "{error:?}");
    assert!(error.to_string().ends_with("is outside the -990 MHz to +990 MHz this GPU allows for the V/F curve"), "{error}");
    // Both points and a shape in one request.
    let both = TuningValues {
        vf_curve: Some(VfSetting::made(flat(45_000), shape(45_000, None))),
        ..TuningValues::default()
    };
    refused(
        both,
        "a V/F curve is asked for either as points or as a shape, and this one names both; send one \
         of them",
    );
    assert!(rig.curve.writes().is_empty());
    assert!(rig.journal().entries.is_empty());
    assert_eq!(rig.state().status, TuningStatus::None);
    rig.finish();
}

#[test]
fn a_gpu_whose_curve_has_no_range_or_no_set_call_refuses_it_with_the_reason() {
    let rig = rig_over("vf-read-only", FakeCurve::laptop().read_only());
    assert_eq!(rig.control().state, CapabilityState::ReadOnly);
    let error = rig.apply(vf(flat(45_000))).unwrap_err();
    assert!(error.to_string().ends_with("this graphics driver offers no way to set the V/F curve"), "{error}");
    assert!(rig.curve.writes().is_empty());
    rig.finish();

    let rig = rig_over("vf-no-range", FakeCurve::laptop().without_range());
    assert_eq!(rig.control().state, CapabilityState::ReadOnly);
    let error = rig.apply(vf(flat(45_000))).unwrap_err();
    assert!(matches!(error, TuningError::NotAvailable(_)), "{error:?}");
    assert!(
        error.to_string().ends_with("this app does not write a clock without a range"),
        "{error}"
    );
    assert!(rig.curve.writes().is_empty());
    rig.finish();

    // A range that holds no step but 0 once brought inward.
    let rig = rig_over("vf-no-step", FakeCurve::laptop().with_range(-10_000, 10_000));
    let info = rig.control();
    assert_eq!(info.state, CapabilityState::ReadOnly);
    assert!(info.note.as_deref().unwrap().ends_with("holds no step but 0, so there is nothing to change"));
    let error = rig.apply(vf(flat(0))).unwrap_err();
    assert!(matches!(error, TuningError::NotAvailable(_)), "{error:?}");
    assert!(rig.curve.writes().is_empty());
    rig.finish();
}

#[test]
fn a_curve_the_driver_takes_is_journaled_first_written_read_back_confirmed_and_put_back() {
    let rig = rig("vf-takes");
    let applied = rig.apply(vf(flat(45_000))).unwrap();
    assert_eq!(rig.curve.writes(), [flat(45_000)]);
    assert_eq!(rig.curve.offsets(), flat(45_000));
    assert_eq!(applied.first_confirmed, [VF]);
    assert!(applied.notes.is_empty(), "an exact read-back says nothing");
    let entry = rig.entry();
    assert_eq!(entry.phase, Phase::Applied);
    assert_eq!((entry.applied, entry.before), (vf(flat(45_000)), vf(flat(0))));
    assert_eq!(entry.vf_shape_asked, None);
    let info = rig.control();
    assert_eq!(info.state, CapabilityState::Available);
    let shown = info.vf_curve.unwrap();
    assert_eq!((shown.offsets, shown.applied), (Some(flat(45_000)), Some(flat(45_000).into())));
    // A revert puts back the offsets read before the apply.
    let reverted = rig.engine.revert(&id()).unwrap();
    assert_eq!(reverted.restored, vf(flat(0)));
    assert_eq!(rig.curve.writes()[1..], [flat(0)]);
    assert_eq!(rig.curve.offsets(), flat(0));
    assert!(rig.journal().entries.is_empty());
    rig.finish();
}

#[test]
fn offsets_another_program_set_are_recorded_and_put_back_as_they_were() {
    let rig = rig("vf-before");
    rig.curve.change(40, 30_000);
    let before = rig.curve.offsets();
    rig.apply(vf(flat(45_000))).unwrap();
    assert_eq!(rig.entry().before.vf_curve, Some(before.into()));
    rig.engine.revert(&id()).unwrap();
    assert_eq!(rig.curve.offsets(), before, "back to what was there, not to the GPU's own");
    rig.finish();
}

#[test]
fn a_put_back_restores_offsets_off_the_step_and_between_the_inward_range_and_the_drivers() {
    // Another program left +10 MHz at every point: the driver keeps it, and
    // the frequencies it reports are those of 0. It is shown as it is.
    let rig = rig("vf-off-step");
    for index in 1..127 {
        rig.curve.change(index, 10_000);
    }
    let info = rig.control();
    let shown = info.vf_curve.unwrap();
    assert_eq!(shown.offsets, Some(flat(10_000)));
    assert_eq!(shown.points[60].offset_khz, Some(10_000));
    assert_eq!(rig.name(), Some(VfShape::Offset { offset_khz: 10_000 }));
    rig.apply(vf(flat(45_000))).unwrap();
    assert_eq!(rig.entry().before, vf(flat(10_000)));
    let reverted = rig.engine.revert(&id()).unwrap();
    assert_eq!(reverted.restored, vf(flat(10_000)));
    assert_eq!(rig.curve.offsets(), flat(10_000), "put back as it was read, off the step");
    assert!(rig.journal().entries.is_empty());
    rig.finish();

    // +995 MHz lies inside the driver's -1000 to +1000 MHz and outside the
    // -990 to +990 MHz an apply may ask: a put-back writes it all the same.
    let wide = self::rig("vf-outside-inward");
    for index in 1..127 {
        wide.curve.change(index, 995_000);
    }
    wide.apply(vf(flat(0))).unwrap();
    wide.engine.revert(&id()).unwrap();
    assert_eq!(wide.curve.offsets(), flat(995_000));
    assert_eq!(wide.curve.writes(), [flat(0), flat(995_000)]);
    // An apply may not ask for it.
    let error = wide.apply(vf(flat(995_000))).unwrap_err();
    assert!(matches!(error, TuningError::OutOfRange(_)), "{error:?}");
    wide.finish();
}

#[test]
fn a_curve_already_in_place_is_written_and_confirms_nothing() {
    let rig = rig("vf-same");
    let same = rig.apply(vf(flat(0))).unwrap();
    assert_eq!(rig.curve.writes(), [flat(0)]);
    assert_eq!(same.state.status, TuningStatus::Applied);
    assert!(same.first_confirmed.is_empty());
    assert_eq!(rig.control().state, CapabilityState::Unverified);
    // The GPU's own curve asked as a shape is the same offsets: nothing
    // changes, so nothing is confirmed.
    let own = rig.apply(vf_shape(0, None)).unwrap();
    assert!(own.first_confirmed.is_empty());
    assert_eq!(rig.curve.writes(), [flat(0), flat(0)]);
    // The first write that changes an offset is the control's test.
    let changed = rig.apply(vf(up_to(10, 15_000))).unwrap();
    assert_eq!(changed.first_confirmed, [VF]);
    assert_eq!(rig.control().state, CapabilityState::Available);
    rig.finish();
}

#[test]
fn a_shape_is_made_into_offsets_at_the_apply_and_named_by_itself_while_they_stay() {
    let rig = rig("vf-shape");
    let made = limit_shape(&rig.curve.curve(), 45_000, LIMIT_TAKEN).unwrap();
    let applied = rig.apply(vf_shape(45_000, Some(LIMIT_ASKED))).unwrap();
    assert_eq!(applied.first_confirmed, [VF]);
    // The offsets made from the curve read for the apply are what is
    // written and read back.
    assert_eq!(rig.curve.writes(), [made]);
    assert_eq!(rig.curve.offsets(), made);
    // What is applied: those offsets, with the shape, its limit at the
    // voltage of the point it was taken at. Before: points.
    let written = VfSetting::made(made, shape(45_000, Some(LIMIT_TAKEN)));
    let state = applied.state;
    assert_eq!(state.applied.unwrap().vf_curve, Some(written));
    assert_eq!(state.before.unwrap().vf_curve, Some(flat(0).into()));
    let entry = rig.entry();
    assert_eq!(entry.applied.vf_curve, Some(written));
    assert_eq!(entry.vf_shape_asked, Some(shape(45_000, Some(LIMIT_ASKED))));
    let json = serde_json::to_value(&entry.applied).unwrap();
    assert_eq!(json["vf_curve"]["shape"], serde_json::json!({"offset_khz": 45000, "limit_uv": 1000000}));
    assert_eq!(json["vf_curve"]["points"].as_array().unwrap().len(), 126);
    // Shown with the shape beside the offsets, and named by it.
    let info = rig.control();
    assert_eq!(info.vf_curve.as_ref().unwrap().applied, Some(written));
    assert_eq!(info.vf_curve.as_ref().unwrap().offsets, Some(made));
    assert_eq!(rig.name(), Some(VfShape::Limit { offset_khz: 45_000, limit_uv: LIMIT_TAKEN }));
    // The sentences name it by its shape.
    let reverted = rig.engine.revert(&id()).unwrap();
    assert_eq!(reverted.restored, vf(flat(0)));
    rig.finish();
}

#[test]
fn the_gpus_own_curve_moving_under_an_applied_limit_is_no_change() {
    let rig = rig("vf-moves");
    let profile = rig.save("Undervolt", vf_shape(45_000, Some(LIMIT_ASKED))).unwrap();
    rig.engine.apply_profile(&id(), &profile.id, crate::ApplyLevel::Tune).unwrap();
    let written = rig.curve.offsets();
    assert!(rig.engine.check_applied().is_empty(), "in place");
    // The next day: the GPU's own frequencies moved by a step at 32 points;
    // no offset changed.
    rig.move_own_curve();
    assert_eq!(rig.curve.offsets(), written);
    assert_ne!(
        shape_of(&rig.curve.curve(), &written),
        VfShape::Limit { offset_khz: 45_000, limit_uv: LIMIT_TAKEN },
        "made afresh, the shape would be other offsets"
    );
    // The watch looks: nothing is dropped, nothing is reported.
    assert!(rig.engine.check_applied().is_empty());
    let state = rig.state();
    assert_eq!(state.status, TuningStatus::Applied);
    assert_eq!(state.last_incident, None);
    assert_eq!(state.profile.as_deref(), Some(profile.id.as_str()));
    assert_eq!(rig.profile_state(&profile.id), (ProfileState::OnTrial, None));
    assert_eq!(rig.curve.writes(), [written], "nothing is written");
    // Still named by its shape.
    assert_eq!(rig.name(), Some(VfShape::Limit { offset_khz: 45_000, limit_uv: LIMIT_TAKEN }));
    // An offset that does change is a change: dropped, named by the shape.
    rig.curve.change(30, 0);
    let dropped = rig.engine.check_applied();
    let incident = dropped[0].last_incident.clone().unwrap();
    assert_eq!(incident.kind, IncidentKind::Dropped);
    assert_eq!(
        incident.detail,
        "the V/F curve reads another offset at 1 point, point 30 (750 mV) at 0 MHz in place of +45 \
         MHz where offset +45 MHz, voltage limit 1000 mV was applied: the driver was reset or \
         another program changed it"
    );
    rig.finish();
}

#[test]
fn a_profile_holds_the_shape_kept_and_all_and_makes_its_offsets_afresh_at_each_apply() {
    let rig = rig("vf-profile-shape");
    let asked = vf_shape(45_000, Some(LIMIT_ASKED));
    let profile = rig.save("Undervolt", asked).unwrap();
    assert_eq!(profile.values, asked, "the shape alone, as it was asked");
    rig.engine.apply_profile(&id(), &profile.id, crate::ApplyLevel::Tune).unwrap();
    let first = rig.curve.offsets();
    // Kept: the profile still holds the shape, never the offsets made.
    let (kept, state) = rig.engine.keep(&id()).unwrap();
    assert_eq!(kept.state, ProfileState::Kept);
    assert_eq!(kept.values, asked);
    assert_eq!(state.profile.as_deref(), Some(profile.id.as_str()), "the profile is what is applied");
    rig.engine.revert(&id()).unwrap();
    // Another day: the GPU's own curve moved. Applied again, the shape
    // makes other offsets, with a flat top on the curve read then.
    rig.move_own_curve();
    rig.engine.apply_profile(&id(), &profile.id, crate::ApplyLevel::Tune).unwrap();
    let second = rig.curve.offsets();
    assert_ne!(second, first);
    assert_eq!(
        shape_of(&rig.curve.curve(), &second),
        VfShape::Limit { offset_khz: 45_000, limit_uv: LIMIT_TAKEN }
    );
    assert_eq!(rig.curve.writes(), [first, flat(0), second]);
    let listed = rig.engine.profiles().into_iter().find(|p| p.id == profile.id).unwrap();
    assert_eq!((listed.values, listed.state), (asked, ProfileState::Kept));
    // Keep works on it: the applied record carries the profile's shape.
    assert!(rig.engine.keep(&id()).is_ok());
    // A profile of points keeps its points, and the rule against falling.
    let points = rig.save("Points", vf(up_to(80, 30_000))).unwrap();
    assert_eq!(points.values, vf(up_to(80, 30_000)));
    // Both in a draft are refused.
    let both = TuningValues {
        vf_curve: Some(VfSetting::made(flat(45_000), shape(45_000, None))),
        ..TuningValues::default()
    };
    let error = rig.save("Both", both).unwrap_err();
    assert!(matches!(error, ProfileError::OutOfRange(_)), "{error:?}");
    rig.finish();
}

#[test]
fn a_driver_that_refuses_the_set_leaves_nothing_applied() {
    let rig = rig_over("vf-refuses", FakeCurve::laptop().with_driver(CurveDriver::Refuses));
    let error = rig.apply(vf(flat(45_000))).unwrap_err();
    assert!(matches!(error, TuningError::Backend(_)), "{error:?}");
    let detail = rig.state().last_incident.expect("an incident").detail;
    assert!(
        detail.starts_with(
            "the V/F curve could not be set to offset +45 MHz: the driver did not accept the \
             write (NVAPI failed with vendor status -5)"
        ),
        "{detail}"
    );
    // The curve reads as it was: nothing to put back.
    assert_eq!(rig.curve.writes(), [flat(45_000)]);
    assert_eq!(rig.curve.offsets(), flat(0));
    assert_eq!(rig.state().status, TuningStatus::None);
    assert!(rig.journal().entries.is_empty());
    assert_eq!(rig.control().state, CapabilityState::ReadOnly, "read-only for this run");
    rig.finish();
}

#[test]
fn an_offset_off_the_step_never_reaches_a_driver_that_rounds_and_one_on_it_is_taken() {
    let rig = rig_over("vf-rounds", FakeCurve::laptop().with_driver(CurveDriver::RoundsTo15));
    let error = rig.apply(vf(flat(50_000))).unwrap_err();
    assert!(matches!(error, TuningError::OutOfRange(_)), "{error:?}");
    assert!(rig.curve.writes().is_empty());
    // Offsets on its grid are taken as they are.
    rig.apply(vf(flat(45_000))).unwrap();
    assert_eq!(rig.curve.offsets(), flat(45_000));
    rig.finish();
}

#[test]
fn a_driver_that_ignores_the_set_fails_the_read_back_and_nothing_stays_applied() {
    let rig = rig_over("vf-ignores", FakeCurve::laptop().with_driver(CurveDriver::Ignores));
    let error = rig.apply(vf(flat(45_000))).unwrap_err();
    assert!(matches!(error, TuningError::ReadbackMismatch(_)), "{error:?}");
    assert_eq!(
        error.to_string(),
        "the V/F curve was written as offset +45 MHz but reads back as other offsets at 126 \
         points, the first point 1 (460 mV) at 0 MHz in place of +45 MHz; it was put back and \
         nothing stays applied"
    );
    // Nothing moved, so nothing is written back.
    assert_eq!(rig.curve.writes(), [flat(45_000)]);
    assert_eq!(rig.state().status, TuningStatus::None);
    assert!(rig.journal().entries.is_empty());
    assert_eq!(rig.control().state, CapabilityState::ReadOnly, "read-only for this run");
    rig.finish();
}

#[test]
fn a_driver_that_changes_a_point_it_was_not_asked_to_fails_the_read_back_and_is_put_back() {
    let rig = rig_over("vf-strays", FakeCurve::laptop().with_driver(CurveDriver::ChangesAnother));
    // Points 61 to 126 move; point 1, asked to stay at 0, reads +15 MHz.
    let upper = from(61, 45_000);
    let error = rig.apply(vf(upper)).unwrap_err();
    assert!(matches!(error, TuningError::ReadbackMismatch(_)), "{error:?}");
    assert_eq!(
        error.to_string(),
        "the V/F curve was written as a curve changed at 66 points but reads back as another \
         offset at 1 point, point 1 (460 mV) at +15 MHz in place of 0 MHz; it was put back and \
         nothing stays applied"
    );
    assert_eq!(rig.curve.writes(), [upper, flat(0)]);
    assert_eq!(rig.curve.offsets(), flat(0), "every point, the stray one included, is back");
    rig.finish();
}

#[test]
fn a_later_control_that_fails_puts_the_curve_back() {
    let rig = rig("vf-later-failure");
    rig.controls.power_limit().fail_next_writes(1, GpuError::vendor_call("NVAPI", -5));
    let both = TuningValues { power_limit_mw: Some(100_000), ..vf_shape(45_000, Some(LIMIT_ASKED)) };
    assert!(rig.apply(both).is_err());
    // Written before the power limit, and put back after it failed.
    let made = limit_shape(&rig.curve.curve(), 45_000, LIMIT_TAKEN).unwrap();
    assert_eq!(rig.curve.writes(), [made, flat(0)]);
    assert_eq!(rig.curve.offsets(), flat(0));
    assert_eq!(rig.controls.power_limit().current(), Some(175_000));
    assert!(rig.journal().entries.is_empty());
    rig.finish();
}

#[test]
fn a_curve_found_changed_is_dropped_with_what_it_reads_and_nothing_is_written() {
    let rig = rig("vf-dropped");
    let profile = rig.save("Fast", vf(flat(45_000))).unwrap();
    rig.engine.apply_profile(&id(), &profile.id, crate::ApplyLevel::Tune).unwrap();
    assert!(rig.engine.check_applied().is_empty(), "still in place");
    rig.curve.change(30, 0);
    let dropped = rig.engine.check_applied();
    let incident = dropped[0].last_incident.clone().unwrap();
    assert_eq!(incident.kind, IncidentKind::Dropped);
    assert_eq!(
        incident.detail,
        "the V/F curve reads another offset at 1 point, point 30 (750 mV) at 0 MHz in \
         place of +45 MHz where offset +45 MHz was applied: the driver was reset or another \
         program changed it"
    );
    assert_eq!(rig.curve.writes(), [flat(45_000)], "nothing is written");
    assert_eq!(rig.profile_state(&profile.id), (ProfileState::Failed, Some(DROPPED_ON_TRIAL.to_owned())));
    rig.finish();
}

/// A run that set the curve to `values` and ended without putting it back;
/// the rig that comes back is the next run, before recovery.
fn after_a_crash_with(name: &str, values: TuningValues) -> CurveRig {
    let first = rig(name);
    first.apply(values).unwrap();
    first.restarted()
}

/// A run that set the curve to +45 MHz and ended without putting it back.
fn after_a_crash(name: &str) -> CurveRig {
    after_a_crash_with(name, vf(flat(45_000)))
}

#[test]
fn a_curve_still_applied_at_start_is_put_back() {
    let rig = after_a_crash("vf-recover-still");
    let detail = rig.recover_closed(IncidentKind::RevertedAtStart);
    assert_eq!(
        detail,
        "the V/F curve set to offset +45 MHz was still applied when the service started, with \
         nobody watching it; it was put back to the GPU's own curve"
    );
    assert_eq!(rig.curve.writes()[1..], [flat(0)]);
    assert_eq!(rig.curve.offsets(), flat(0));
    rig.finish();
}

#[test]
fn a_limit_still_applied_at_start_is_found_by_its_offsets_though_the_curve_moved_and_named_by_its_shape() {
    let rig = after_a_crash_with("vf-recover-shape", vf_shape(45_000, Some(LIMIT_ASKED)));
    // The journal the restarted service reads holds the offsets and the
    // shape.
    let entry = rig.entry();
    assert_eq!(entry.applied.vf_curve.unwrap().shape(), Some(shape(45_000, Some(LIMIT_TAKEN))));
    assert_eq!(entry.applied.vf_curve.unwrap().offsets(), Some(rig.curve.offsets()));
    // Shown, before recovery, with its name.
    assert_eq!(rig.name(), Some(VfShape::Limit { offset_khz: 45_000, limit_uv: LIMIT_TAKEN }));
    rig.move_own_curve();
    let detail = rig.recover_closed(IncidentKind::RevertedAtStart);
    assert_eq!(
        detail,
        "the V/F curve set to offset +45 MHz, voltage limit 1000 mV was still applied when the \
         service started, with nobody watching it; it was put back to the GPU's own curve"
    );
    assert_eq!(rig.curve.offsets(), flat(0));
    rig.finish();
}

#[test]
fn a_journal_the_build_before_wrote_still_loads() {
    // Points only, and no shape asked.
    let points: Vec<String> =
        (1..127).map(|index| format!(r#"{{"index":{index},"offset_khz":15000}}"#)).collect();
    let curve = format!(r#"{{"points":[{}]}}"#, points.join(","));
    let zeros: Vec<String> =
        (1..127).map(|index| format!(r#"{{"index":{index},"offset_khz":0}}"#)).collect();
    let before = format!(r#"{{"points":[{}]}}"#, zeros.join(","));
    let text = format!(
        r#"{{"version":1,"entries":[{{"gpu":"g0","pci":null,"phase":"applied","applied":{{"vf_curve":{curve}}},"before":{{"vf_curve":{before}}},"applied_at_unix_s":1765000000,"source":"manual","boot_session":null}}],"incidents":[]}}"#
    );
    let journal: Journal = serde_json::from_str(&text).unwrap();
    let entry = &journal.entries[0];
    assert_eq!(entry.applied, vf(flat(15_000)));
    assert_eq!(entry.before, vf(flat(0)));
    assert_eq!(entry.vf_shape_asked, None);
    // Written again, it reads the same, and names no shape.
    let again = serde_json::to_string(&journal).unwrap();
    assert!(!again.contains("shape"), "{again}");
    assert_eq!(serde_json::from_str::<Journal>(&again).unwrap(), journal);
}

#[test]
fn a_curve_back_at_its_own_offsets_at_start_closes_the_entry_as_lost() {
    let rig = after_a_crash("vf-recover-lost");
    rig.curve.reset();
    let detail = rig.recover_closed(IncidentKind::Lost);
    assert!(
        detail.starts_with("the V/F curve set to offset +45 MHz, applied earlier, is gone ("),
        "{detail}"
    );
    assert!(
        detail.ends_with(
            "): Windows or the driver restarted; the journal entry was closed as lost and nothing \
             was written"
        ),
        "{detail}"
    );
    assert_eq!(rig.curve.writes().len(), 1, "nothing was written");
    rig.finish();
}

#[test]
fn a_curve_at_other_offsets_at_start_is_left_alone() {
    let rig = after_a_crash("vf-recover-other");
    rig.curve.change(30, 105_000);
    let detail = rig.recover_closed(IncidentKind::UnresolvedAtStart);
    assert!(
        detail.starts_with("the V/F curve set to offset +45 MHz, applied earlier, could not be accounted for at start: "),
        "{detail}"
    );
    assert!(detail.ends_with("nothing was written and the journal entry was closed"), "{detail}");
    assert_eq!(rig.curve.writes().len(), 1, "nothing was written");
    assert_eq!(rig.curve.offsets().points()[29].offset_khz, 105_000);
    rig.finish();
}

#[test]
fn a_profile_holds_the_curve_on_trial_and_kept_and_is_never_applied_at_start() {
    let rig = rig("vf-profile");
    let fast = rig.save("Fast", vf(up_to(80, 30_000))).unwrap();
    assert_eq!(fast.values, vf(up_to(80, 30_000)));
    assert_eq!((fast.state, fast.can_apply_at_start), (ProfileState::Untested, false));
    // Checked the way an apply checks it.
    let error = rig.save("Bad", vf(flat(1_500_000))).unwrap_err();
    assert!(matches!(error, ProfileError::OutOfRange(_)), "{error:?}");
    let error = rig.save("Off the step", vf(flat(50_000))).unwrap_err();
    assert!(matches!(error, ProfileError::OutOfRange(_)), "{error:?}");
    assert!(rig.curve.writes().is_empty());
    // On trial, then kept.
    let applied = rig.engine.apply_profile(&id(), &fast.id, crate::ApplyLevel::Tune).unwrap();
    assert_eq!(applied.state.source, Some(TuningSource::Profile));
    assert_eq!(rig.curve.writes(), [up_to(80, 30_000)]);
    assert_eq!(rig.profile_state(&fast.id), (ProfileState::OnTrial, None));
    let (kept, _) = rig.engine.keep(&id()).unwrap();
    assert_eq!(kept.state, ProfileState::Kept);
    // Even kept, it may not be marked to apply at start; nor may a shape.
    for values in [kept.values, vf_shape(45_000, None)] {
        let marked = ProfileDraft {
            id: Some(kept.id.clone()),
            name: kept.name.clone(),
            gpu: None,
            values,
            apply_at_start: true,
        };
        let error = rig.engine.put_profile(&marked).unwrap_err();
        assert!(matches!(error, ProfileError::Invalid(_)), "{error:?}");
        assert_eq!(
            error.to_string(),
            "this profile cannot be applied when the service starts: only values that cannot make \
             the GPU unstable, such as a lower temperature limit, are applied at start"
        );
    }
    rig.finish();
}
