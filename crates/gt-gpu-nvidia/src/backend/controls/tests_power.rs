//! Tests of the readings of the power limit and of the platform power
//! budget. Everything is built in memory: no test here needs an NVIDIA GPU,
//! and none reads or writes one. The choice of the lever itself is tried in
//! `backend::lever`.

use gt_core::power_policy::PowerPolicyEntry;

use super::*;
use crate::backend::policies::policy_entries;
use crate::backend::power::platform_capability;
use crate::nvapi::platform::PlatformPacket;
use crate::nvapi::power::fixture::{
    info_buffer, limits_buffer, monitor_buffer, policy, Policy, LAPTOP_CHANNELS, LAPTOP_POLICIES,
};
use crate::nvapi::power::{decode_monitor_info, decode_policy_info, decode_policy_limits};
use crate::nvml::NvmlError;

const POWER: ControlId = ControlId::PowerLimit;
const BUDGET: ControlId = ControlId::PlatformEnvelope;

/// Both set calls of the power side offered, and neither.
const BOTH: SetCalls = SetCalls { policy: true, packet: true };
const NEITHER: SetCalls = SetCalls { policy: false, packet: false };

fn entries(policies: &[Policy], channels: &[(u32, i32, i32)]) -> Partial<Vec<PowerPolicyEntry>> {
    let info = decode_policy_info(&info_buffer(policies)).unwrap();
    let monitor = decode_monitor_info(&monitor_buffer(channels)).unwrap();
    let limits = decode_policy_limits(&limits_buffer(policies)).unwrap();
    policy_entries(&info, Ok(monitor), Some(Ok(limits)))
}

fn not_supported() -> GpuError {
    GpuError::from(NvmlError::NotSupported)
}

/// An NVML read that answers "not supported", of whatever type.
fn none<T>() -> Result<T, GpuError> {
    Err(not_supported())
}

fn lost() -> GpuError {
    GpuError::DeviceNotFound
}

/// An NVAPI call that failed with `status`, as the backend reports it.
fn failed_with(status: i32) -> GpuError {
    GpuError::vendor_call("NVAPI", i64::from(status))
}

fn said(item: &str, error: GpuError) -> ItemError {
    ItemError::new(item, error)
}

/// The platform packet of the development laptop as read on 2026-11-14.
fn laptop_packet() -> PlatformPacket {
    PlatformPacket {
        envelope_mw: Some(305_000),
        target_low_mw: Some(150_000),
        target_high_mw: Some(175_000),
        target_mw: Some(175_000),
    }
}

/// What the development laptop answered after a driver load: its policy
/// table (the board policy holds no limit of its own), no management
/// limit, 175 W enforced, and the platform packet.
fn laptop() -> PowerInputs {
    PowerInputs {
        policies: entries(&LAPTOP_POLICIES, &LAPTOP_CHANNELS),
        management: none(),
        enforced: Ok(175_000),
        platform: Ok(laptop_packet()),
    }
}

/// The same laptop with the board policy holding `limit_mw` of its own.
fn laptop_holding(limit_mw: u32) -> PowerInputs {
    let mut policies = LAPTOP_POLICIES;
    policies[2].limit = limit_mw;
    PowerInputs { policies: entries(&policies, &LAPTOP_CHANNELS), ..laptop() }
}

/// A card with a management limit and one board power policy that holds a
/// limit of its own, on a machine without a platform controller.
fn desktop() -> PowerInputs {
    let board = policy(0, 0, 0, 0, (100_000, 320_000, 400_000), 300_000);
    PowerInputs {
        policies: entries(&[board], &[(0, 1, 0xF5)]),
        management: Ok(280_000),
        enforced: Ok(270_000),
        platform: Err(PlatformUnavailable::NoController),
    }
}

/// The readings of a machine whose NVML gives no range and no default, as
/// a laptop's does not.
fn readings(inputs: &PowerInputs, set_calls: SetCalls) -> Partial<Vec<ControlReading>> {
    power_control_readings(none(), none(), inputs, set_calls)
}

