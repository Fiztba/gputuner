//! The three current limits through the engine, on fake controls that live
//! in memory: what clients are shown, the factory maximum from each source,
//! which values are accepted, apply, read-back and revert, and all six
//! values that hold one number in one request. No hardware is touched.

use gt_core::{ControlId, ControlUnit, ExternalModification, TuningStatus, TuningValues};

use super::tests::{gpu, temp_dir, test_trust};
use super::tests_power::{power_rig_over, BUDGET, LIMIT, TEMP};
use super::tests_tuning::{id, start_in};
use super::*;
use crate::baseline_store::BaselineStore;
use crate::testing::{
    fake_current_map, identity, Fake, FakeCeiling, FakeControls, FakeLimit, NO_MEMORY_RAIL_POLICY,
};
use crate::tuning::store::JOURNAL_FILE;
use crate::tuning::{TuningError, UNVERIFIED_NOTE};

pub(super) const CORE: ControlId = ControlId::CoreRailCurrentLimit;
pub(super) const INPUT: ControlId = ControlId::InputCurrentLimit;
pub(super) const MEMORY: ControlId = ControlId::MemoryRailCurrentLimit;

/// A set of values that names the current limits given, in milliamperes.
pub(super) fn amps(core: Option<u32>, input: Option<u32>, memory: Option<u32>) -> TuningValues {
    TuningValues {
        core_rail_current_limit_ma: core,
        input_current_limit_ma: input,
        memory_rail_current_limit_ma: memory,
        ..TuningValues::default()
    }
}

/// One current limit.
pub(super) fn one(id: ControlId, ma: i64) -> TuningValues {
    TuningValues::default().with(id, ma).expect("a current limit")
}

/// The laptop's controls with its current limits, and a memory rail
/// current limit of 30 A (default and maximum alike) beside them, which
/// the laptop does not have.
pub(super) fn with_memory_rail() -> FakeControls {
    FakeControls::laptop_with_currents().with(FakeLimit::current_limit(MEMORY, 1_000, 30_000, 30_000, 30_000))
}

#[test]
fn the_current_limits_are_listed_in_order_with_their_ranges_and_start_unverified() {
    let rig = power_rig_over("current-controls", FakeControls::laptop_with_currents());
    let controls = rig.engine.controls(&id()).unwrap();
    let ids: Vec<ControlId> = controls.iter().map(|info| info.id).collect();
    assert_eq!(ids, [TEMP, LIMIT, CORE, INPUT, MEMORY, BUDGET], "in the order they are written in");
    assert!(rig.engine.baseline(&id()).unwrap().is_trusted());
    // A trusted baseline, no map: the reported maximum, which baselines do
    // not cap for a current limit.
    let core = rig.control(CORE);
    assert_eq!((core.min, core.max, core.step), (Some(1), Some(189_000), Some(100)));
    assert_eq!((core.current, core.applied, core.unit), (Some(189_000), None, ControlUnit::Milliamperes));
    assert_eq!((core.state, core.note.as_deref()), (CapabilityState::Unverified, Some(UNVERIFIED_NOTE)));
    assert!(!core.reduce_only);
    let input = rig.control(INPUT);
    assert_eq!((input.min, input.max, input.step, input.current), (Some(1_000), Some(12_434), Some(100), Some(12_434)));
    assert_eq!(input.state, CapabilityState::Unverified);
    // The memory rail has no policy here: unavailable with the backend's
    // own sentence, and refused with it.
    let memory = rig.control(MEMORY);
    assert_eq!(memory.state.reason(), Some(NO_MEMORY_RAIL_POLICY));
    assert_eq!((memory.min, memory.max, memory.step, memory.current), (None, None, None, None));
    let refused = rig.apply(one(MEMORY, 20_000)).unwrap_err();
    assert!(matches!(refused, TuningError::NotAvailable(_)), "{refused:?}");
    assert_eq!(
        refused.to_string(),
        format!("the memory rail current limit cannot be changed here: {NO_MEMORY_RAIL_POLICY}")
    );
    // One value that cannot be applied refuses the whole request.
    assert!(rig.apply(amps(Some(188_000), None, Some(20_000))).is_err());
    // The other controls are as they were.
    assert_eq!(rig.control(LIMIT).max, Some(175_000));
    assert_eq!(rig.control(BUDGET).min, Some(175_000));
    assert!(rig.controls.writes().is_empty());
    assert!(!rig.dir.join(JOURNAL_FILE).exists());
    rig.finish();
}

