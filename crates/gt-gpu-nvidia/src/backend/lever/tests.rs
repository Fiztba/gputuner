//! Tests of the power limit's lever: what the control reads, whether it can
//! be written, and how a write is planned. Everything is built in memory:
//! no test here needs an NVIDIA GPU, and none reads or writes one.

use super::*;
use crate::backend::policies::policy_entries;
use crate::backend::power::PlatformUnavailable;
use crate::nvapi::platform::PlatformPacket;
use crate::nvapi::power::fixture::{
    info_buffer, limits_buffer, monitor_buffer, write_limit_record, Policy, LAPTOP_CHANNELS,
    LAPTOP_POLICIES,
};
use crate::nvapi::power::{decode_monitor_info, decode_policy_info, decode_policy_limits, NO_LIMIT};
use crate::nvml::NvmlError;

fn not_supported() -> GpuError {
    GpuError::from(NvmlError::NotSupported)
}

fn lost() -> GpuError {
    GpuError::DeviceNotFound
}

/// The laptop's table with the `total_board_power` policy (index 2)
/// holding `board_limit` and reporting `range`.
fn laptop_policies(board_limit: u32, range: (u32, u32, u32)) -> Vec<Policy> {
    let mut policies = LAPTOP_POLICIES.to_vec();
    policies[2] = Policy { limit: board_limit, range, ..policies[2] };
    policies
}

fn entries(policies: &[Policy]) -> Partial<Vec<PowerPolicyEntry>> {
    let info = decode_policy_info(&info_buffer(policies)).unwrap();
    let monitor = decode_monitor_info(&monitor_buffer(&LAPTOP_CHANNELS)).unwrap();
    let limits = decode_policy_limits(&limits_buffer(policies)).unwrap();
    policy_entries(&info, Ok(monitor), Some(Ok(limits)))
}

/// The laptop's table whose limits read failed with `error`.
fn limits_unread(error: GpuError) -> Partial<Vec<PowerPolicyEntry>> {
    let info = decode_policy_info(&info_buffer(&LAPTOP_POLICIES)).unwrap();
    let monitor = decode_monitor_info(&monitor_buffer(&LAPTOP_CHANNELS)).unwrap();
    policy_entries(&info, Ok(monitor), Some(Err(error)))
}

/// The laptop's table whose limits buffer holds a record of another type
/// for the board policy.
fn board_record_refused() -> Partial<Vec<PowerPolicyEntry>> {
    let info = decode_policy_info(&info_buffer(&LAPTOP_POLICIES)).unwrap();
    let monitor = decode_monitor_info(&monitor_buffer(&LAPTOP_CHANNELS)).unwrap();
    let mut buf = limits_buffer(&LAPTOP_POLICIES);
    let other_type = Policy { policy_type: 0x0E, limit: 170_000, ..LAPTOP_POLICIES[2] };
    write_limit_record(&mut buf, &other_type);
    let limits = decode_policy_limits(&buf).unwrap();
    policy_entries(&info, Ok(monitor), Some(Ok(limits)))
}

fn laptop_packet() -> PlatformPacket {
    PlatformPacket {
        envelope_mw: Some(305_000),
        target_low_mw: Some(150_000),
        target_high_mw: Some(175_000),
        target_mw: Some(175_000),
    }
}

/// The development laptop: no management limit, 175 W enforced, the
/// packet, and its table with the board policy holding `board_limit`.
fn laptop(board_limit: u32) -> PowerInputs {
    PowerInputs {
        policies: entries(&laptop_policies(board_limit, (5_000, 150_000, 175_000))),
        management: Err(not_supported()),
        enforced: Ok(175_000),
        platform: Ok(laptop_packet()),
    }
}

/// The platform controller's GPU target on the laptop, as a write plan
/// takes it.
const TARGET: Option<u32> = Some(175_000);

/// The write of the power limit `limit_mw` through the laptop's board
/// policy (index 2, type 0).
fn power_write(limit_mw: u32) -> PolicyWrite {
    PolicyWrite { control: ControlId::PowerLimit, index: 2, policy_type: 0, limit: limit_mw }
}

fn state(current_mw: Option<u32>, writable: bool) -> PowerLimitState {
    PowerLimitState { current_mw, writable, unread: None }
}