/// The readings of a machine whose NVML gives a range and a default.
fn readings_with_nvml(inputs: &PowerInputs, set_calls: SetCalls) -> Partial<Vec<ControlReading>> {
    power_control_readings(Ok((120_000, 380_000)), Ok(330_000), inputs, set_calls)
}

/// The power limit's reading, and the platform power budget's when there
/// is one. There is never anything else, and never in another order.
fn split(read: &Partial<Vec<ControlReading>>) -> (ControlReading, Option<ControlReading>) {
    let (power, budget) = match read.value.as_slice() {
        [power] => (*power, None),
        [power, budget] => (*power, Some(*budget)),
        other => panic!("one or two readings: {other:?}"),
    };
    assert_eq!(power.id, POWER);
    assert!(budget.is_none_or(|budget| budget.id == BUDGET));
    (power, budget)
}

/// Minimum, default and maximum of the power limit's reading.
fn range(read: &Partial<Vec<ControlReading>>) -> (Option<i64>, Option<i64>, Option<i64>) {
    let (power, _) = split(read);
    (power.min, power.default, power.max)
}

#[test]
fn the_laptop_sets_its_power_limit_through_the_board_policy() {
    // After a driver load the policy holds no limit of its own: the control
    // reads its maximum, which is what a put-back writes.
    let read = readings(&laptop(), BOTH);
    assert!(read.is_complete(), "{:?}", read.errors);
    let power = ControlReading {
        id: POWER,
        min: Some(5_000),
        default: Some(150_000),
        max: Some(175_000),
        current: Some(175_000),
        writable: true,
    };
    // The controller reports no range for its budget; its GPU target is the
    // lowest envelope it keeps.
    let budget = ControlReading {
        id: BUDGET,
        min: Some(175_000),
        default: None,
        max: None,
        current: Some(305_000),
        writable: true,
    };
    // In the order they are written in.
    assert_eq!(read.value, [power, budget]);

    // Holding a limit of its own, the control reads that limit, below the
    // controller's target as above it.
    for own_mw in [170_000, 120_000, 175_000] {
        let read = readings(&laptop_holding(own_mw), BOTH);
        assert!(read.is_complete(), "{:?}", read.errors);
        let (power, budget) = split(&read);
        assert_eq!((power.current, power.writable), (Some(i64::from(own_mw)), true));
        // The budget does not depend on it.
        assert_eq!(budget.map(|b| (b.min, b.current)), Some((Some(175_000), Some(305_000))));
    }
}

#[test]
fn each_control_is_writable_through_its_own_set_call_alone() {
    let only_policy = SetCalls { policy: true, packet: false };
    let only_packet = SetCalls { policy: false, packet: true };
    let read = readings(&laptop_holding(170_000), only_policy);
    let (power, budget) = split(&read);
    assert_eq!((power.current, power.writable), (Some(170_000), true));
    assert_eq!(budget.map(|b| b.writable), Some(false));
    // Without the policy's set call the power limit shows the limit in
    // force, the lowest of its sources.
    let read = readings(&laptop_holding(170_000), only_packet);
    let (power, budget) = split(&read);
    assert_eq!((power.current, power.writable), (Some(170_000), false));
    assert_eq!(budget.map(|b| b.writable), Some(true));
}

#[test]
fn a_driver_without_the_set_calls_reads_both_controls_and_writes_neither() {
    let read = readings(&laptop(), NEITHER);
    assert!(read.is_complete(), "{:?}", read.errors);
    let (power, budget) = split(&read);
    // The limit in force is still shown: here the controller's target and
    // the enforced limit, equally low.
    assert_eq!((power.current, power.writable), (Some(175_000), false));
    assert_eq!(range(&read), (Some(5_000), Some(150_000), Some(175_000)));
    let budget = budget.expect("the envelope is read all the same");
    let budget = (budget.current, budget.min, budget.writable);
    assert_eq!(budget, (Some(305_000), Some(175_000), false));
}