#[test]
fn a_current_value_is_accepted_on_its_grid_or_as_the_gpu_reports_it_and_in_its_range() {
    let rig = power_rig_over("current-values", FakeControls::laptop_with_currents());
    let refused = |values: TuningValues, text: &str| {
        let error = rig.apply(values).unwrap_err();
        assert!(matches!(error, TuningError::OutOfRange(_)), "{error:?}");
        assert_eq!(error.to_string(), text);
    };
    // Off the grid and not reported.
    refused(one(INPUT, 12_050), "12.05 A is not a whole multiple of 0.1 A, the step of the input current limit");
    refused(one(CORE, 187_223), "187.223 A is not a whole multiple of 0.1 A, the step of the core rail current limit");
    // Out of range at both ends.
    refused(one(INPUT, 12_500), "12.5 A is outside the 1.0 A to 12.434 A this GPU allows for the input current limit");
    refused(one(INPUT, 900), "0.9 A is outside the 1.0 A to 12.434 A this GPU allows for the input current limit");
    refused(one(CORE, 189_100), "189.1 A is outside the 0.001 A to 189.0 A this GPU allows for the core rail current limit");
    refused(one(CORE, 0), "0.0 A is outside the 0.001 A to 189.0 A this GPU allows for the core rail current limit");
    // The first refusal is the answer, and nothing is written for any.
    refused(amps(Some(188_000), Some(12_050), None), "12.05 A is not a whole multiple of 0.1 A, the step of the input current limit");
    assert!(rig.controls.writes().is_empty());
    assert!(!rig.dir.join(JOURNAL_FILE).exists());

    // On the grid.
    rig.apply(one(INPUT, 12_000)).unwrap();
    assert_eq!(rig.written(), [(INPUT, 12_000)]);
    // Off the grid, as the hardware reports it: its maximum.
    rig.apply(one(INPUT, 12_434)).unwrap();
    assert_eq!(rig.written(), [(INPUT, 12_434)]);
    // And the core rail's minimum, which is off the grid too.
    rig.apply(one(CORE, 1)).unwrap();
    assert_eq!(rig.written(), [(CORE, 1)]);
    rig.engine.revert(&id()).unwrap();
    assert_eq!(rig.written(), [(CORE, 189_000)], "the input current limit already holds its value");

    // A control the backend cannot write.
    rig.controls.current_limit(INPUT).set_writable(false);
    let error = rig.apply(one(INPUT, 12_000)).unwrap_err();
    assert!(matches!(error, TuningError::NotAvailable(_)), "{error:?}");
    assert_eq!(
        error.to_string(),
        "the input current limit cannot be changed here: this build has no way to set it on this machine"
    );
    assert_eq!(rig.control(INPUT).state, CapabilityState::ReadOnly);
    assert!(rig.written().is_empty());
    rig.finish();
}