#[test]
fn a_policy_that_holds_a_limit_of_its_own_is_the_lever_and_reads_it() {
    // As the laptop's board policy did on 2026-11-18 after the probe.
    assert_eq!(power_limit_state(&laptop(175_000), true), state(Some(175_000), true));
    // Its own limit, whatever the other sources say: the enforced limit and
    // the controller's target are above it here, or below.
    assert_eq!(power_limit_state(&laptop(170_000), true), state(Some(170_000), true));
    let inputs = PowerInputs { enforced: Ok(120_000), ..laptop(170_000) };
    assert_eq!(power_limit_state(&inputs, true), state(Some(170_000), true));
    // Also without a platform controller.
    let no_controller = Err(PlatformUnavailable::NoController);
    let inputs = PowerInputs { platform: no_controller, ..laptop(160_000) };
    assert_eq!(power_limit_state(&inputs, true), state(Some(160_000), true));
}

#[test]
fn a_policy_without_a_limit_of_its_own_reads_its_maximum_beside_a_controller_target() {
    // After a driver load: no limit of its own, the controller's target read.
    assert_eq!(power_limit_state(&laptop(NO_LIMIT), true), state(Some(175_000), true));
    // It is the policy's maximum, not the target, that it reads.
    let policies = entries(&laptop_policies(NO_LIMIT, (5_000, 150_000, 200_000)));
    let inputs = PowerInputs { policies, ..laptop(NO_LIMIT) };
    assert_eq!(power_limit_state(&inputs, true), state(Some(200_000), true));
}

#[test]
fn a_policy_without_a_limit_of_its_own_and_no_target_is_read_only() {
    // The arrangement that has not been tested: no controller at all.
    for absent in [PlatformUnavailable::NoController, PlatformUnavailable::SeveralGpus(2)] {
        let inputs = PowerInputs { platform: Err(absent), ..laptop(NO_LIMIT) };
        // The limit in force: here the enforced one.
        assert_eq!(power_limit_state(&inputs, true), state(Some(175_000), false));
    }
    // A controller whose packet grants no target, or could not be read.
    let no_target = PlatformPacket { target_mw: None, ..laptop_packet() };
    let inputs = PowerInputs { platform: Ok(no_target), ..laptop(NO_LIMIT) };
    assert_eq!(power_limit_state(&inputs, true), state(Some(175_000), false));
    let unread = PlatformUnavailable::ReadFailed(crate::nvapi::NvapiError::Other(-9));
    let inputs = PowerInputs { platform: Err(unread), ..laptop(NO_LIMIT) };
    assert_eq!(power_limit_state(&inputs, true), state(Some(175_000), false));
}

#[test]
fn a_policy_whose_limit_could_not_be_read_reads_nothing() {
    // The limits read failed.
    let inputs = PowerInputs { policies: limits_unread(lost()), ..laptop(175_000) };
    let expected = PowerLimitState { current_mw: None, writable: false, unread: Some(lost()) };
    assert_eq!(power_limit_state(&inputs, true), expected);
    // Its record was refused: nothing stands in, not even the target.
    let inputs = PowerInputs { policies: board_record_refused(), ..laptop(175_000) };
    let read = power_limit_state(&inputs, true);
    assert_eq!((read.current_mw, read.writable), (None, false));
    let text = read.unread.expect("why it was not read").to_string();
    assert!(text.contains("type 0x0e") && text.contains("not used"), "{text}");
    // Without the set call the policy is no lever, and the limit in force
    // is shown.
    let inputs = PowerInputs { policies: limits_unread(lost()), ..laptop(175_000) };
    assert_eq!(power_limit_state(&inputs, false), state(Some(175_000), false));
}

#[test]
fn without_the_set_call_there_is_no_lever_and_the_limit_in_force_is_shown() {
    for board_limit in [170_000, NO_LIMIT] {
        let read = power_limit_state(&laptop(board_limit), false);
        // The lowest source that answered.
        let in_force = board_limit.min(175_000);
        assert_eq!(read, state(Some(in_force), false), "{board_limit}");
    }
}

