//! Tests of the current limits: their readings and how their writes are
//! planned. Everything is built in memory from the laptop's recorded policy
//! table: no test here needs an NVIDIA GPU, and none reads or writes one.

use gt_core::control::ControlId;
use gt_core::power_policy::{PowerPolicyRole, PowerPolicyUnit};

use super::*;
use crate::backend::policies::{policy_entries, MONITOR_INFO_ITEM, POLICY_INFO_ITEM};
use crate::nvapi::power::fixture::{
    info_buffer, limits_buffer, monitor_buffer, write_limit_record, Policy, LAPTOP_CHANNELS,
    LAPTOP_POLICIES,
};
use crate::nvapi::power::{decode_monitor_info, decode_policy_info, decode_policy_limits, NO_LIMIT};

const CORE: ControlId = ControlId::CoreRailCurrentLimit;
const INPUT: ControlId = ControlId::InputCurrentLimit;
const MEMORY: ControlId = ControlId::MemoryRailCurrentLimit;

/// Places of the two current policies in `LAPTOP_POLICIES`.
const CORE_AT: usize = 8;
const INPUT_AT: usize = 6;

fn lost() -> GpuError {
    GpuError::DeviceNotFound
}

fn entries(policies: &[Policy]) -> Partial<Vec<PowerPolicyEntry>> {
    let info = decode_policy_info(&info_buffer(policies)).unwrap();
    let monitor = decode_monitor_info(&monitor_buffer(&LAPTOP_CHANNELS)).unwrap();
    let limits = decode_policy_limits(&limits_buffer(policies)).unwrap();
    policy_entries(&info, Ok(monitor), Some(Ok(limits)))
}

/// The development laptop's table as it was read.
fn laptop() -> Partial<Vec<PowerPolicyEntry>> {
    entries(&LAPTOP_POLICIES)
}

/// The laptop's table with the policy at `at` changed by `change`.
fn laptop_with(at: usize, change: impl FnOnce(&mut Policy)) -> Partial<Vec<PowerPolicyEntry>> {
    let mut policies = LAPTOP_POLICIES;
    change(&mut policies[at]);
    entries(&policies)
}

/// The laptop's table without the policy at `at`.
fn laptop_without(at: usize) -> Partial<Vec<PowerPolicyEntry>> {
    let mut policies = LAPTOP_POLICIES.to_vec();
    policies.remove(at);
    entries(&policies)
}

/// The laptop's table whose limits read failed with `error`.
fn limits_unread(error: GpuError) -> Partial<Vec<PowerPolicyEntry>> {
    let info = decode_policy_info(&info_buffer(&LAPTOP_POLICIES)).unwrap();
    let monitor = decode_monitor_info(&monitor_buffer(&LAPTOP_CHANNELS)).unwrap();
    policy_entries(&info, Ok(monitor), Some(Err(error)))
}

/// The laptop's table whose limits buffer holds a record of another type
/// for the core rail policy.
fn core_record_refused() -> Partial<Vec<PowerPolicyEntry>> {
    let info = decode_policy_info(&info_buffer(&LAPTOP_POLICIES)).unwrap();
    let monitor = decode_monitor_info(&monitor_buffer(&LAPTOP_CHANNELS)).unwrap();
    let mut buf = limits_buffer(&LAPTOP_POLICIES);
    let other_type = Policy { policy_type: 0x0E, ..LAPTOP_POLICIES[CORE_AT] };
    write_limit_record(&mut buf, &other_type);
    let limits = decode_policy_limits(&buf).unwrap();
    policy_entries(&info, Ok(monitor), Some(Ok(limits)))
}

/// The laptop's table with the entry holding `role` changed by `change`,
/// after the roles were given: what `policies.rs` would never give, to show
/// that it is not relied on.
fn with_entry(
    role: PowerPolicyRole,
    change: impl FnOnce(&mut PowerPolicyEntry),
) -> Partial<Vec<PowerPolicyEntry>> {
    let mut table = laptop();
    change(table.value.iter_mut().find(|entry| entry.role == role).unwrap());
    table
}

