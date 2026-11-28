//! Where the factory maximum of a limit comes from while the maximum the
//! driver reports may be a raised one: an override of this app's in force
//! without a map, a map whose field only the image vouches for, and the
//! lower of two sources that differ. Pure, on readings built in memory.

use gt_core::{BaselineKey, CapabilityState, ControlId, ControlReading, GpuLimits, Partial, TuningValues};

use super::*;
use crate::baseline_store::values_from_limits;
use crate::testing::fake_current_map;
use crate::tuning::above::above_factory_max;

const POWER: ControlId = ControlId::PowerLimit;
const CORE: ControlId = ControlId::CoreRailCurrentLimit;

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

/// A trusted baseline that records nothing about the limits: for a current
/// limit it makes the maximum the driver reports now the next source.
fn trusted() -> Baseline {
    let key = BaselineKey { pci: None, vbios_version: None, driver_version: None };
    Baseline::new(key, values_from_limits(&GpuLimits::default()), Vec::new(), 1)
}

/// What the engine sees of `reading` with `known` over `map`.
fn seen(reading: ControlReading, known: &Known<'_>, map: Option<&PowerMap>) -> Seen {
    let read = Partial::complete(vec![reading]);
    limit_for(reading.id).seen(&read, known, map).expect("listed")
}

/// A ceiling of this app's in force that wrote `written` for the policy of
/// the control, with `factory` as the factory maximum its journal recorded.
fn in_force(written: i64, factory: Option<i64>) -> Known<'static> {
    Known { confirmed: true, raised: Some(written), raised_factory: factory, ..Known::default() }
}

/// Whether `value` of `id` counts as above the factory maximum in `one`,
/// as `above_max_now` and the put-back before a removal judge it.
fn counts_as_raised(one: &Seen, id: ControlId, value: i64) -> bool {
    let values = TuningValues::default().with(id, value).expect("a value of the control");
    !above_factory_max(std::slice::from_ref(one), &values).is_empty()
}

#[test]
fn without_a_map_the_journal_gives_the_factory_maximum_of_a_current_limit_under_its_override() {
    // The core rail under a ceiling of 200 A on a factory 189 A: the driver
    // reports 200 A, and a trusted baseline records no maximum for a current
    // limit, so the reported maximum used to be taken for the factory one.
    let baseline = trusted();
    let known = Known { baseline: Some(&baseline), ..in_force(200_000, Some(189_000)) };
    let one = seen(reading(CORE, 1, 200_000, 189_000), &known, None);
    assert_eq!((one.info.max, one.info.ceiling), (Some(189_000), Some(200_000)));
    let own = one.own.clone().expect("a range");
    assert_eq!((own.max, own.ceiling), (189_000, Some(200_000)));
    // So a value above 189 A is one that needs the `override` level, and
    // counts as raised wherever "above the factory maximum now" is judged.
    assert!(counts_as_raised(&one, CORE, 195_000));
    assert!(!counts_as_raised(&one, CORE, 189_000));
}

#[test]
fn without_a_map_the_journal_gives_the_factory_maximum_of_the_power_limit_under_its_override() {
    // Nothing applied, no baseline: what is in force is the next source, and
    // under the ceiling the driver's own limit follows its raised maximum.
    let one = seen(reading(POWER, 5_000, 200_000, 200_000), &in_force(200_000, Some(175_000)), None);
    assert_eq!((one.info.max, one.info.ceiling), (Some(175_000), Some(200_000)));
    assert_eq!(one.info.state, CapabilityState::Available);
    assert!(counts_as_raised(&one, POWER, 190_000));
    // What was there before an apply of this app's does not raise it either.
    let applied = Known { applied: Some(190_000), before: Some(200_000), ..in_force(200_000, Some(175_000)) };
    let one = seen(reading(POWER, 5_000, 200_000, 190_000), &applied, None);
    assert_eq!((one.info.max, one.info.ceiling), (Some(175_000), Some(200_000)));
}