#[test]
fn the_budgets_minimum_is_the_target_of_the_same_packet() {
    let lower = PlatformPacket { target_mw: Some(150_000), ..laptop_packet() };
    let inputs = PowerInputs { platform: Ok(lower), ..laptop_holding(170_000) };
    let (_, budget) = split(&readings(&inputs, BOTH));
    assert_eq!(budget.map(|b| b.min), Some(Some(150_000)));
    // A packet that grants no target gives no minimum, and nothing else
    // stands in for it.
    let no_target = PlatformPacket { target_mw: None, ..laptop_packet() };
    let inputs = PowerInputs { platform: Ok(no_target), ..laptop_holding(170_000) };
    let read = readings(&inputs, BOTH);
    assert!(read.is_complete(), "{:?}", read.errors);
    let budget = split(&read).1.expect("the envelope is there");
    let expected = ControlReading {
        id: BUDGET,
        min: None,
        default: None,
        max: None,
        current: Some(305_000),
        writable: true,
    };
    assert_eq!(budget, expected);
}

#[test]
fn a_machine_without_the_controller_has_no_budget() {
    use PlatformUnavailable::{NoController, NotOffered, SeveralGpus};
    for absent in [NoController, SeveralGpus(2), NotOffered] {
        let inputs = PowerInputs { platform: Err(absent.clone()), ..desktop() };
        let read = readings_with_nvml(&inputs, NEITHER);
        let (power, budget) = split(&read);
        // The power limit is read, from NVML, which is its lever and is not
        // built.
        let expected = ControlReading {
            id: POWER,
            min: Some(120_000),
            default: Some(330_000),
            max: Some(380_000),
            current: Some(280_000),
            writable: false,
        };
        assert_eq!(power, expected);
        assert_eq!(split(&readings_with_nvml(&inputs, BOTH)).0, expected);
        // The budget has no reading. The reason is an answer, not a
        // failure, in the sentence the capability gives, and nothing is
        // said about the power limit.
        assert_eq!(budget, None);
        let sentence = absent.to_string();
        let reason = GpuError::not_supported(sentence.as_str());
        assert_eq!(read.errors, [said("platform_envelope", reason)]);
        assert_eq!(platform_capability(Err(absent)).reason(), Some(sentence.as_str()));
    }

    // The laptop's numbers without its controller: a policy without a
    // limit of its own and no target is not tested, so it is read only, at
    // the limit in force.
    let inputs = PowerInputs { platform: Err(NoController), ..laptop() };
    let read = readings(&inputs, BOTH);
    assert_eq!((split(&read).0.current, split(&read).0.writable), (Some(175_000), false));
    let reason = read.error_for("platform_envelope").unwrap().to_string();
    let text = "not supported on this hardware: this machine has no platform power controller";
    assert_eq!(reason, text);
    // A policy that holds a limit of its own needs no controller.
    let inputs = PowerInputs { platform: Err(NoController), ..laptop_holding(160_000) };
    let read = readings(&inputs, BOTH);
    assert_eq!((split(&read).0.current, split(&read).0.writable), (Some(160_000), true));
}