fn reading(
    id: ControlId,
    range: (i64, i64, i64),
    current: Option<i64>,
    writable: bool,
) -> ControlReading {
    let (min, default, max) = range;
    ControlReading { id, min: Some(min), default: Some(default), max: Some(max), current, writable }
}

fn said(id: ControlId, error: GpuError) -> ItemError {
    ItemError::new(id.as_str(), error)
}

const CORE_RANGE: (i64, i64, i64) = (1, 189_000, 189_000);
const INPUT_RANGE: (i64, i64, i64) = (1_000, 12_434, 12_434);

/// What the laptop's driver does not report.
const NO_MEMORY_RAIL: &str =
    "the graphics driver reports no limit for the current of the video memory rail";

fn values(core: Option<u32>, input: Option<u32>, memory: Option<u32>) -> TuningValues {
    TuningValues {
        core_rail_current_limit_ma: core,
        input_current_limit_ma: input,
        memory_rail_current_limit_ma: memory,
        ..TuningValues::default()
    }
}

fn write(control: ControlId, index: u32, policy_type: u32, limit: u32) -> PolicyWrite {
    PolicyWrite { control, index, policy_type, limit }
}

fn reason(error: GpuError) -> String {
    match error {
        GpuError::NotSupported { what } => what,
        other => panic!("not supported: {other}"),
    }
}

#[test]
fn the_laptop_reads_its_two_current_limits_and_says_the_third_is_not_there() {
    let read = current_limit_readings(&laptop(), true);
    // Each limit the policy's own, equal to its default and its maximum.
    let expected = [
        reading(CORE, CORE_RANGE, Some(189_000), true),
        reading(INPUT, INPUT_RANGE, Some(12_434), true),
    ];
    assert_eq!(read.value, expected);
    assert_eq!(read.errors, [said(MEMORY, GpuError::not_supported(NO_MEMORY_RAIL))]);
    let text = "not supported on this hardware: the graphics driver reports no limit for the \
                current of the video memory rail";
    assert_eq!(read.errors[0].error.to_string(), text);
}

#[test]
fn a_role_no_policy_holds_has_no_reading_and_a_sentence_that_names_it() {
    let read = current_limit_readings(&laptop_without(CORE_AT), true);
    assert_eq!(read.value, [reading(INPUT, INPUT_RANGE, Some(12_434), true)]);
    let core = "the graphics driver reports no limit for the current of the GPU core rail";
    let expected = [
        said(CORE, GpuError::not_supported(core)),
        said(MEMORY, GpuError::not_supported(NO_MEMORY_RAIL)),
    ];
    assert_eq!(read.errors, expected);

    let read = current_limit_readings(&laptop_without(INPUT_AT), true);
    assert_eq!(read.value, [reading(CORE, CORE_RANGE, Some(189_000), true)]);
    let input = "the graphics driver reports no limit for the current drawn at the board input";
    assert_eq!(read.error_for("input_current_limit"), Some(&GpuError::not_supported(input)));

    // Two candidates for one role give it to neither: the same answer.
    let rival = laptop_with(CORE_AT - 1, |p| p.range = (1, 100_000, 120_000));
    let read = current_limit_readings(&rival, true);
    assert!(read.value.iter().all(|r| r.id != CORE), "{:?}", read.value);
    assert_eq!(read.error_for("core_rail_current_limit"), Some(&GpuError::not_supported(core)));
}

#[test]
fn a_policy_without_a_limit_of_its_own_gives_no_reading_and_says_why() {
    let read = current_limit_readings(&laptop_with(CORE_AT, |p| p.limit = NO_LIMIT), true);
    // Nothing stands in for the lever's value: the control is not there.
    assert_eq!(read.value, [reading(INPUT, INPUT_RANGE, Some(12_434), true)]);
    let why = "the graphics driver holds no limit of its own for the current of the GPU core \
               rail, and setting one where there is none has not been tested";
    let expected = [
        said(CORE, GpuError::not_supported(why)),
        said(MEMORY, GpuError::not_supported(NO_MEMORY_RAIL)),
    ];
    assert_eq!(read.errors, expected);
}

