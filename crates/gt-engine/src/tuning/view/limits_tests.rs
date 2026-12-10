use gt_core::limits::PowerLimits;
use gt_core::{
    BaselineKey, CapabilityState, ExternalModification, GpuLimits, MapPolicy, ModificationKind,
};

use super::super::{all, why_missing, why_not_writable, UNVERIFIED_NOTE};
use super::*;
use crate::baseline_store::values_from_limits;
use crate::testing::fake_map;

const LIMIT: ControlId = ControlId::PowerLimit;
const BUDGET: ControlId = ControlId::PlatformEnvelope;

fn limit_reading(range: (Option<i64>, Option<i64>, Option<i64>), current: Option<i64>) -> ControlReading {
    ControlReading { id: LIMIT, min: range.0, default: range.1, max: range.2, current, writable: true }
}

/// The development laptop's platform controller keeps its envelope at or
/// above its GPU target, 175 W: the minimum its backend reports.
const TARGET: i64 = 175_000;

/// A budget whose backend reports `min` as its minimum.
fn budget_over(min: Option<i64>, current: Option<i64>) -> ControlReading {
    ControlReading { id: BUDGET, min, default: None, max: None, current, writable: true }
}

/// A budget over the laptop's GPU target.
fn budget_reading(current: Option<i64>) -> ControlReading {
    budget_over(Some(TARGET), current)
}

/// The factory range of the development laptop's power limit.
const FACTORY: (Option<i64>, Option<i64>, Option<i64>) = (Some(5_000), Some(150_000), Some(175_000));
/// The range its driver reported under another tool's override.
const RAISED: (Option<i64>, Option<i64>, Option<i64>) = (Some(5_000), Some(250_000), Some(250_000));

/// A power limit of `range` at `limit` under a platform power budget of
/// `budget`.
fn read_of(
    range: (Option<i64>, Option<i64>, Option<i64>),
    limit: i64,
    budget: i64,
) -> Partial<Vec<ControlReading>> {
    Partial::complete(vec![limit_reading(range, Some(limit)), budget_reading(Some(budget))])
}

/// What the development laptop reports: 5 to 175 W at 175 W, under 305 W.
fn laptop() -> Partial<Vec<ControlReading>> {
    read_of(FACTORY, 175_000, 305_000)
}

/// A power limit alone, on a machine whose backend reports no budget.
fn limit_only(range: (Option<i64>, Option<i64>, Option<i64>), limit: i64) -> Partial<Vec<ControlReading>> {
    Partial::complete(vec![limit_reading(range, Some(limit))])
}

/// A baseline taken when the hardware reported `max_mw` as the maximum of
/// its power limit; untrusted when `modified`.
fn baseline(max_mw: Option<u32>, modified: bool) -> Baseline {
    let power = PowerLimits {
        min_power_mw: Some(5_000),
        default_power_mw: Some(150_000),
        max_power_mw: max_mw,
        current_power_mw: Some(175_000),
    };
    let limits = GpuLimits { power: Some(power), ..GpuLimits::default() };
    let finding = ExternalModification {
        kind: ModificationKind::RomOverridePresent,
        description: "an override is present".into(),
        evidence: "romOverride".into(),
    };
    let key = BaselineKey { pci: None, vbios_version: None, driver_version: None };
    let modifications = if modified { vec![finding] } else { Vec::new() };
    Baseline::new(key, values_from_limits(&limits), modifications, 1)
}

fn confirmed() -> Known<'static> {
    Known { confirmed: true, ..Known::default() }
}

/// The power limit, which the backend reported.
fn limit_of(read: &Partial<Vec<ControlReading>>, known: &Known<'_>, map: Option<&PowerMap>) -> Seen {
    POWER_LIMIT.seen(read, known, map).expect("the backend reported a power limit")
}

/// The highest power limit that may be applied, by the control's own rule
/// and as clients are shown it.
fn highest(read: &Partial<Vec<ControlReading>>, known: &Known<'_>, map: Option<&PowerMap>) -> (i64, Option<i64>) {
    let seen = limit_of(read, known, map);
    (seen.own.expect("a range").max, seen.info.max)
}

fn budget_of(read: &Partial<Vec<ControlReading>>, known: &Known<'_>) -> Seen {
    platform_budget(read, known).expect("the backend reported a platform power budget")
}