#[test]
fn a_failed_packet_read_is_an_error_for_both_controls() {
    let unread = |inputs: PowerInputs| PowerInputs {
        platform: Err(PlatformUnavailable::ReadFailed(NvapiError::Other(-9))),
        ..inputs
    };
    let both = [said("power_limit", failed_with(-9)), said("platform_envelope", failed_with(-9))];

    // The board policy holds no limit of its own, and the target that would
    // make it the lever is not known: read only, at the limit in force.
    for set_calls in [BOTH, NEITHER] {
        let read = readings(&unread(laptop()), set_calls);
        let (power, budget) = split(&read);
        assert_eq!((power.current, power.writable), (Some(175_000), false));
        assert_eq!(range(&read), (Some(5_000), Some(150_000), Some(175_000)));
        assert_eq!(budget, None);
        assert_eq!(read.errors, both);
    }
    // A policy that holds a limit of its own is still the lever.
    let read = readings(&unread(laptop_holding(170_000)), BOTH);
    assert_eq!((split(&read).0.current, split(&read).0.writable), (Some(170_000), true));
    assert_eq!(read.errors, both);

    // When no other source answers either, the failed read is named once
    // for the power limit, among the sources that failed.
    let nothing = PowerInputs { enforced: Err(lost()), ..unread(laptop()) };
    for set_calls in [BOTH, NEITHER] {
        let read = readings(&nothing, set_calls);
        assert_eq!(split(&read).0.current, None);
        let expected = [
            said("power_limit", not_supported()),
            said("power_limit", failed_with(-9)),
            said("power_limit", lost()),
            said("platform_envelope", failed_with(-9)),
        ];
        assert_eq!(read.errors, expected);
    }
}

#[test]
fn a_policy_limit_that_could_not_be_read_is_shown_as_nothing_and_said() {
    let info = decode_policy_info(&info_buffer(&LAPTOP_POLICIES)).unwrap();
    let monitor = decode_monitor_info(&monitor_buffer(&LAPTOP_CHANNELS)).unwrap();
    let failed = failed_with(-5);
    let policies = policy_entries(&info, Ok(monitor), Some(Err(failed.clone())));
    let inputs = PowerInputs { policies, ..laptop() };
    let read = readings(&inputs, BOTH);
    let (power, budget) = split(&read);
    // Nothing stands in for the lever's own value, not even the target.
    assert_eq!((power.current, power.writable), (None, false));
    assert_eq!(range(&read), (Some(5_000), Some(150_000), Some(175_000)));
    assert_eq!(read.errors, [said("power_limit", failed)]);
    // The budget does not depend on it.
    assert_eq!(budget.map(|b| (b.current, b.writable)), Some((Some(305_000), true)));
}

#[test]
fn a_client_that_could_not_be_opened_is_an_error_for_both_controls() {
    use PlatformUnavailable::{NvapiNotLoaded, OpenFailed};
    let no_library = GpuError::LibraryUnavailable { library: "nvapi64.dll".into() };
    let cases = [
        (OpenFailed(NvapiError::Other(-9)), failed_with(-9)),
        (NvapiNotLoaded(NvapiError::LibraryUnavailable), no_library),
    ];
    for (why, failure) in cases {
        let inputs = PowerInputs { platform: Err(why), ..laptop() };
        let read = readings(&inputs, NEITHER);
        let (power, budget) = split(&read);
        // What the other sources give is still shown.
        assert_eq!((power.current, power.writable), (Some(175_000), false));
        assert_eq!(budget, None);
        let both = [said("power_limit", failure.clone()), said("platform_envelope", failure)];
        assert_eq!(read.errors, both);
    }
}

#[test]
fn where_nvml_reports_a_management_limit_the_policy_is_never_the_lever() {
    // NVML reports a management limit, the controller grants a target, and
    // the board policy holds a limit of its own.
    let inputs = PowerInputs { platform: Ok(laptop_packet()), ..desktop() };
    for set_calls in [BOTH, NEITHER] {
        let read = readings_with_nvml(&inputs, set_calls);
        assert!(read.is_complete(), "{:?}", read.errors);
        let (power, budget) = split(&read);
        // NVML's own value, and not writable: that lever is not built.
        assert_eq!((power.current, power.writable), (Some(280_000), false));
        // The budget is the controller's either way.
        let budget = budget.expect("the envelope is read all the same");
        assert_eq!((budget.current, budget.writable), (Some(305_000), set_calls.packet));
    }
}