#[test]
fn nvml_is_the_lever_where_it_reports_a_management_limit() {
    // The lever that is not built: read only, at NVML's own value.
    let inputs = PowerInputs { management: Ok(280_000), ..laptop(170_000) };
    assert_eq!(power_limit_state(&inputs, true), state(Some(280_000), false));
    assert_eq!(power_limit_state(&inputs, false), state(Some(280_000), false));
    // NVML that failed for another reason: whether it is the lever is not
    // known, so nothing is written, and the limit in force is shown.
    let inputs = PowerInputs { management: Err(lost()), ..laptop(170_000) };
    assert_eq!(power_limit_state(&inputs, true), state(Some(170_000), false));
}

#[test]
fn a_placeholder_or_a_policy_in_another_unit_is_no_lever() {
    // On the board power channel, a placeholder gets no role.
    let placeholder = entries(&laptop_policies(5_001_000, (1, 5_001_000, 5_001_000)));
    assert!(board_policy(&placeholder.value).is_none());
    let inputs = PowerInputs { policies: placeholder, ..laptop(NO_LIMIT) };
    assert_eq!(power_limit_state(&inputs, true), state(Some(175_000), false));
    // In milliamperes it gets no such role either.
    let mut policies = laptop_policies(170_000, (5_000, 150_000, 175_000));
    policies[2].unit = 1;
    let other_unit = entries(&policies);
    assert!(board_policy(&other_unit.value).is_none());
    let inputs = PowerInputs { policies: other_unit, ..laptop(NO_LIMIT) };
    assert_eq!(power_limit_state(&inputs, true), state(Some(175_000), false));

    // Whatever gave it the role: a lever is only ever a real power limit
    // with a range.
    let board = *board_policy(&laptop(170_000).policies.value).unwrap();
    let lever = PolicyLever { index: 2, policy_type: 0, min: 5_000, max: 175_000 };
    assert_eq!(POWER_LIMIT.lever(&board), Some(lever));
    let cases = [
        PowerPolicyEntry { unit: PowerPolicyUnit::Milliampere, ..board },
        PowerPolicyEntry { unit: PowerPolicyUnit::Other, ..board },
        PowerPolicyEntry { placeholder: true, ..board },
        PowerPolicyEntry { min_raw: None, ..board },
        PowerPolicyEntry { max_raw: None, ..board },
        PowerPolicyEntry { role: PowerPolicyRole::CoreRail, ..board },
    ];
    for entry in cases {
        assert_eq!(POWER_LIMIT.lever(&entry), None, "{entry:?}");
    }
}

#[test]
fn no_table_means_no_lever() {
    let inputs = PowerInputs { policies: Partial::failed(POLICY_INFO_ITEM, lost()), ..laptop(0) };
    assert_eq!(power_limit_state(&inputs, true), state(Some(175_000), false));
    let inputs = PowerInputs { policies: Partial::complete(Vec::new()), ..laptop(0) };
    assert_eq!(power_limit_state(&inputs, true), state(Some(175_000), false));
}

#[test]
fn a_write_within_the_policys_range_is_planned_with_its_index_and_type() {
    let policies = laptop(NO_LIMIT).policies;
    let none = Err(not_supported());
    for limit_mw in [5_000, 150_000, 170_000, 175_000] {
        let planned = plan_policy_write(limit_mw, &none, &policies, true, TARGET);
        assert_eq!(planned, Ok(power_write(limit_mw)));
    }
}

#[test]
fn a_write_outside_the_policys_range_is_refused() {
    let policies = laptop(175_000).policies;
    let none = Err(not_supported());
    for limit_mw in [0, 1, 4_999, 175_001, 250_000, u32::MAX] {
        let refused = plan_policy_write(limit_mw, &none, &policies, true, TARGET).unwrap_err();
        assert!(matches!(refused, GpuError::InvalidArgument { .. }), "{limit_mw}: {refused}");
    }
    let refused = plan_policy_write(176_000, &none, &policies, true, TARGET).unwrap_err();
    let text = "invalid argument: a power limit of 176.0 W is outside the range of 5.0 W to \
                175.0 W that the graphics driver reports now";
    assert_eq!(refused.to_string(), text);
}