#[test]
fn the_baseline_value_is_the_one_the_baseline_store_writes() {
    let recorded = baseline(Some(175_000), false);
    assert_eq!(recorded_max(&recorded, BASELINE_POWER_LIMIT_MAX), Some(175_000));
    // An untrusted baseline vouches for nothing.
    assert_eq!(recorded_max(&baseline(Some(175_000), true), BASELINE_POWER_LIMIT_MAX), None);
    assert_eq!(recorded_max(&baseline(None, false), BASELINE_POWER_LIMIT_MAX), None);
}

#[test]
fn the_power_limit_goes_from_the_reported_minimum_to_the_factory_maximum_in_whole_watts() {
    let trusted = baseline(Some(175_000), false);
    let known = Known { baseline: Some(&trusted), ..confirmed() };
    let seen = limit_of(&laptop(), &known, None);
    let info = &seen.info;
    assert_eq!((info.id, info.unit), (LIMIT, gt_core::ControlUnit::Milliwatts));
    assert_eq!(info.state, CapabilityState::Available);
    assert_eq!((info.min, info.max, info.step), (Some(5_000), Some(175_000), Some(POWER_STEP_MW)));
    assert_eq!((info.current, info.applied, info.note.clone()), (Some(175_000), None, None));
    assert!(!info.reduce_only);
    assert_eq!(why_not_writable(info), None);
    // What a value is checked against: the same range here, and what the
    // hardware itself reports is accepted whatever the step.
    let own = seen.own.clone().expect("a range");
    assert_eq!((own.min, own.max, own.step), (5_000, 175_000, 1_000));
    assert_eq!(own.reported, [5_000, 150_000, 175_000]);
    // What is applied is shown next to what the hardware holds.
    let applied = Known { applied: Some(150_000), before: Some(175_000), ..known };
    let info = limit_of(&read_of(FACTORY, 150_000, 305_000), &applied, None).info;
    assert_eq!((info.current, info.applied), (Some(150_000), Some(150_000)));
    // Never written here: unverified, and the first change is its test.
    let untested = Known { baseline: Some(&trusted), ..Known::default() };
    let info = limit_of(&laptop(), &untested, None).info;
    assert_eq!(info.state, CapabilityState::Unverified);
    assert_eq!(info.note.as_deref(), Some(UNVERIFIED_NOTE));
    assert_eq!(why_not_writable(&info), None);
}

#[test]
fn the_factory_maximum_comes_from_the_map_first() {
    // Another tool's override is in effect: the driver reports 250 W, and a
    // baseline taken then would say the same. The firmware image says 175 W.
    let map = fake_map();
    let raised = read_of(RAISED, 250_000, 305_000);
    let trusted = baseline(Some(250_000), false);
    let known = Known { baseline: Some(&trusted), ..confirmed() };
    assert_eq!(highest(&raised, &known, Some(&map)), (175_000, Some(175_000)));
    assert_eq!(highest(&raised, &known, None).0, 250_000, "without the map: the next source");
    // The map decides also where it says more than the driver does.
    let mut generous = fake_map();
    generous.policies[0].max.factory = 180_000;
    assert_eq!(highest(&laptop(), &known, Some(&generous)).0, 180_000);
    // A field only the image vouches for is no answer of its own: it only
    // bounds the next source, here the lower of 175 W and the 250 W the
    // trusted baseline vouches for (the cases of an image that holds the
    // raised number are in `limits_factory_tests`).
    let mut unconfirmed = fake_map();
    unconfirmed.policies[0].max.confirmed = false;
    assert_eq!(highest(&raised, &known, Some(&unconfirmed)).0, 175_000);
    // The reported values stay what is accepted off the grid, inside the range.
    assert_eq!(limit_of(&raised, &known, Some(&map)).own.unwrap().reported, [5_000, 250_000, 250_000]);

    // A map that does not hold the board power policy, or holds it in
    // another unit, says nothing about this control.
    let mut rail_only = fake_map();
    rail_only.policies.remove(0);
    assert_eq!(highest(&raised, &known, Some(&rail_only)).0, 250_000);
    let mut amperes = fake_map();
    amperes.policies[0] = MapPolicy { unit: PowerPolicyUnit::Milliampere, ..amperes.policies[0] };
    assert_eq!(highest(&raised, &known, Some(&amperes)).0, 250_000);
}

