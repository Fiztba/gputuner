//! The three current limits as the engine sees them: their ranges from each
//! source in its order, their step, and their states. Pure, on readings
//! built in memory.

use gt_core::{
    validate_value, BaselineKey, CapabilityState, ControlUnit, ExternalModification, GpuLimits,
    MapPolicy, ModificationKind, ValueError,
};

use super::super::{all, why_not_writable, UNVERIFIED_NOTE};
use super::*;
use crate::baseline_store::values_from_limits;
use crate::testing::{fake_current_map, fake_map, NO_MEMORY_RAIL_POLICY};

const CORE: ControlId = ControlId::CoreRailCurrentLimit;
const INPUT: ControlId = ControlId::InputCurrentLimit;
const MEMORY: ControlId = ControlId::MemoryRailCurrentLimit;

/// What the development laptop's driver reports for its core rail policy:
/// 189 A as default and maximum. The minimum is the test's own.
const CORE_RANGE: (Option<i64>, Option<i64>, Option<i64>) = (Some(1), Some(189_000), Some(189_000));
/// And for its input current policy: 12.434 A.
const INPUT_RANGE: (Option<i64>, Option<i64>, Option<i64>) =
    (Some(1_000), Some(12_434), Some(12_434));

fn reading(id: ControlId, range: (Option<i64>, Option<i64>, Option<i64>), current: Option<i64>) -> ControlReading {
    ControlReading { id, min: range.0, default: range.1, max: range.2, current, writable: true }
}

fn read_of(readings: Vec<ControlReading>) -> Partial<Vec<ControlReading>> {
    Partial::complete(readings)
}

/// A baseline; untrusted when `modified`. It records no current limit:
/// baselines do not.
fn baseline(modified: bool) -> Baseline {
    let finding = ExternalModification {
        kind: ModificationKind::RomOverridePresent,
        description: "an override is present".into(),
        evidence: "romOverride".into(),
    };
    let key = BaselineKey { pci: None, vbios_version: None, driver_version: None };
    let modifications = if modified { vec![finding] } else { Vec::new() };
    Baseline::new(key, values_from_limits(&GpuLimits::default()), modifications, 1)
}

fn confirmed() -> Known<'static> {
    Known { confirmed: true, ..Known::default() }
}

fn limit_for(id: ControlId) -> &'static FactoryLimit {
    FACTORY_LIMITS.iter().copied().find(|limit| limit.id == id).expect("a limit with a factory maximum")
}

fn seen_of(id: ControlId, read: &Partial<Vec<ControlReading>>, known: &Known<'_>, map: Option<&PowerMap>) -> Seen {
    limit_for(id).seen(read, known, map).expect("the backend reported the control")
}

/// The highest value that may be applied, by the control's own rule and as
/// clients are shown it.
fn highest(id: ControlId, read: &Partial<Vec<ControlReading>>, known: &Known<'_>, map: Option<&PowerMap>) -> (i64, Option<i64>) {
    let seen = seen_of(id, read, known, map);
    (seen.own.expect("a range").max, seen.info.max)
}

#[test]
fn the_three_current_limits_are_limits_with_a_factory_maximum_in_tenths_of_an_ampere() {
    let ids: Vec<ControlId> = FACTORY_LIMITS.iter().map(|limit| limit.id).collect();
    assert_eq!(ids, [ControlId::PowerLimit, CORE, INPUT, MEMORY], "in the order they are written in");
    for (id, role) in [
        (CORE, PowerPolicyRole::CoreRail),
        (INPUT, PowerPolicyRole::BoardInputCurrent),
        (MEMORY, PowerPolicyRole::MemoryRail),
    ] {
        let limit = limit_for(id);
        assert_eq!((limit.role, limit.unit), (role, PowerPolicyUnit::Milliampere), "{id}");
        assert_eq!((limit.baseline_max, limit.step), (None, CURRENT_STEP_MA), "{id}");
    }
}