#[test]
fn a_write_without_the_lever_is_refused_with_the_reason() {
    let policies = laptop(175_000).policies;
    let none: Result<u32, GpuError> = Err(not_supported());
    let reason = |error: GpuError| match error {
        GpuError::NotSupported { what } => what,
        other => panic!("not supported: {other}"),
    };
    // NVML is the lever.
    let refused = plan_policy_write(170_000, &Ok(280_000), &policies, true, TARGET).unwrap_err();
    assert_eq!(reason(refused), NVML_LEVER);
    // The driver does not offer the call.
    let refused = plan_policy_write(170_000, &none, &policies, false, TARGET).unwrap_err();
    assert_eq!(reason(refused), NO_POLICY_SET_CALL);
    // No such policy: a table without one, or none at all.
    let mut no_board = LAPTOP_POLICIES.to_vec();
    no_board.remove(2);
    for table in [entries(&no_board), Partial::complete(Vec::new())] {
        let refused = plan_policy_write(170_000, &none, &table, true, TARGET).unwrap_err();
        assert_eq!(reason(refused), NO_BOARD_POLICY);
    }
    // A policy that holds the role and is no power limit with a range.
    let board = *board_policy(&policies.value).unwrap();
    let odd = PowerPolicyEntry { max_raw: None, ..board };
    let refused = plan_policy_write(170_000, &none, &Partial::complete(vec![odd]), true, TARGET);
    assert_eq!(reason(refused.unwrap_err()), NOT_A_POWER_LIMIT);

    // The sentences, as the user reads them.
    let text = "not supported on this hardware: NVML reports a power management limit for this \
                GPU, and setting the power limit through NVML is not built yet";
    assert_eq!(GpuError::not_supported(NVML_LEVER).to_string(), text);
    let text = "not supported on this hardware: this graphics driver does not offer the call \
                that sets a power policy's limit";
    assert_eq!(GpuError::not_supported(NO_POLICY_SET_CALL).to_string(), text);
}

#[test]
fn a_read_that_failed_is_passed_on_as_it_is() {
    let policies = laptop(175_000).policies;
    // NVML's management limit could not be read: whether NVML is the lever
    // is not known.
    let refused = plan_policy_write(170_000, &Err(lost()), &policies, true, TARGET);
    assert_eq!(refused, Err(lost()));
    // The table could not be read, so the policy was not found.
    let none = Err(not_supported());
    let table = Partial::failed(POLICY_INFO_ITEM, lost());
    assert_eq!(plan_policy_write(170_000, &none, &table, true, TARGET), Err(lost()));
    let info = decode_policy_info(&info_buffer(&LAPTOP_POLICIES)).unwrap();
    let no_monitor = policy_entries(&info, Err(GpuError::other("monitor")), None);
    let refused = plan_policy_write(170_000, &none, &no_monitor, true, TARGET);
    assert_eq!(refused, Err(GpuError::other("monitor")));
    // The policy's own limit could not be read: what the lever holds is not
    // known, and nothing is planned on a guess.
    let unread = limits_unread(lost());
    assert_eq!(plan_policy_write(170_000, &none, &unread, true, TARGET), Err(lost()));
    let refused = plan_policy_write(170_000, &none, &board_record_refused(), true, TARGET);
    assert!(refused.is_err(), "{refused:?}");
}

#[test]
fn a_policy_without_a_limit_of_its_own_is_written_only_beside_a_controller_target() {
    let none = Err(not_supported());
    let policies = laptop(NO_LIMIT).policies;
    // Beside the controller's target: the arrangement of the laptop.
    let planned = plan_policy_write(170_000, &none, &policies, true, TARGET);
    assert_eq!(planned, Ok(power_write(170_000)));
    // Without one, the write is refused, as the reading says it would be.
    let refused = plan_policy_write(170_000, &none, &policies, true, None).unwrap_err();
    assert_eq!(refused, GpuError::not_supported(NO_LIMIT_UNTESTED));
    let inputs = PowerInputs { platform: Err(PlatformUnavailable::NoController), ..laptop(NO_LIMIT) };
    assert!(!power_limit_state(&inputs, true).writable);
    // A policy that holds a limit of its own needs no controller.
    let own = laptop(175_000).policies;
    let planned = plan_policy_write(170_000, &none, &own, true, None);
    assert_eq!(planned, Ok(power_write(170_000)));
}