#[test]
fn the_map_is_wanted_only_for_a_power_limit_the_backend_can_write() {
    assert!(wants_map(&laptop()));
    assert!(wants_map(&limit_only(FACTORY, 175_000)));
    let mut fixed = laptop();
    fixed.value[0].writable = false;
    assert!(!wants_map(&fixed));
    // The budget has no factory value in any map.
    assert!(!wants_map(&Partial::complete(vec![budget_reading(Some(305_000))])));
    assert!(!wants_map(&Partial::complete(Vec::new())));
    let unread: Partial<Vec<ControlReading>> = Partial::failed("power_limit", GpuError::DeviceNotFound);
    assert!(!wants_map(&unread));
    // A reading without its current value is unavailable whatever a map says.
    assert!(!wants_map(&Partial::complete(vec![limit_reading(FACTORY, None)])));
    // And a map that was built all the same is not used for such a control.
    let raised = {
        let mut read = read_of(RAISED, 250_000, 305_000);
        read.value[0].writable = false;
        read
    };
    let seen = limit_of(&raised, &confirmed(), Some(&fake_map()));
    assert_eq!(seen.info.max, Some(250_000), "what was there before, not the map's 175 W");
    assert_eq!(seen.info.state, CapabilityState::ReadOnly);
}

#[test]
fn without_a_map_a_trusted_baseline_makes_the_reported_maximum_the_factory_maximum() {
    let trusted = baseline(Some(175_000), false);
    let known = Known { baseline: Some(&trusted), ..confirmed() };
    // Lowered by someone: it may still be raised to the factory maximum.
    assert_eq!(highest(&read_of(FACTORY, 120_000, 305_000), &known, None).0, 175_000);
    // A maximum that was raised after the baseline was taken is not a
    // factory value: the one the baseline recorded stands.
    assert_eq!(highest(&read_of(RAISED, 250_000, 305_000), &known, None).0, 175_000);
    // A reported maximum below the recorded one wins.
    let lowered = (Some(5_000), Some(150_000), Some(160_000));
    assert_eq!(highest(&read_of(lowered, 160_000, 305_000), &known, None).0, 160_000);
    // A trusted baseline that recorded no maximum: the reported one.
    let silent = baseline(None, false);
    let known = Known { baseline: Some(&silent), ..confirmed() };
    assert_eq!(highest(&read_of(FACTORY, 120_000, 305_000), &known, None).0, 175_000);
    // No maximum reported now: the next source, whatever the baseline says.
    let no_max = (Some(5_000), Some(150_000), None);
    let known = Known { baseline: Some(&trusted), ..confirmed() };
    assert_eq!(highest(&read_of(no_max, 120_000, 305_000), &known, None).0, 120_000);
}

#[test]
fn otherwise_the_power_limit_cannot_be_raised_above_what_was_there_before() {
    // An untrusted baseline, or none at all: the reported maximum is not a
    // factory value, and the control can only go down from where it is.
    let untrusted = baseline(Some(250_000), true);
    let raised = read_of(RAISED, 200_000, 305_000);
    for known in [Known { baseline: Some(&untrusted), ..confirmed() }, confirmed()] {
        assert_eq!(highest(&raised, &known, None), (200_000, Some(200_000)));
        // Once this app has the control applied, "before" is what the
        // journal recorded, not what the hardware holds now.
        let applied = Known { applied: Some(150_000), before: Some(200_000), ..known };
        let lowered = read_of(RAISED, 150_000, 305_000);
        assert_eq!(highest(&lowered, &applied, None).0, 200_000);
        assert_eq!(highest(&lowered, &known, None).0, 150_000, "not applied: where it is now");
    }
    // The three sources, in their order, on one reading.
    let map = fake_map();
    let trusted = baseline(Some(190_000), false);
    let read = read_of((Some(5_000), Some(150_000), Some(190_000)), 160_000, 305_000);
    let known = Known { baseline: Some(&trusted), before: Some(165_000), ..confirmed() };
    assert_eq!(highest(&read, &known, Some(&map)).0, 175_000, "the map");
    assert_eq!(highest(&read, &known, None).0, 190_000, "the trusted baseline");
    let known = Known { before: Some(165_000), ..confirmed() };
    assert_eq!(highest(&read, &known, None).0, 165_000, "what was there before");
    assert_eq!(highest(&read, &confirmed(), None).0, 160_000, "the value in force");
}