#[test]
fn a_board_policy_with_its_own_limit_is_the_lever_where_nvml_reports_none() {
    let no_target = PlatformPacket { target_mw: None, ..laptop_packet() };
    let inputs = PowerInputs { management: none(), platform: Ok(no_target), ..desktop() };
    let read = readings(&inputs, BOTH);
    assert!(read.is_complete(), "{:?}", read.errors);
    let (power, budget) = split(&read);
    assert_eq!((power.current, power.writable), (Some(300_000), true));
    assert_eq!(range(&read), (Some(100_000), Some(320_000), Some(400_000)));
    let budget = budget.expect("the envelope is there");
    assert_eq!((budget.current, budget.writable), (Some(305_000), true));
}

#[test]
fn a_packet_without_an_envelope_gives_no_budget_reading_and_says_so() {
    let no_envelope = PlatformPacket { envelope_mw: None, ..laptop_packet() };
    let inputs = PowerInputs { platform: Ok(no_envelope), ..laptop() };
    for set_calls in [BOTH, NEITHER] {
        let read = readings(&inputs, set_calls);
        let (power, budget) = split(&read);
        assert_eq!((power.current, power.writable), (Some(175_000), set_calls.policy));
        assert_eq!(budget, None);
        let sentence = "the platform power controller reports no platform power budget right now";
        assert_eq!(read.errors, [said("platform_envelope", GpuError::other(sentence))]);
    }
}

#[test]
fn the_range_is_nvmls_and_the_board_policys_where_nvml_gives_none() {
    // The laptop: NVML has no range, policy 2 has.
    let read = readings(&laptop(), BOTH);
    assert_eq!(range(&read), (Some(5_000), Some(150_000), Some(175_000)));
    // NVML answers: its numbers win over the policy's.
    let read = readings_with_nvml(&desktop(), NEITHER);
    assert_eq!(range(&read), (Some(120_000), Some(330_000), Some(380_000)));
    assert!(read.error_for("power_limit").is_none());
    // Value by value: only what NVML lacks is taken from the policy.
    let read = power_control_readings(Ok((120_000, 380_000)), Err(lost()), &desktop(), NEITHER);
    assert_eq!(range(&read), (Some(120_000), Some(320_000), Some(380_000)));
    let read = power_control_readings(Err(lost()), Ok(330_000), &desktop(), NEITHER);
    assert_eq!(range(&read), (Some(100_000), Some(330_000), Some(400_000)));
    assert!(read.error_for("power_limit").is_none());

    // No range anywhere: nothing is made up, NVML's management limit is
    // still shown, and the reason comes under the control's name.
    let bare = PowerInputs { policies: Partial::complete(Vec::new()), ..desktop() };
    let read = readings(&bare, NEITHER);
    assert_eq!(range(&read), (None, None, None));
    assert_eq!(split(&read).0.current, Some(280_000));
    assert_eq!(read.error_for("power_limit"), Some(&not_supported()));
}

#[test]
fn the_range_is_always_the_one_the_limits_report() {
    let nvml: [(Result<(u32, u32), GpuError>, Result<u32, GpuError>); 4] = [
        (none(), none()),
        (Ok((120_000, 380_000)), Ok(330_000)),
        (Ok((120_000, 380_000)), Err(lost())),
        (Err(lost()), Ok(330_000)),
    ];
    let unread = PlatformUnavailable::ReadFailed(NvapiError::Other(-9));
    let machines = [
        laptop(),
        laptop_holding(170_000),
        desktop(),
        PowerInputs { platform: Err(unread), ..laptop() },
        PowerInputs { policies: Partial::complete(Vec::new()), ..laptop() },
    ];
    for inputs in &machines {
        for (nvml_range, nvml_default) in &nvml {
            let limits = power_limits(nvml_range.clone(), nvml_default.clone(), inputs).value;
            let expected = (
                limits.min_power_mw.map(i64::from),
                limits.default_power_mw.map(i64::from),
                limits.max_power_mw.map(i64::from),
            );
            let read = |set_calls| {
                power_control_readings(nvml_range.clone(), nvml_default.clone(), inputs, set_calls)
            };
            // Whatever the driver offers.
            assert_eq!(range(&read(BOTH)), expected);
            assert_eq!(range(&read(NEITHER)), expected);
        }
    }
}
