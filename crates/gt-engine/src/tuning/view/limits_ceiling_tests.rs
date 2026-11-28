//! The ceiling of a limit while a raised ceiling of this app's is in force:
//! which controls have one, the cap by the maximum the hardware reports,
//! and that `max` stays the factory maximum. Pure, on readings built in
//! memory; the engine's tests (`tests_raised`) walk the same through a
//! whole override.

use gt_core::{ControlId, ControlReading, Partial, PowerPolicyRole, PowerPolicyUnit};

use super::*;
use crate::testing::fake_current_map;

const POWER: ControlId = ControlId::PowerLimit;
const CORE: ControlId = ControlId::CoreRailCurrentLimit;
const INPUT: ControlId = ControlId::InputCurrentLimit;
const MEMORY: ControlId = ControlId::MemoryRailCurrentLimit;

/// A writable reading of `id`: `min` to `max` as the driver reports them,
/// with `current` in force and as the default.
fn reading(id: ControlId, min: i64, max: i64, current: i64) -> ControlReading {
    ControlReading {
        id,
        min: Some(min),
        default: Some(current),
        max: Some(max),
        current: Some(current),
        writable: true,
    }
}

fn limit_for(id: ControlId) -> &'static FactoryLimit {
    FACTORY_LIMITS.iter().copied().find(|limit| limit.id == id).expect("a limit")
}

/// What the engine sees of `id` in `reading`, over the map of
/// [`fake_current_map`] (board power 175 W, core rail 189 A, input current
/// 12.434 A, memory rail 30 A), with `raised` as the maximum a ceiling in
/// force wrote for its policy.
fn seen(reading: ControlReading, raised: Option<i64>) -> Seen {
    let read = Partial::complete(vec![reading]);
    let known = Known { confirmed: true, raised, ..Known::default() };
    limit_for(reading.id).seen(&read, &known, Some(&fake_current_map())).expect("listed")
}

#[test]
fn each_of_the_three_raised_limits_has_its_ceiling_above_the_factory_maximum() {
    // The driver reports the raised maximum; the map keeps the factory one.
    let cases = [
        (reading(POWER, 5_000, 200_000, 175_000), 200_000, 175_000),
        (reading(CORE, 1, 200_000, 189_000), 200_000, 189_000),
        (reading(INPUT, 1_000, 14_000, 12_434), 14_000, 12_434),
    ];
    for (read, written, factory) in cases {
        let id = read.id;
        let one = seen(read, Some(written));
        assert_eq!((one.info.max, one.info.ceiling), (Some(factory), Some(written)), "{id}");
        let own = one.own.expect("a range");
        assert_eq!((own.max, own.ceiling), (factory, Some(written)), "{id}");
        assert!(own.reported.contains(&written), "the ceiling is accepted off the grid: {id}");
        // Without a ceiling in force: none, and the same range.
        let plain = seen(read, None);
        assert_eq!((plain.info.max, plain.info.ceiling), (Some(factory), None), "{id}");
        assert_eq!(plain.own.expect("a range").ceiling, None, "{id}");
    }
}

#[test]
fn the_ceiling_is_never_more_than_the_maximum_the_hardware_reports_now() {
    // 200 W written, 190.5 W reported: the ceiling is 190.5 W, off the grid.
    let one = seen(reading(POWER, 5_000, 190_500, 175_000), Some(200_000));
    assert_eq!(one.info.ceiling, Some(190_500));
    assert!(one.own.expect("a range").reported.contains(&190_500));
    // Reported at the factory maximum (the driver did not load it): none.
    assert_eq!(seen(reading(POWER, 5_000, 175_000, 175_000), Some(200_000)).info.ceiling, None);
    // A reading that reports no maximum: none (fail closed).
    let mut unknown = reading(POWER, 5_000, 200_000, 175_000);
    unknown.max = None;
    assert_eq!(seen(unknown, Some(200_000)).info.ceiling, None);
    // A value written at or below the factory maximum is no ceiling.
    assert_eq!(seen(reading(POWER, 5_000, 200_000, 175_000), Some(175_000)).info.ceiling, None);
}

#[test]
fn the_memory_rail_is_never_raised_and_a_read_only_limit_shows_none() {
    let one = seen(reading(MEMORY, 1_000, 40_000, 30_000), Some(40_000));
    assert_eq!((one.info.max, one.info.ceiling), (Some(30_000), None));
    assert!(!raisable(MEMORY) && raisable(POWER) && raisable(CORE) && raisable(INPUT));
    assert!(!raisable(ControlId::GpuTempLimit) && !raisable(ControlId::PlatformEnvelope));
    // A range that holds no value has no ceiling either.
    let empty = seen(reading(POWER, 180_000, 200_000, 180_000), Some(200_000));
    assert_eq!(empty.info.ceiling, None);
}

#[test]
fn a_raised_maximum_is_for_the_control_whose_policy_it_names_in_its_unit() {
    let board = Raised {
        role: PowerPolicyRole::TotalBoardPower,
        unit: PowerPolicyUnit::Milliwatt,
        max: 200_000,
        factory: 175_000,
    };
    let core = Raised {
        role: PowerPolicyRole::CoreRail,
        unit: PowerPolicyUnit::Milliampere,
        max: 195_000,
        factory: 189_000,
    };
    let input = Raised {
        role: PowerPolicyRole::BoardInputCurrent,
        unit: PowerPolicyUnit::Milliampere,
        max: 13_500,
        factory: 12_434,
    };
    let memory = Raised {
        role: PowerPolicyRole::MemoryRail,
        unit: PowerPolicyUnit::Milliampere,
        max: 40_000,
        factory: 30_000,
    };
    let all = [board, core, input, memory];
    assert_eq!(raised_value(POWER, &all), Some(200_000));
    assert_eq!(raised_value(CORE, &all), Some(195_000));
    assert_eq!(raised_value(INPUT, &all), Some(13_500));
    assert_eq!(raised_value(MEMORY, &all), None, "no override raises it");
    // The factory maximum the journal recorded comes with it.
    assert_eq!(raised_factory(POWER, &all), Some(175_000));
    assert_eq!(raised_factory(CORE, &all), Some(189_000));
    assert_eq!(raised_factory(INPUT, &all), Some(12_434));
    assert_eq!(raised_factory(MEMORY, &all), None);
    assert_eq!(raised_value(ControlId::GpuTempLimit, &all), None);
    // A board power policy in another unit says nothing about the power
    // limit.
    let amps = Raised { unit: PowerPolicyUnit::Milliampere, ..board };
    assert_eq!(raised_value(POWER, &[amps]), None);
    assert_eq!(raised_value(POWER, &[]), None);
}