#[test]
fn a_current_limit_is_applied_read_back_confirmed_and_reverted() {
    let rig = power_rig_over("current-apply", FakeControls::laptop_with_currents());
    let applied = rig.apply(one(CORE, 188_000)).unwrap();
    assert_eq!(rig.written(), [(CORE, 188_000)]);
    assert_eq!(applied.first_confirmed, [CORE]);
    let state = &applied.state;
    assert_eq!(state.status, TuningStatus::Applied);
    assert_eq!((state.applied, state.before), (Some(one(CORE, 188_000)), Some(one(CORE, 189_000))));
    let entry = rig.journal().entry(&id()).cloned().expect("an entry");
    assert_eq!((entry.applied, entry.before), (one(CORE, 188_000), one(CORE, 189_000)));
    let model = identity("g0", 0x10de, "1.0");
    let confirmed = rig.confirmed();
    assert!(confirmed.holds(model.pci.as_ref(), model.driver.branch.as_deref(), CORE));
    assert!(!confirmed.holds(model.pci.as_ref(), model.driver.branch.as_deref(), INPUT));
    let core = rig.control(CORE);
    assert_eq!((core.state, core.note), (CapabilityState::Available, None));
    assert_eq!((core.current, core.applied, core.max), (Some(188_000), Some(188_000), Some(189_000)));
    assert_eq!(rig.control(INPUT).state, CapabilityState::Unverified, "it was not written");

    // On top of it, the input current limit; the first "before" is kept.
    let on_top = rig.apply(amps(Some(187_500), Some(12_000), None)).unwrap();
    assert_eq!(rig.written(), [(CORE, 187_500), (INPUT, 12_000)]);
    assert_eq!(on_top.first_confirmed, [INPUT]);
    assert_eq!(on_top.state.before, Some(amps(Some(189_000), Some(12_434), None)));
    // Put back in the same order.
    let reverted = rig.engine.revert(&id()).unwrap();
    assert_eq!(reverted.restored, amps(Some(189_000), Some(12_434), None));
    assert_eq!(rig.written(), [(CORE, 189_000), (INPUT, 12_434)]);
    assert_eq!(rig.state().status, TuningStatus::None);
    rig.finish();
}

#[test]
fn a_current_limit_that_reads_back_differently_is_put_back_and_said_with_both_numbers_in_amperes() {
    let rig = power_rig_over("current-mismatch", FakeControls::laptop_with_currents());
    rig.controls.current_limit(CORE).next_write_lands_on(187_900);
    let error = rig.apply(one(CORE, 188_000)).unwrap_err();
    assert!(matches!(error, TuningError::ReadbackMismatch(_)), "{error:?}");
    let text = "the core rail current limit was written as 188.0 A but reads back as 187.9 A; it was \
                put back and nothing stays applied";
    assert_eq!(error.to_string(), text);
    assert_eq!(rig.written(), [(CORE, 188_000), (CORE, 189_000)], "written back");
    assert_eq!(rig.controls.current_limit(CORE).current(), Some(189_000));
    let state = rig.state();
    assert_eq!(state.status, TuningStatus::None);
    let incident = state.last_incident.expect("the failure is recorded");
    assert_eq!((incident.kind, incident.detail.as_str()), (gt_core::IncidentKind::ApplyFailed, text));
    assert!(rig.journal().entries.is_empty());
    assert!(rig.confirmed().writes.is_empty());
    // Read-only for the rest of this run, and said why.
    let core = rig.control(CORE);
    assert_eq!(core.state, CapabilityState::ReadOnly);
    assert!(core.note.unwrap().contains(text));
    let again = rig.apply(one(CORE, 188_000)).unwrap_err();
    assert!(again.to_string().starts_with("the core rail current limit cannot be changed here: "));
    assert!(rig.written().is_empty());
    // The other current limit is not held back by it; a driver that ignores
    // its write is a mismatch too, after the power limit written before it.
    rig.controls.current_limit(INPUT).ignore_next_writes(1);
    let values = TuningValues { power_limit_mw: Some(150_000), ..one(INPUT, 12_000) };
    let error = rig.apply(values).unwrap_err();
    assert!(matches!(error, TuningError::ReadbackMismatch(_)), "{error:?}");
    let message = error.to_string();
    assert!(
        message.starts_with("the input current limit was written as 12.0 A but reads back as 12.434 A"),
        "{message}"
    );
    assert_eq!(rig.written(), [(LIMIT, 150_000), (INPUT, 12_000), (LIMIT, 175_000)]);
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    assert_eq!(rig.control(INPUT).state, CapabilityState::ReadOnly);
    assert_eq!(rig.control(LIMIT).state, CapabilityState::Unverified, "it was not the one that failed");
    // A new run of the service starts with a clean slate.
    let rig = rig.restarted();
    assert_eq!(rig.control(CORE).state, CapabilityState::Unverified);
    rig.finish();
}