#[test]
fn the_power_limit_is_not_bounded_by_the_platform_power_budget() {
    let trusted = baseline(Some(175_000), false);
    let known = Known { baseline: Some(&trusted), ..confirmed() };
    // A budget in force below the power limit's factory maximum, and below
    // the power limit itself: the power limit's range is its own.
    let tight = Partial::complete(vec![
        limit_reading(FACTORY, Some(170_000)),
        budget_over(Some(100_000), Some(160_000)),
    ]);
    let seen = limit_of(&tight, &known, None);
    assert_eq!((seen.info.min, seen.info.max), (Some(5_000), Some(175_000)));
    assert_eq!((&seen.info.state, &seen.info.note), (&CapabilityState::Available, &None));
    assert_eq!(seen.own.unwrap().max, 175_000);
    assert_eq!(highest(&tight, &known, Some(&fake_map())), (175_000, Some(175_000)));
    // The same as with no budget at all, or one that could not be read.
    let alone = limit_of(&limit_only(FACTORY, 170_000), &known, None);
    assert_eq!(alone.info, seen.info);
    let unread = Partial::complete(vec![limit_reading(FACTORY, Some(170_000)), budget_reading(None)]);
    assert_eq!(limit_of(&unread, &known, None).info, seen.info);
    // A budget below the lowest power limit leaves the power limit as it is.
    let starved = Partial::complete(vec![
        limit_reading(FACTORY, Some(5_000)),
        budget_over(Some(1_000), Some(3_000)),
    ]);
    let info = limit_of(&starved, &known, None).info;
    assert_eq!((info.state, info.min, info.max), (CapabilityState::Available, Some(5_000), Some(175_000)));
}

#[test]
fn a_power_limit_that_cannot_be_changed_here_is_read_only_and_its_note_says_why() {
    let trusted = baseline(Some(175_000), false);
    let note = |read: &Partial<Vec<ControlReading>>, known: &Known<'_>| {
        let info = limit_of(read, known, None).info;
        assert_eq!(info.state, CapabilityState::ReadOnly);
        assert_eq!(why_not_writable(&info), info.note);
        assert!(info.current.is_some(), "it can still be read");
        (info.note.unwrap(), info.step)
    };
    let known = Known { baseline: Some(&trusted), ..confirmed() };
    // The driver does not report a minimum.
    let no_min = read_of((None, Some(150_000), Some(175_000)), 175_000, 305_000);
    assert_eq!(note(&no_min, &known), (NO_RANGE_NOTE.to_owned(), None));
    assert_eq!(limit_of(&no_min, &known, None).own, None, "and no value can be checked");
    let mut explained = no_min.clone();
    explained.push_error("power_limit", GpuError::vendor_call("NVML", 3));
    assert_eq!(
        note(&explained, &known).0,
        "the driver does not report its range: NVML failed with vendor status 3"
    );
    // The lowest value the driver reports is above what may be set.
    let high_min = read_of((Some(200_000), Some(150_000), Some(175_000)), 175_000, 305_000);
    assert_eq!(
        note(&high_min, &known).0,
        "the lowest value the driver reports, 200.0 W, is above the highest that may be set \
         here, 175.0 W"
    );
    // The backend has no way to write it on this machine.
    let mut fixed = laptop();
    fixed.value[0].writable = false;
    assert_eq!(note(&fixed, &known), (NO_WRITE_PATH_NOTE.to_owned(), Some(1_000)));
    // A write failed or did not read back in this run.
    let failed = Known { failed: Some("it read back as 175.0 W"), ..known };
    let (text, step) = note(&laptop(), &failed);
    assert!(text.contains("failed earlier in this run") && text.ends_with("175.0 W"), "{text}");
    assert_eq!(step, Some(1_000), "the range is still shown");
    // This engine cannot apply anything at all.
    let blocked = Known { blocked: Some("nothing can be applied here: no data folder"), ..known };
    assert_eq!(note(&laptop(), &blocked).0, "nothing can be applied here: no data folder");
}