#[test]
fn an_unconfirmed_map_field_that_holds_the_raised_number_is_not_the_factory_maximum() {
    // An image whose bytes already hold the raised 200 W: only the image
    // vouches for the field.
    let mut map = fake_current_map();
    map.policies[0].max.factory = 200_000;
    map.policies[0].max.confirmed = false;
    let read = reading(POWER, 5_000, 200_000, 200_000);
    // A ceiling of this app's in force: the journal's 175 W.
    let one = seen(read, &in_force(200_000, Some(175_000)), Some(&map));
    assert_eq!((one.info.max, one.info.ceiling), (Some(175_000), Some(200_000)));
    assert!(counts_as_raised(&one, POWER, 190_000));
    // No ceiling of this app's: the field bounds the next source and is no
    // answer of its own. What is in force, 175 W, is the lower.
    let plain = Known { confirmed: true, ..Known::default() };
    let at_factory = seen(reading(POWER, 5_000, 200_000, 175_000), &plain, Some(&map));
    assert_eq!((at_factory.info.max, at_factory.info.ceiling), (Some(175_000), None));
}

#[test]
fn where_the_journal_and_a_map_differ_the_lower_is_the_factory_maximum() {
    let read = reading(POWER, 5_000, 200_000, 175_000);
    let mut higher = fake_current_map();
    higher.policies[0].max.factory = 180_000;
    let one = seen(read, &in_force(200_000, Some(175_000)), Some(&higher));
    assert_eq!(one.info.max, Some(175_000), "the journal's is lower");
    let one = seen(read, &in_force(200_000, Some(170_000)), Some(&fake_current_map()));
    assert_eq!(one.info.max, Some(170_000), "the journal's is lower again");
    let one = seen(read, &in_force(200_000, Some(185_000)), Some(&fake_current_map()));
    assert_eq!((one.info.max, one.info.ceiling), (Some(175_000), Some(200_000)), "the map's is lower");
}

#[test]
fn a_ceiling_in_force_with_no_known_factory_maximum_leaves_the_limit_read_only() {
    // Neither the journal nor a confirmed field answers: nothing at all may
    // be applied with `tune` (no range), and every value counts as raised.
    let mut map = fake_current_map();
    map.policies[0].max.confirmed = false;
    for map in [None, Some(&map)] {
        let one = seen(reading(POWER, 5_000, 200_000, 175_000), &in_force(200_000, None), map);
        assert_eq!((one.info.max, one.info.ceiling, one.own.clone()), (None, None, None));
        assert_eq!(one.info.state, CapabilityState::ReadOnly);
        assert_eq!(one.info.note.as_deref(), Some(NO_FACTORY_NOTE));
        assert!(counts_as_raised(&one, POWER, 150_000));
    }
    // A confirmed field of the map answers alone.
    let one = seen(reading(POWER, 5_000, 200_000, 175_000), &in_force(200_000, None), Some(&fake_current_map()));
    assert_eq!((one.info.max, one.info.ceiling), (Some(175_000), Some(200_000)));
}

#[test]
fn without_a_ceiling_in_force_the_ordinary_sources_are_unchanged() {
    let plain = Known { confirmed: true, ..Known::default() };
    // A confirmed map answers.
    let one = seen(reading(CORE, 1, 200_000, 150_000), &plain, Some(&fake_current_map()));
    assert_eq!((one.info.max, one.info.ceiling), (Some(189_000), None));
    // Without a map, a trusted baseline makes the reported maximum the
    // factory maximum of a current limit, and without one what is in force.
    let baseline = trusted();
    let with_baseline = Known { baseline: Some(&baseline), ..plain };
    assert_eq!(seen(reading(CORE, 1, 189_000, 150_000), &with_baseline, None).info.max, Some(189_000));
    assert_eq!(seen(reading(CORE, 1, 189_000, 150_000), &plain, None).info.max, Some(150_000));
    // A factory maximum the journal recorded counts only beside a ceiling in
    // force.
    let stray = Known { raised_factory: Some(100_000), ..plain };
    assert_eq!(seen(reading(CORE, 1, 189_000, 150_000), &stray, Some(&fake_current_map())).info.max, Some(189_000));
}