#[test]
fn a_limit_that_could_not_be_read_reads_nothing_and_says_why() {
    let read = current_limit_readings(&limits_unread(lost()), true);
    let expected =
        [reading(CORE, CORE_RANGE, None, false), reading(INPUT, INPUT_RANGE, None, false)];
    assert_eq!(read.value, expected);
    let expected = [
        said(CORE, lost()),
        said(INPUT, lost()),
        said(MEMORY, GpuError::not_supported(NO_MEMORY_RAIL)),
    ];
    assert_eq!(read.errors, expected);

    // A record of another type is not believed: said for that control alone.
    let read = current_limit_readings(&core_record_refused(), true);
    assert_eq!(read.value[0], reading(CORE, CORE_RANGE, None, false));
    assert_eq!(read.value[1], reading(INPUT, INPUT_RANGE, Some(12_434), true));
    let text = read.error_for("core_rail_current_limit").expect("why").to_string();
    assert!(text.contains("type 0x0e") && text.contains("not used"), "{text}");
    assert!(read.error_for("input_current_limit").is_none());
}

#[test]
fn a_table_that_could_not_be_read_is_said_under_each_of_the_three() {
    let unread = Partial::failed(POLICY_INFO_ITEM, lost());
    let read = current_limit_readings(&unread, true);
    assert!(read.value.is_empty());
    assert_eq!(read.errors, [said(CORE, lost()), said(INPUT, lost()), said(MEMORY, lost())]);

    // Without monitor info no policy gets a role, and that read is why.
    let info = decode_policy_info(&info_buffer(&LAPTOP_POLICIES)).unwrap();
    let monitor = GpuError::other("monitor");
    let no_monitor = policy_entries(&info, Err(monitor.clone()), None);
    assert!(no_monitor.error_for(MONITOR_INFO_ITEM).is_some());
    let read = current_limit_readings(&no_monitor, true);
    assert!(read.value.is_empty());
    let expected =
        [said(CORE, monitor.clone()), said(INPUT, monitor.clone()), said(MEMORY, monitor)];
    assert_eq!(read.errors, expected);
}

#[test]
fn a_driver_without_power_policies_is_not_supported_in_the_capabilitys_sentence() {
    let read = current_limit_readings(&Partial::complete(Vec::new()), true);
    assert!(read.value.is_empty());
    let none = GpuError::not_supported(NO_POWER_POLICIES);
    let expected = [said(CORE, none.clone()), said(INPUT, none.clone()), said(MEMORY, none)];
    assert_eq!(read.errors, expected);
    let text = "not supported on this hardware: the driver reports no power policies";
    assert_eq!(read.errors[0].error.to_string(), text);
}

#[test]
fn without_the_set_call_the_limits_are_read_and_not_writable() {
    let read = current_limit_readings(&laptop(), false);
    let expected = [
        reading(CORE, CORE_RANGE, Some(189_000), false),
        reading(INPUT, INPUT_RANGE, Some(12_434), false),
    ];
    assert_eq!(read.value, expected);
    assert_eq!(read.errors.len(), 1);
}