#[test]
fn a_control_the_backend_says_nothing_about_is_not_listed() {
    // A backend with a temperature limit only, or with nothing at all.
    let temp = ControlReading {
        id: ControlId::GpuTempLimit,
        min: Some(75_000),
        default: Some(87_000),
        max: Some(87_000),
        current: Some(87_000),
        writable: true,
    };
    let temp_only = Partial::complete(vec![temp]);
    assert!(POWER_LIMIT.seen(&temp_only, &confirmed(), None).is_none());
    assert!(factory_limits(&temp_only, &|_| confirmed(), None).is_empty());
    assert!(platform_budget(&temp_only, &confirmed()).is_none());
    let listed = |read: &Partial<Vec<ControlReading>>| -> Vec<ControlId> {
        all(read, None, None, |_| confirmed(), None).into_iter().map(|seen| seen.info.id).collect()
    };
    assert_eq!(listed(&temp_only), [ControlId::GpuTempLimit]);
    assert_eq!(listed(&Partial::complete(Vec::new())), [ControlId::GpuTempLimit]);
    // A read that failed as a whole says nothing about which controls the
    // GPU has: only the temperature limit, which is always listed, shows it.
    let failed: Partial<Vec<ControlReading>> = Partial::failed("controls", GpuError::DeviceNotFound);
    let seen = all(&failed, None, None, |_| confirmed(), None);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].info.state.reason(), Some("it could not be read: GPU not found"));
    // A value named for a control that is not listed is refused with what
    // is known: the failure, or that there is no such control.
    assert_eq!(why_missing(&failed, LIMIT), "it could not be read: GPU not found");
    assert_eq!(why_missing(&temp_only, BUDGET), "this GPU has no such control");
    // Everything the laptop reports, in the order it is written in.
    let mut laptop = laptop();
    laptop.value.insert(0, temp);
    assert_eq!(listed(&laptop), [ControlId::GpuTempLimit, LIMIT, BUDGET]);
    // What is known is asked for control by control.
    let seen = all(&laptop, None, None, |id| Known { applied: Some(id as i64), ..confirmed() }, None);
    let applied: Vec<Option<i64>> = seen.iter().map(|one| one.info.applied).collect();
    assert_eq!(applied, [Some(ControlId::GpuTempLimit as i64), Some(LIMIT as i64), Some(BUDGET as i64)]);
}

#[test]
fn a_control_the_machine_does_not_have_is_unavailable_with_the_backends_own_sentence() {
    // A machine without a platform power controller.
    let mut read = limit_only(FACTORY, 175_000);
    let sentence = "this machine has no platform power controller";
    read.push_error("platform_envelope", GpuError::not_supported(sentence));
    let seen = budget_of(&read, &confirmed());
    assert_eq!(seen.info.state.reason(), Some(sentence), "not \"it could not be read: ...\"");
    assert_eq!(seen.own, None);
    let info = seen.info;
    assert_eq!((info.id, info.unit), (BUDGET, gt_core::ControlUnit::Milliwatts));
    assert_eq!((info.min, info.max, info.step, info.current, info.applied), (None, None, None, None, None));
    assert!(!info.reduce_only && info.note.is_none());
    assert_eq!(why_not_writable(&info).as_deref(), Some(sentence));
    // The power limit is judged on its own.
    assert_eq!(limit_of(&read, &confirmed(), None).info.state, CapabilityState::Available);

    // A read that failed is a failure, and is said as one.
    let mut lost = limit_only(FACTORY, 175_000);
    lost.push_error("platform_envelope", GpuError::vendor_call("NVAPI", -6));
    assert_eq!(
        budget_of(&lost, &confirmed()).info.state.reason(),
        Some("it could not be read: NVAPI failed with vendor status -6")
    );
    // The same for the power limit, with either kind of error.
    let none: Partial<Vec<ControlReading>> =
        Partial::failed("power_limit", GpuError::not_supported("this GPU has no power limit"));
    assert_eq!(limit_of(&none, &confirmed(), None).info.state.reason(), Some("this GPU has no power limit"));
    let lost: Partial<Vec<ControlReading>> = Partial::failed("power_limit", GpuError::DeviceNotFound);
    assert_eq!(
        limit_of(&lost, &confirmed(), None).info.state.reason(),
        Some("it could not be read: GPU not found")
    );
    // "Not supported" next to a read that failed: the failure is the news.
    let mut both: Partial<Vec<ControlReading>> =
        Partial::failed("platform_envelope", GpuError::not_supported("no controller here"));
    both.push_error("platform_envelope", GpuError::DeviceNotFound);
    assert_eq!(
        budget_of(&both, &confirmed()).info.state.reason(),
        Some("it could not be read: GPU not found")
    );
    // A "not supported" that says nothing is not shown as an empty reason.
    let mute: Partial<Vec<ControlReading>> = Partial::failed("power_limit", GpuError::not_supported(" "));
    let reason = limit_of(&mute, &confirmed(), None).info.state.reason().unwrap().to_owned();
    assert!(reason.starts_with("it could not be read: not supported"), "{reason}");

    // A reading without a current value: there would be nothing to put back.
    let mut unread = Partial::complete(vec![limit_reading(FACTORY, None), budget_reading(None)]);
    unread.push_error("power_limit", GpuError::vendor_call("NVAPI", -5));
    let info = limit_of(&unread, &confirmed(), None).info;
    assert_eq!(
        info.state.reason(),
        Some("its current value could not be read: NVAPI failed with vendor status -5")
    );
    assert_eq!(info.min, None, "an unavailable control shows no numbers");
    // The error about the power limit is not taken for the budget's.
    assert_eq!(budget_of(&unread, &confirmed()).info.state.reason(), Some("its current value could not be read"));
    // A backend records "not supported" under the control's name for every
    // source that does not exist on the machine. A read that failed says
    // more about a value that is missing, wherever it stands among them.
    let mut mixed = Partial::complete(vec![limit_reading(FACTORY, None)]);
    mixed.push_error("power_limit", GpuError::not_supported("NVML query"));
    mixed.push_error("power_limit", GpuError::vendor_call("NVAPI", -5));
    assert_eq!(
        limit_of(&mixed, &confirmed(), None).info.state.reason(),
        Some("its current value could not be read: NVAPI failed with vendor status -5")
    );
    let mut answered = Partial::complete(vec![limit_reading(FACTORY, None)]);
    answered.push_error("power_limit", GpuError::not_supported("NVML query"));
    assert_eq!(
        limit_of(&answered, &confirmed(), None).info.state.reason(),
        Some("its current value could not be read: not supported on this hardware: NVML query")
    );
}