#[test]
fn the_core_rail_current_limit_goes_from_the_reported_minimum_to_the_factory_maximum() {
    let trusted = baseline(false);
    let known = Known { baseline: Some(&trusted), ..confirmed() };
    let read = read_of(vec![reading(CORE, CORE_RANGE, Some(189_000))]);
    let seen = seen_of(CORE, &read, &known, None);
    let info = &seen.info;
    assert_eq!((info.id, info.unit), (CORE, ControlUnit::Milliamperes));
    assert_eq!((info.state.clone(), info.note.clone()), (CapabilityState::Available, None));
    assert_eq!((info.min, info.max, info.step), (Some(1), Some(189_000), Some(100)));
    assert_eq!((info.current, info.applied), (Some(189_000), None));
    assert!(!info.reduce_only);
    let own = seen.own.clone().expect("a range");
    assert_eq!((own.min, own.max, own.step), (1, 189_000, 100));
    assert_eq!(own.reported, [1, 189_000, 189_000], "what the hardware reports is accepted as it is");
    // Never written here: unverified.
    let info = seen_of(CORE, &read, &Known { baseline: Some(&trusted), ..Known::default() }, None).info;
    assert_eq!((info.state, info.note.as_deref()), (CapabilityState::Unverified, Some(UNVERIFIED_NOTE)));
}

#[test]
fn the_core_rail_factory_maximum_comes_from_each_source_in_its_order() {
    // The driver reports 200 A under an override; the map says 189 A.
    let raised = (Some(1), Some(200_000), Some(200_000));
    let read = read_of(vec![reading(CORE, raised, Some(195_000))]);
    let (trusted, untrusted) = (baseline(false), baseline(true));
    let map = fake_map();
    let with_trusted = Known { baseline: Some(&trusted), before: Some(197_000), ..confirmed() };
    // 1. The map: its core rail policy's factory maximum.
    assert_eq!(highest(CORE, &read, &with_trusted, Some(&map)), (189_000, Some(189_000)), "the map");
    // 2. A trusted baseline: the reported maximum, with no cap from the
    //    baseline, which records none for a current limit.
    assert_eq!(highest(CORE, &read, &with_trusted, None), (200_000, Some(200_000)), "the trusted baseline");
    // 3. What was there before this app's first change: the journal's
    //    "before" while applied, and otherwise the value in force.
    let with_untrusted = Known { baseline: Some(&untrusted), before: Some(197_000), ..confirmed() };
    assert_eq!(highest(CORE, &read, &with_untrusted, None).0, 197_000, "what was there before");
    let no_baseline = Known { before: Some(197_000), ..confirmed() };
    assert_eq!(highest(CORE, &read, &no_baseline, None).0, 197_000);
    assert_eq!(highest(CORE, &read, &confirmed(), None).0, 195_000, "the value in force");
    // A trusted baseline with no maximum reported now: the next source.
    let no_max = read_of(vec![reading(CORE, (Some(1), Some(189_000), None), Some(180_000))]);
    let trusted_only = Known { baseline: Some(&trusted), ..confirmed() };
    assert_eq!(highest(CORE, &no_max, &trusted_only, None).0, 180_000);

    // The map decides also where it says more than the driver does.
    let mut generous = fake_map();
    generous.policies[1].max.factory = 192_000;
    assert_eq!(highest(CORE, &read, &with_trusted, Some(&generous)).0, 192_000);
    // A map whose core rail policy is in milliwatts, or that has none, says
    // nothing about this control: the next source decides.
    let mut watts = fake_map();
    watts.policies[1] = MapPolicy { unit: PowerPolicyUnit::Milliwatt, ..watts.policies[1] };
    assert_eq!(highest(CORE, &read, &with_trusted, Some(&watts)).0, 200_000);
    let mut board_only = fake_map();
    board_only.policies.remove(1);
    assert_eq!(highest(CORE, &read, &with_trusted, Some(&board_only)).0, 200_000);
    // The board power policy's maximum is never taken for a current's.
    assert_eq!(highest(CORE, &read, &no_baseline, Some(&board_only)).0, 197_000);
}