#[test]
fn a_policy_in_another_unit_or_a_placeholder_or_without_a_range_is_no_lever() {
    use PowerPolicyRole::{BoardInputCurrent, CoreRail};
    let cases: [fn(&mut PowerPolicyEntry); 5] = [
        |e| e.unit = PowerPolicyUnit::Milliwatt,
        |e| e.unit = PowerPolicyUnit::Other,
        |e| e.placeholder = true,
        |e| e.min_raw = None,
        |e| e.max_raw = None,
    ];
    for (n, change) in cases.into_iter().enumerate() {
        let table = with_entry(CoreRail, change);
        let read = current_limit_readings(&table, true);
        let core = read.value.iter().find(|r| r.id == CORE).expect("still read");
        assert!(!core.writable, "case {n}: {core:?}");
        assert_eq!(core.current, Some(189_000), "case {n}");
        // The input current is untouched.
        assert!(read.value.iter().any(|r| r.id == INPUT && r.writable), "case {n}");
        // And no write is planned through it.
        let refused = plan_current_write(&CURRENT_LIMITS[0], 188_000, &table, true).unwrap_err();
        let sentence = "the graphics driver's power policy for the current of the GPU core rail \
                        is not a current limit in milliamperes with a minimum and a maximum";
        assert_eq!(reason(refused), sentence, "case {n}");
    }
    let table = with_entry(BoardInputCurrent, |e| e.placeholder = true);
    assert!(!current_limit_readings(&table, true).value[1].writable);
}

#[test]
fn a_write_within_the_policys_range_is_planned_with_its_index_and_type() {
    let [core, input, _] = &CURRENT_LIMITS;
    // As the owner's probe wrote them on 2026-11-18, and both ends.
    for limit in [1, 187_223, 188_000, 189_000] {
        let planned = plan_current_write(core, limit, &laptop(), true);
        assert_eq!(planned, Ok(write(CORE, 13, 0x0D, limit)), "{limit}");
    }
    for limit in [1_000, 12_000, 12_434] {
        let planned = plan_current_write(input, limit, &laptop(), true);
        assert_eq!(planned, Ok(write(INPUT, 9, 0x04, limit)), "{limit}");
    }
}

#[test]
fn a_write_outside_the_policys_range_is_refused_at_both_ends() {
    let [core, input, _] = &CURRENT_LIMITS;
    for limit in [0, 189_001, 250_000, u32::MAX] {
        let refused = plan_current_write(core, limit, &laptop(), true).unwrap_err();
        assert!(matches!(refused, GpuError::InvalidArgument { .. }), "{limit}: {refused}");
    }
    for limit in [0, 999, 12_435, 20_000] {
        let refused = plan_current_write(input, limit, &laptop(), true).unwrap_err();
        assert!(matches!(refused, GpuError::InvalidArgument { .. }), "{limit}: {refused}");
    }
    let refused = plan_current_write(core, 190_000, &laptop(), true).unwrap_err();
    let text = "invalid argument: a core rail current limit of 190.0 A is outside the range of \
                0.001 A to 189.0 A that the graphics driver reports now";
    assert_eq!(refused.to_string(), text);
    let refused = plan_current_write(input, 900, &laptop(), true).unwrap_err();
    let text = "invalid argument: an input current limit of 0.9 A is outside the range of 1.0 A \
                to 12.434 A that the graphics driver reports now";
    assert_eq!(refused.to_string(), text);
}

#[test]
fn a_write_without_the_lever_is_refused_with_the_reason() {
    let [core, input, memory] = &CURRENT_LIMITS;
    // The driver does not offer the set call.
    let refused = plan_current_write(core, 188_000, &laptop(), false).unwrap_err();
    assert_eq!(reason(refused), crate::backend::lever::NO_POLICY_SET_CALL);
    // No policy holds the role.
    let refused = plan_current_write(memory, 10_000, &laptop(), true).unwrap_err();
    assert_eq!(reason(refused), NO_MEMORY_RAIL);
    let refused = plan_current_write(input, 12_000, &laptop_without(INPUT_AT), true).unwrap_err();
    let text = "the graphics driver reports no limit for the current drawn at the board input";
    assert_eq!(reason(refused), text);
    // The table could not be read: that read is the answer.
    let unread = Partial::failed(POLICY_INFO_ITEM, lost());
    assert_eq!(plan_current_write(core, 188_000, &unread, true), Err(lost()));
    // The policy holds no limit of its own: not tested, so not written.
    let table = laptop_with(CORE_AT, |p| p.limit = NO_LIMIT);
    let refused = plan_current_write(core, 188_000, &table, true).unwrap_err();
    let text = "the graphics driver holds no limit of its own for the current of the GPU core \
                rail, and setting one where there is none has not been tested";
    assert_eq!(reason(refused), text);
    // Its own limit could not be read: nothing is planned on a guess.
    assert_eq!(plan_current_write(core, 188_000, &limits_unread(lost()), true), Err(lost()));
    assert!(plan_current_write(core, 188_000, &core_record_refused(), true).is_err());
    // The other policy is not held back by any of it.
    assert!(plan_current_write(input, 12_000, &core_record_refused(), true).is_ok());
}