#[test]
fn the_platform_power_budget_goes_from_its_reported_minimum_to_what_was_there_before() {
    // Not applied by this app: it can only go down from where it is, and
    // not below the minimum the backend reports for it, the controller's
    // GPU target.
    let seen = budget_of(&laptop(), &confirmed());
    let info = &seen.info;
    assert_eq!(info.state, CapabilityState::Available);
    assert_eq!((info.min, info.max, info.step), (Some(TARGET), Some(305_000), Some(POWER_STEP_MW)));
    assert_eq!((info.current, info.applied, info.note.clone()), (Some(305_000), None, None));
    assert!(!info.reduce_only);
    // A value is checked against the same range; both ends are accepted
    // whatever the step.
    let own = seen.own.clone().expect("a range");
    assert_eq!((own.min, own.max, own.step), (TARGET, 305_000, 1_000));
    assert_eq!(own.reported, [TARGET, 305_000]);

    // The power limit's reading plays no part: not its value, nor whether
    // it could be read, nor whether it is there at all.
    let low_limit = read_of(FACTORY, 100_000, 305_000);
    assert_eq!(budget_of(&low_limit, &confirmed()), seen);
    let high_limit = read_of(RAISED, 250_000, 305_000);
    assert_eq!(budget_of(&high_limit, &confirmed()), seen);
    let mut unread = Partial::complete(vec![limit_reading(FACTORY, None), budget_reading(Some(305_000))]);
    unread.push_error("power_limit", GpuError::vendor_call("NVML", 3));
    assert_eq!(budget_of(&unread, &confirmed()), seen);
    assert_eq!(budget_of(&Partial::complete(vec![budget_reading(Some(305_000))]), &confirmed()), seen);

    // Applied by this app: back up to what the journal recorded, and no
    // further, whatever it holds now.
    let lowered = read_of(FACTORY, 100_000, 200_000);
    let applied = Known { applied: Some(200_000), before: Some(305_000), ..confirmed() };
    let seen = budget_of(&lowered, &applied);
    assert_eq!((seen.info.min, seen.info.max), (Some(TARGET), Some(305_000)));
    assert_eq!((seen.info.current, seen.info.applied), (Some(200_000), Some(200_000)));
    assert_eq!(seen.own.unwrap().max, 305_000);
    // The same hardware without a journal entry: where it is now.
    assert_eq!(budget_of(&lowered, &confirmed()).info.max, Some(200_000));
    // Values off the whole-watt grid are the ends of the range as they are.
    let odd = read_of(FACTORY, 175_000, 304_500);
    assert_eq!(budget_of(&odd, &confirmed()).own.unwrap().reported, [TARGET, 304_500]);
    let odd_floor = Partial::complete(vec![budget_over(Some(174_500), Some(305_000))]);
    let seen = budget_of(&odd_floor, &confirmed());
    assert_eq!((seen.info.min, seen.own.unwrap().reported), (Some(174_500), vec![174_500, 305_000]));
    // Never written here: unverified.
    let info = budget_of(&laptop(), &Known::default()).info;
    assert_eq!((info.state, info.note.as_deref()), (CapabilityState::Unverified, Some(UNVERIFIED_NOTE)));
}