#[test]
fn a_core_rail_value_is_checked_on_its_grid_and_in_its_range() {
    // Lowered to 150 A by this app: the range goes back up to the 189 A
    // that was there before.
    let read = read_of(vec![reading(CORE, CORE_RANGE, Some(150_000))]);
    let known = Known { applied: Some(150_000), before: Some(189_000), ..confirmed() };
    let own = seen_of(CORE, &read, &known, None).own.expect("a range");
    let check = |value| validate_value(CORE, value, own.min, own.max, own.step, &own.reported);
    // On the grid.
    for good in [100, 150_000, 188_000, 188_900] {
        assert_eq!(check(good), Ok(()), "{good}");
    }
    // Off the grid, and reported by the hardware: its minimum and maximum.
    assert_eq!(check(1), Ok(()));
    assert_eq!(check(189_000), Ok(()));
    // Off the grid and not reported.
    assert_eq!(check(187_223), Err(ValueError::NotOnStep { control: CORE, value: 187_223, step: 100 }));
    assert_eq!(
        check(187_223).unwrap_err().to_string(),
        "187.223 A is not a whole multiple of 0.1 A, the step of the core rail current limit"
    );
    // Out of range at both ends.
    assert_eq!(
        check(189_100).unwrap_err().to_string(),
        "189.1 A is outside the 0.001 A to 189.0 A this GPU allows for the core rail current limit"
    );
    assert_eq!(
        check(0).unwrap_err().to_string(),
        "0.0 A is outside the 0.001 A to 189.0 A this GPU allows for the core rail current limit"
    );
}

#[test]
fn a_current_limit_that_cannot_be_changed_here_is_read_only_and_says_why() {
    let mut fixed = read_of(vec![reading(CORE, CORE_RANGE, Some(189_000))]);
    fixed.value[0].writable = false;
    let info = seen_of(CORE, &fixed, &confirmed(), Some(&fake_map())).info;
    assert_eq!((info.state.clone(), info.note.as_deref()), (CapabilityState::ReadOnly, Some(NO_WRITE_PATH_NOTE)));
    assert_eq!(why_not_writable(&info).as_deref(), Some(NO_WRITE_PATH_NOTE));
    assert_eq!(info.max, Some(189_000), "the map is not used for a control that cannot be written");
    assert!(!wants_map(&fixed), "and is not asked for");
    // No minimum reported: no range.
    let no_min = read_of(vec![reading(CORE, (None, Some(189_000), Some(189_000)), Some(189_000))]);
    let info = seen_of(CORE, &no_min, &confirmed(), None).info;
    assert_eq!((info.state, info.note.as_deref(), info.step), (CapabilityState::ReadOnly, Some(NO_RANGE_NOTE), None));
    // A minimum above the highest that may be set.
    let high_min = read_of(vec![reading(INPUT, (Some(13_000), Some(12_434), Some(12_434)), Some(12_434))]);
    let info = seen_of(INPUT, &high_min, &confirmed(), None).info;
    assert_eq!(
        info.note.as_deref(),
        Some("the lowest value the driver reports, 13.0 A, is above the highest that may be set here, 12.434 A")
    );
    // A write failed earlier in this run.
    let read = read_of(vec![reading(INPUT, INPUT_RANGE, Some(12_434))]);
    let failed = Known { failed: Some("it reads 12.1 A after the write"), ..confirmed() };
    let info = seen_of(INPUT, &read, &failed, None).info;
    assert_eq!(info.state, CapabilityState::ReadOnly);
    assert!(info.note.unwrap().ends_with("12.1 A after the write"));
}

#[test]
fn a_current_limit_the_machine_does_not_have_is_unavailable_with_the_backends_sentence() {
    let mut read = read_of(vec![reading(CORE, CORE_RANGE, Some(189_000))]);
    read.push_error(MEMORY.as_str(), GpuError::not_supported(NO_MEMORY_RAIL_POLICY));
    let seen = seen_of(MEMORY, &read, &confirmed(), Some(&fake_current_map()));
    assert_eq!(seen.info.state.reason(), Some(NO_MEMORY_RAIL_POLICY), "not \"it could not be read: ...\"");
    assert_eq!(seen.own, None);
    let info = seen.info;
    assert_eq!((info.min, info.max, info.step, info.current), (None, None, None, None));
    assert_eq!(info.unit, ControlUnit::Milliamperes);
    // The core rail is judged on its own.
    assert_eq!(seen_of(CORE, &read, &confirmed(), None).info.state, CapabilityState::Available);
    // A read that failed is said as one.
    let lost: Partial<Vec<ControlReading>> = Partial::failed(INPUT.as_str(), GpuError::vendor_call("NVAPI", -5));
    assert_eq!(
        seen_of(INPUT, &lost, &confirmed(), None).info.state.reason(),
        Some("it could not be read: NVAPI failed with vendor status -5")
    );
    // A reading without its current value: nothing to put back.
    let unread = read_of(vec![reading(CORE, CORE_RANGE, None)]);
    assert!(!wants_map(&unread));
    assert_eq!(
        seen_of(CORE, &unread, &confirmed(), None).info.state.reason(),
        Some("its current value could not be read")
    );
}