#[test]
fn a_write_is_planned_exactly_when_the_reading_says_writable() {
    let tables = [
        laptop(),
        laptop_without(CORE_AT),
        laptop_with(CORE_AT, |p| p.limit = NO_LIMIT),
        limits_unread(lost()),
        core_record_refused(),
        with_entry(PowerPolicyRole::CoreRail, |e| e.placeholder = true),
        with_entry(PowerPolicyRole::BoardInputCurrent, |e| e.unit = PowerPolicyUnit::Other),
        Partial::failed(POLICY_INFO_ITEM, lost()),
        Partial::complete(Vec::new()),
    ];
    for (n, table) in tables.iter().enumerate() {
        for offers in [true, false] {
            let read = current_limit_readings(table, offers);
            for control in &CURRENT_LIMITS {
                let reading = read.value.iter().find(|r| r.id == control.id);
                let writable = reading.is_some_and(|r| r.writable);
                // A value within the range the reading shows, where there is one.
                let limit = reading.and_then(|r| r.max).map_or(1_000, |max| max as u32);
                let planned = plan_current_write(control, limit, table, offers);
                assert_eq!(planned.is_ok(), writable, "table {n}, {offers}, {}", control.id);
            }
        }
    }
}

#[test]
fn several_limits_in_one_call_are_planned_in_order_or_not_at_all() {
    // Both of the laptop's, named in one call: planned in the order they
    // are written in.
    let both = values(Some(188_000), Some(12_000), None);
    let planned = plan_current_writes(&both, &laptop(), true);
    let expected = vec![write(CORE, 13, 0x0D, 188_000), write(INPUT, 9, 0x04, 12_000)];
    assert_eq!(planned, Ok(expected));

    // The last one named has no lever: the call is refused as a whole, so
    // nothing of it is written, the first two included.
    let all = values(Some(188_000), Some(12_000), Some(10_000));
    let refused = plan_current_writes(&all, &laptop(), true);
    assert_eq!(refused, Err(GpuError::not_supported(NO_MEMORY_RAIL)));
    // The last one named is outside its range: the same.
    let too_high = values(Some(188_000), Some(12_435), None);
    let refused = plan_current_writes(&too_high, &laptop(), true).unwrap_err();
    assert!(matches!(refused, GpuError::InvalidArgument { .. }), "{refused}");
    // The first refusal in the fixed order is the answer.
    let both_wrong = values(Some(0), Some(12_435), None);
    let refused = plan_current_writes(&both_wrong, &laptop(), true).unwrap_err();
    assert!(refused.to_string().contains("core rail"), "{refused}");

    // Nothing named, nothing planned, whatever the table.
    let unread = Partial::failed(POLICY_INFO_ITEM, lost());
    assert_eq!(plan_current_writes(&TuningValues::default(), &unread, false), Ok(Vec::new()));
    assert!(!names_a_current(&TuningValues::default()));
    let others = TuningValues { power_limit_mw: Some(150_000), ..TuningValues::default() };
    assert!(!names_a_current(&others));
    let (some, none) = (Some(1), None);
    let each = [values(some, none, none), values(none, some, none), values(none, none, some)];
    for one in each {
        assert!(names_a_current(&one), "{one:?}");
    }
}