#[test]
fn a_platform_power_budget_that_cannot_be_changed_here_is_read_only_and_says_why() {
    let note = |read: &Partial<Vec<ControlReading>>, known: &Known<'_>| {
        let info = budget_of(read, known).info;
        assert_eq!(info.state, CapabilityState::ReadOnly);
        assert_eq!(why_not_writable(&info), info.note);
        assert_eq!(info.current, Some(305_000), "it can still be read");
        (info.note.unwrap(), info.min, info.step)
    };
    // The backend reports no minimum: the lowest value the controller takes
    // is not known, so there is no range and no change.
    let no_floor = Partial::complete(vec![
        limit_reading(FACTORY, Some(175_000)),
        budget_over(None, Some(305_000)),
    ]);
    let unknown = "the lowest platform power budget the platform controller takes is not known, \
                   so it is not changed here";
    assert_eq!(note(&no_floor, &confirmed()), (unknown.to_owned(), None, None));
    let seen = budget_of(&no_floor, &confirmed());
    assert_eq!((seen.info.max, seen.own), (Some(305_000), None), "no value can be checked");
    // What the backend recorded under the control's own name is named; an
    // error about the power limit is not.
    let mut explained = no_floor.clone();
    explained.push_error("power_limit", GpuError::vendor_call("NVML", 3));
    assert_eq!(note(&explained, &confirmed()).0, unknown);
    explained.push_error("platform_envelope", GpuError::vendor_call("NVAPI", -5));
    assert_eq!(
        note(&explained, &confirmed()).0,
        "the lowest platform power budget the platform controller takes is not known (NVAPI \
         failed with vendor status -5), so it is not changed here"
    );
    // A minimum above the highest value that may be set leaves nothing.
    let broken = Partial::complete(vec![budget_over(Some(310_000), Some(305_000))]);
    assert_eq!(
        note(&broken, &confirmed()).0,
        "the lowest platform power budget the platform controller takes, 310.0 W, is above the \
         highest that may be set here, 305.0 W"
    );
    // The backend has no way to write it.
    let mut fixed = laptop();
    fixed.value[1].writable = false;
    assert_eq!(note(&fixed, &confirmed()), (NO_WRITE_PATH_NOTE.to_owned(), Some(175_000), Some(1_000)));
    // A write failed earlier, and an engine that cannot apply anything.
    let failed = Known { failed: Some("x"), ..confirmed() };
    assert!(note(&laptop(), &failed).0.contains("failed earlier in this run"));
    let blocked = Known { blocked: Some("nothing can be applied here"), ..confirmed() };
    assert_eq!(note(&laptop(), &blocked).0, "nothing can be applied here");
}

#[test]
fn an_error_about_one_control_is_not_blamed_on_another() {
    // The temperature limit reports no range, and the machine has no
    // platform power controller: the two have nothing to do with each other.
    let temp = ControlReading {
        id: ControlId::GpuTempLimit,
        min: None,
        default: None,
        max: None,
        current: Some(87_000),
        writable: true,
    };
    let mut read = Partial::complete(vec![temp, limit_reading(FACTORY, Some(175_000))]);
    read.push_error("platform_envelope", GpuError::not_supported("no controller here"));
    let seen = all(&read, None, None, |_| confirmed(), None);
    let [temp_limit, limit, budget] = &seen[..] else { panic!("three controls: {seen:?}") };
    assert_eq!(temp_limit.info.note.as_deref(), Some(NO_RANGE_NOTE), "{:?}", temp_limit.info);
    assert_eq!(limit.info.state, CapabilityState::Available);
    assert_eq!(budget.info.state.reason(), Some("no controller here"));
    // An error of its own is still named.
    read.push_error("gpu_temp_limit", GpuError::vendor_call("NVAPI", -5));
    let seen = all(&read, None, None, |_| confirmed(), None);
    assert_eq!(
        seen[0].info.note.as_deref(),
        Some("the driver does not report its range: NVAPI failed with vendor status -5")
    );
}