#[test]
fn all_six_values_are_applied_and_put_back_in_the_fixed_order() {
    let rig = power_rig_over("current-all-six", with_memory_rail());
    let six = TuningValues {
        gpu_temp_limit_mc: Some(80_000),
        power_limit_mw: Some(100_000),
        platform_envelope_mw: Some(200_000),
        ..amps(Some(188_000), Some(12_000), Some(25_000))
    };
    let before = TuningValues {
        gpu_temp_limit_mc: Some(87_000),
        power_limit_mw: Some(175_000),
        platform_envelope_mw: Some(305_000),
        ..amps(Some(189_000), Some(12_434), Some(30_000))
    };
    assert_eq!(six.controls(), [TEMP, LIMIT, CORE, INPUT, MEMORY, BUDGET]);
    let applied = rig.apply(six).unwrap();
    assert_eq!(
        rig.written(),
        [(TEMP, 80_000), (LIMIT, 100_000), (CORE, 188_000), (INPUT, 12_000), (MEMORY, 25_000), (BUDGET, 200_000)]
    );
    assert_eq!(applied.first_confirmed, [TEMP, LIMIT, CORE, INPUT, MEMORY, BUDGET]);
    assert_eq!((applied.state.applied, applied.state.before), (Some(six), Some(before)));
    let reverted = rig.engine.revert(&id()).unwrap();
    assert_eq!(reverted.restored, before);
    assert_eq!(
        rig.written(),
        [(TEMP, 87_000), (LIMIT, 175_000), (CORE, 189_000), (INPUT, 12_434), (MEMORY, 30_000), (BUDGET, 305_000)]
    );

    // The fifth does not read back: the four before it, and it, are put
    // back in the same order; the budget, after it, was never written.
    rig.controls.current_limit(MEMORY).next_write_lands_on(26_000);
    let error = rig.apply(six).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the memory rail current limit was written as 25.0 A but reads back as 26.0 A; it was put \
         back and nothing stays applied"
    );
    assert_eq!(
        rig.written(),
        [
            (TEMP, 80_000),
            (LIMIT, 100_000),
            (CORE, 188_000),
            (INPUT, 12_000),
            (MEMORY, 25_000),
            (TEMP, 87_000),
            (LIMIT, 175_000),
            (CORE, 189_000),
            (INPUT, 12_434),
            (MEMORY, 30_000),
        ]
    );
    assert_eq!(rig.state().status, TuningStatus::None);
    rig.finish();
}

/// `g0` over `controls`, with a driver key and maps as `ceiling` has them,
/// and on a machine where `modified` is found when the baseline is taken;
/// its data folder is `dir`.
fn engine_over(dir: &Path, controls: &FakeControls, ceiling: Option<&FakeCeiling>, modified: bool) -> Engine {
    let finding = ExternalModification {
        kind: gt_core::ModificationKind::RomOverridePresent,
        description: "an override is present".into(),
        evidence: "romOverride".into(),
    };
    let fake = Fake {
        name: "fake",
        controls: Some(controls.clone()),
        ceiling: ceiling.cloned(),
        modifications: if modified { vec![finding] } else { Vec::new() },
        ..Fake::default()
    };
    let store = BaselineStore::Dir { dir: dir.to_path_buf(), trust: test_trust() };
    start_in(vec![gpu("g0", fake)], store)
}

fn control_of(engine: &Engine, control: ControlId) -> gt_core::ControlInfo {
    let controls = engine.controls(&id()).unwrap();
    controls.into_iter().find(|info| info.id == control).expect("the control is listed")
}