#[test]
fn the_input_and_memory_rail_current_limits_take_their_own_policy_from_the_map() {
    let map = fake_current_map();
    let trusted = baseline(false);
    let read = read_of(vec![
        reading(CORE, CORE_RANGE, Some(189_000)),
        // Both reported higher than the image says, as under an override.
        reading(INPUT, (Some(1_000), Some(15_000), Some(15_000)), Some(14_000)),
        reading(MEMORY, (Some(1_000), Some(35_000), Some(35_000)), Some(32_000)),
    ]);
    let known = Known { baseline: Some(&trusted), ..confirmed() };
    assert_eq!(highest(INPUT, &read, &known, Some(&map)), (12_434, Some(12_434)), "the map");
    assert_eq!(highest(MEMORY, &read, &known, Some(&map)), (30_000, Some(30_000)), "the map");
    assert_eq!(highest(INPUT, &read, &known, None).0, 15_000, "the trusted baseline");
    assert_eq!(highest(MEMORY, &read, &known, None).0, 35_000, "the trusted baseline");
    let before = |value| Known { before: Some(value), ..confirmed() };
    assert_eq!(highest(INPUT, &read, &before(14_500), None).0, 14_500, "what was there before");
    assert_eq!(highest(MEMORY, &read, &before(33_000), None).0, 33_000, "what was there before");
    // A map without their policies (the laptop's has none for the memory
    // rail) says nothing about them.
    assert_eq!(highest(INPUT, &read, &known, Some(&fake_map())).0, 15_000);
    assert_eq!(highest(MEMORY, &read, &known, Some(&fake_map())).0, 35_000);
    // Their step and unit.
    for id in [INPUT, MEMORY] {
        let info = seen_of(id, &read, &known, Some(&map)).info;
        assert_eq!((info.unit, info.step, info.min), (ControlUnit::Milliamperes, Some(100), Some(1_000)), "{id}");
    }
    // The input current limit off the grid as the hardware reports it.
    let laptop = read_of(vec![reading(INPUT, INPUT_RANGE, Some(12_434))]);
    let own = seen_of(INPUT, &laptop, &known, None).own.unwrap();
    assert_eq!((own.min, own.max), (1_000, 12_434));
    assert_eq!(validate_value(INPUT, 12_434, own.min, own.max, own.step, &own.reported), Ok(()));
    assert!(validate_value(INPUT, 12_433, own.min, own.max, own.step, &own.reported).is_err());
}

#[test]
fn the_map_is_wanted_for_any_writable_current_limit_and_the_list_keeps_the_fixed_order() {
    for id in [CORE, INPUT, MEMORY] {
        assert!(wants_map(&read_of(vec![reading(id, CORE_RANGE, Some(189_000))])), "{id}");
    }
    let temp = ControlReading {
        id: ControlId::GpuTempLimit,
        min: Some(75_000),
        default: Some(87_000),
        max: Some(87_000),
        current: Some(87_000),
        writable: true,
    };
    let budget = ControlReading {
        id: ControlId::PlatformEnvelope,
        min: Some(175_000),
        default: None,
        max: None,
        current: Some(305_000),
        writable: true,
    };
    let power = reading(ControlId::PowerLimit, (Some(5_000), Some(150_000), Some(175_000)), Some(175_000));
    // Read in any order; listed in the order they are written in.
    let mut read = read_of(vec![
        budget,
        reading(INPUT, INPUT_RANGE, Some(12_434)),
        reading(CORE, CORE_RANGE, Some(189_000)),
        temp,
        power,
    ]);
    read.push_error(MEMORY.as_str(), GpuError::not_supported(NO_MEMORY_RAIL_POLICY));
    let seen = all(&read, None, None, |_| confirmed(), Some(&fake_current_map()));
    let ids: Vec<ControlId> = seen.iter().map(|one| one.info.id).collect();
    let expected = [ControlId::GpuTempLimit, ControlId::PowerLimit, CORE, INPUT, MEMORY, ControlId::PlatformEnvelope];
    assert_eq!(ids, expected);
    let maxima: Vec<Option<i64>> = seen.iter().map(|one| one.info.max).collect();
    assert_eq!(maxima, [Some(87_000), Some(175_000), Some(189_000), Some(12_434), None, Some(305_000)]);
}