#[test]
fn the_core_rail_factory_maximum_comes_from_the_map_then_a_trusted_baseline() {
    let dir = temp_dir("current-map");
    let ceiling = FakeCeiling::new();
    // The driver reports 200 A as default and maximum, as under an override.
    let controls = FakeControls::laptop_with_currents()
        .with(FakeLimit::current_limit(CORE, 1, 200_000, 200_000, 200_000));
    let engine = engine_over(&dir, &controls, Some(&ceiling), false);
    assert!(engine.baseline(&id()).unwrap().is_trusted());
    // No image: the reported maximum, and the backend is asked for no map.
    assert_eq!(control_of(&engine, CORE).max, Some(200_000));
    assert!(ceiling.handed().is_empty());

    // The image says 189 A for the core rail and 12.434 A for the input.
    let image: Vec<u8> = (0..64).collect();
    ceiling.set_map(&image, Ok(fake_current_map()));
    engine.put_firmware_image(&id(), &image).unwrap();
    let handed = ceiling.handed().len();
    let listed = engine.controls(&id()).unwrap();
    assert_eq!(ceiling.handed().len(), handed + 1, "the map is built once for one look");
    let max = |id: ControlId| listed.iter().find(|info| info.id == id).and_then(|info| info.max);
    assert_eq!((max(CORE), max(INPUT)), (Some(189_000), Some(12_434)));
    // An apply goes by it, and builds it once.
    let refused = engine.apply(&id(), &one(CORE, 195_000), crate::ApplyLevel::Tune).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "195.0 A is outside the 0.001 A to 189.0 A this GPU allows for the core rail current limit"
    );
    assert_eq!(ceiling.handed().len(), handed + 2);
    assert!(controls.writes().is_empty());
    engine.apply(&id(), &one(CORE, 188_000), crate::ApplyLevel::Tune).unwrap();
    assert_eq!(ceiling.handed().len(), handed + 3);
    // Putting back what was there needs no range and no map: 200 A.
    assert_eq!(engine.revert(&id()).unwrap().restored, one(CORE, 200_000));
    assert_eq!(ceiling.handed().len(), handed + 3);
    assert_eq!(controls.writes(), [(CORE, 188_000), (CORE, 200_000)]);
    // A backend that can write none of the controls that use a map is not
    // asked for it.
    for id in [LIMIT, CORE, INPUT] {
        controls.current_limit(id).set_writable(false);
    }
    assert_eq!(control_of(&engine, CORE).state, CapabilityState::ReadOnly);
    assert_eq!(ceiling.handed().len(), handed + 3);
    drop(engine);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn without_a_map_or_a_trusted_baseline_a_current_limit_cannot_be_raised_above_what_was_there() {
    let dir = temp_dir("current-untrusted");
    let controls = FakeControls::laptop_with_currents();
    let engine = engine_over(&dir, &controls, None, true);
    assert!(!engine.baseline(&id()).unwrap().is_trusted());
    // Something lowered the core rail to 180 A: it can only go down from there.
    controls.current_limit(CORE).set_current(180_000);
    assert_eq!(control_of(&engine, CORE).max, Some(180_000));
    let refused = engine.apply(&id(), &one(CORE, 185_000), crate::ApplyLevel::Tune).unwrap_err();
    assert!(matches!(refused, TuningError::OutOfRange(_)), "{refused:?}");
    assert!(controls.writes().is_empty());
    engine.apply(&id(), &one(CORE, 170_000), crate::ApplyLevel::Tune).unwrap();
    // While applied, "before" is what the journal recorded.
    let core = control_of(&engine, CORE);
    assert_eq!((core.current, core.max), (Some(170_000), Some(180_000)));
    engine.apply(&id(), &one(CORE, 180_000), crate::ApplyLevel::Tune).unwrap();
    assert_eq!(engine.revert(&id()).unwrap().restored, one(CORE, 180_000));
    assert_eq!(controls.writes(), [(CORE, 170_000), (CORE, 180_000)], "the revert found it in place");
    drop(engine);
    std::fs::remove_dir_all(&dir).unwrap();
}
