//! Tests of the power reading, the limits and the sample's limit. Everything
//! is built in memory: no test here needs an NVIDIA GPU.

use gt_core::power_policy::{PowerLimitSource, PowerPolicyRole};

use super::*;
use crate::nvapi::power::fixture::{
    info_buffer, limits_buffer, monitor_buffer, policy, Policy, LAPTOP_CHANNELS, LAPTOP_POLICIES,
};
use crate::nvapi::power::{decode_monitor_info, decode_policy_info, decode_policy_limits};

fn entries(policies: &[Policy], channels: &[(u32, i32, i32)]) -> Partial<Vec<PowerPolicyEntry>> {
    let info = decode_policy_info(&info_buffer(policies)).unwrap();
    let monitor = decode_monitor_info(&monitor_buffer(channels)).unwrap();
    let limits = decode_policy_limits(&limits_buffer(policies)).unwrap();
    policy_entries(&info, Ok(monitor), Some(Ok(limits)))
}

fn not_supported() -> GpuError {
    GpuError::from(crate::nvml::NvmlError::NotSupported)
}

/// An NVML read that answers "not supported", of whatever type.
fn none<T>() -> Result<T, GpuError> {
    Err(not_supported())
}

fn lost() -> GpuError {
    GpuError::DeviceNotFound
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

/// What the development laptop answered that day: its policy table, no
/// management limit, 175 W enforced, and the platform packet.
fn laptop() -> PowerInputs {
    PowerInputs {
        policies: entries(&LAPTOP_POLICIES, &LAPTOP_CHANNELS),
        management: Err(not_supported()),
        enforced: Ok(175_000),
        platform: Ok(laptop_packet()),
    }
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

pub(super) fn items(errors: &[ItemError]) -> Vec<&str> {
    errors.iter().map(|error| error.item.as_str()).collect()
}

#[test]
fn the_laptop_reads_its_limit_from_the_platform_controller() {
    let read = laptop().into_reading();
    assert!(read.is_complete(), "{:?}", read.errors);
    let reading = read.value;
    assert_eq!(reading.limit_mw, Some(175_000));
    assert_eq!(reading.limit_source, Some(PowerLimitSource::PlatformController));
    assert_eq!(reading.enforced_limit_mw, Some(175_000));
    let platform = PlatformPowerReading {
        envelope_mw: Some(305_000),
        target_mw: Some(175_000),
        target_low_mw: Some(150_000),
        target_high_mw: Some(175_000),
    };
    assert_eq!(reading.platform, Some(platform));
    assert_eq!(reading.policies.len(), 13);
    let board = reading.policy_with_role(PowerPolicyRole::TotalBoardPower).unwrap();
    assert_eq!((board.index, board.current_raw), (2, None));
    assert_eq!(reading.policy_with_role(PowerPolicyRole::BoardInputCurrent).unwrap().index, 9);
    assert_eq!(reading.policy_with_role(PowerPolicyRole::CoreRail).unwrap().index, 13);
    assert!(reading.policy_with_role(PowerPolicyRole::MemoryRail).is_none());
}

#[test]
fn the_limit_in_force_is_the_lowest_source_that_answers() {
    use PowerLimitSource as S;
    let limit = |inputs: PowerInputs| {
        let reading = inputs.into_reading().value;
        (reading.limit_mw, reading.limit_source)
    };
    // The desktop: management 280 W, the policy's own 300 W, enforced 270 W.
    // The GPU obeys the lowest of its limiters.
    assert_eq!(limit(desktop()), (Some(270_000), Some(S::Enforced)));
    let management_lowest = PowerInputs { enforced: Ok(290_000), ..desktop() };
    assert_eq!(limit(management_lowest), (Some(280_000), Some(S::Management)));
    // With a controller whose target is lower still.
    let with_controller = PowerInputs { platform: Ok(laptop_packet()), ..desktop() };
    assert_eq!(limit(with_controller), (Some(175_000), Some(S::PlatformController)));
    // A policy limit below the controller's target is the limit in force:
    // what the laptop showed on 2026-11-18 at 170 W, before the enforced
    // limit followed it down.
    let mut policies = LAPTOP_POLICIES;
    policies[2].limit = 170_000;
    let lowered = PowerInputs { policies: entries(&policies, &LAPTOP_CHANNELS), ..laptop() };
    assert_eq!(limit(lowered.clone()), (Some(170_000), Some(S::Policy)));
    // And once the enforced limit followed, the policy still comes first of
    // the two that are equally low.
    let followed = PowerInputs { enforced: Ok(170_000), ..lowered };
    assert_eq!(limit(followed), (Some(170_000), Some(S::Policy)));
    // The laptop after a driver load: the target and the enforced limit are
    // equally low, and the target comes first.
    assert_eq!(limit(laptop()), (Some(175_000), Some(S::PlatformController)));
    // A controller that grants no target does not answer.
    let no_target = PlatformPacket { target_mw: None, ..laptop_packet() };
    let no_target = PowerInputs { platform: Ok(no_target), ..laptop() };
    assert_eq!(limit(no_target), (Some(175_000), Some(S::Enforced)));
    // The board power policy's own limit alone.
    let policy_only = PowerInputs {
        management: Err(not_supported()),
        enforced: Err(not_supported()),
        ..desktop()
    };
    assert_eq!(limit(policy_only), (Some(300_000), Some(S::Policy)));
    // The enforced limit alone: the laptop's policy holds none.
    let no_controller = Err(PlatformUnavailable::NoController);
    let enforced_only = PowerInputs { platform: no_controller, ..laptop() };
    assert_eq!(limit(enforced_only), (Some(175_000), Some(S::Enforced)));
    // Nothing answers: no limit and no source, never a zero.
    let nothing = PowerInputs {
        enforced: Err(lost()),
        platform: Err(PlatformUnavailable::NoController),
        ..laptop()
    };
    assert_eq!(limit(nothing), (None, None));
}

#[test]
fn a_placeholder_or_a_policy_without_the_role_is_never_the_power_limit() {
    // The only policy on the board power channel is a placeholder.
    let placeholder = policy(0, 0, 0, 0, (1, 5_001_000, 5_001_000), 5_001_000);
    let inputs = PowerInputs {
        policies: entries(&[placeholder], &[(0, 1, 0xF5)]),
        management: Err(not_supported()),
        enforced: Ok(120_000),
        platform: Err(PlatformUnavailable::NoController),
    };
    assert_eq!(inputs.candidates().policy_mw, None);
    let reading = inputs.into_reading().value;
    let limit = (reading.limit_mw, reading.limit_source);
    assert_eq!(limit, (Some(120_000), Some(PowerLimitSource::Enforced)));
    // Two candidates: neither has the role, so neither is the limit.
    let twin = |index| policy(index, 0, 0, 0, (1, 100_000, 150_000), 100_000);
    let inputs = PowerInputs {
        policies: entries(&[twin(0), twin(1)], &[(0, 1, 0xF5)]),
        management: Err(not_supported()),
        enforced: Err(not_supported()),
        platform: Err(PlatformUnavailable::NoController),
    };
    assert_eq!(inputs.candidates(), PowerLimitCandidates::default());
}

#[test]
fn what_the_machine_does_not_have_is_not_an_error() {
    use PlatformUnavailable::{NoController, NotOffered, SeveralGpus};
    for absent in [NoController, SeveralGpus(2), NotOffered] {
        let read = PowerInputs { platform: Err(absent.clone()), ..laptop() }.into_reading();
        assert!(read.is_complete(), "{absent:?}: {:?}", read.errors);
        assert_eq!(read.value.platform, None);
        assert!(absent.error().is_none());
    }
    // NVML answering "not supported" for the management limit is an answer.
    assert!(laptop().into_reading().is_complete());
    let missing_export = GpuError::from(crate::nvml::NvmlError::FunctionUnavailable("f"));
    let read = PowerInputs { management: Err(missing_export), ..laptop() }.into_reading();
    assert!(read.is_complete());
}

#[test]
fn what_should_have_answered_and_did_not_is_an_error() {
    use PlatformUnavailable::{NvapiNotLoaded, OpenFailed, ReadFailed};
    let status = NvapiError::Other(-9);
    let failures =
        [NvapiNotLoaded(status.clone()), OpenFailed(status.clone()), ReadFailed(status.clone())];
    for failed in failures {
        let read = PowerInputs { platform: Err(failed), ..laptop() }.into_reading();
        assert_eq!(items(&read.errors), ["platform_controller"]);
        let expected = GpuError::vendor_call("NVAPI", -9);
        assert_eq!(read.error_for(PLATFORM_CONTROLLER_ITEM), Some(&expected));
        // The enforced limit then answers in the controller's place.
        assert_eq!(read.value.limit_source, Some(PowerLimitSource::Enforced));
    }
    let library = NvapiNotLoaded(NvapiError::LibraryUnavailable);
    let expected = GpuError::LibraryUnavailable { library: "nvapi64.dll".into() };
    assert_eq!(library.error(), Some(expected));

    // The enforced limit is always expected, so even "not supported" is said.
    let read = PowerInputs { enforced: Err(not_supported()), ..laptop() }.into_reading();
    assert_eq!(items(&read.errors), ["enforced_power_limit"]);
    assert_eq!(read.value.enforced_limit_mw, None);
    assert_eq!(read.value.limit_mw, Some(175_000));

    // A management limit that fails for another reason than "not supported".
    let read = PowerInputs { management: Err(lost()), ..laptop() }.into_reading();
    assert_eq!(items(&read.errors), ["management_power_limit"]);
    assert_eq!(read.error_for(MANAGEMENT_LIMIT_ITEM), Some(&lost()));
}

#[test]
fn errors_come_in_a_fixed_order_after_those_of_the_policies() {
    let mut policies = entries(&LAPTOP_POLICIES, &LAPTOP_CHANNELS);
    policies.push_error("monitor_info", lost());
    policies.push_error("policy_16", GpuError::other("something about policy 16"));
    let inputs = PowerInputs {
        policies,
        management: Err(lost()),
        enforced: Err(lost()),
        platform: Err(PlatformUnavailable::ReadFailed(NvapiError::Other(-1))),
    };
    let read = inputs.into_reading();
    let expected = [
        "monitor_info",
        "policy_16",
        "platform_controller",
        "enforced_power_limit",
        "management_power_limit",
    ];
    assert_eq!(items(&read.errors), expected);
    // The policies are still listed, and nothing is shown as zero.
    assert_eq!(read.value.policies.len(), 13);
    assert_eq!((read.value.limit_mw, read.value.limit_source), (None, None));
    assert_eq!((read.value.enforced_limit_mw, read.value.platform), (None, None));

    // No policy table at all: the one error for it, and the rest still read.
    let inputs = PowerInputs { policies: Partial::failed(POLICY_INFO_ITEM, lost()), ..laptop() };
    let read = inputs.into_reading();
    assert_eq!(items(&read.errors), ["policy_info"]);
    assert!(read.value.policies.is_empty());
    assert_eq!(read.value.limit_source, Some(PowerLimitSource::PlatformController));
}

#[test]
fn the_reasons_for_a_missing_platform_controller_read_as_plain_sentences() {
    use PlatformUnavailable::*;
    let status = NvapiError::Other(-9);
    let cases = [
        (NoController, "this machine has no platform power controller"),
        (
            SeveralGpus(2),
            "this machine has 2 NVIDIA GPUs, and the platform power controller does not say which \
             of them its values are about",
        ),
        (NotOffered, "this graphics driver does not offer the platform power controller's calls"),
        (
            NvapiNotLoaded(NvapiError::LibraryUnavailable),
            "nvapi64.dll did not load or start (nvapi64.dll is not available), so the platform \
             power controller cannot be asked",
        ),
        (
            OpenFailed(status.clone()),
            "the platform power controller could not be opened (NVAPI status -9)",
        ),
        (ReadFailed(status), "the platform power controller could not be read (NVAPI status -9)"),
    ];
    for (reason, sentence) in cases {
        assert_eq!(reason.to_string(), sentence);
        // It is also what the capability says.
        let state = platform_capability(Err(reason));
        assert_eq!(state.reason(), Some(sentence));
        assert!(!state.is_readable());
    }
    assert_eq!(platform_capability(Ok(())), CapabilityState::ReadOnly);
}

#[test]
fn the_platform_controller_is_asked_only_with_exactly_one_gpu() {
    use PlatformUnavailable::{OpenFailed, SeveralGpus};
    assert_eq!(only_one_gpu(1, Ok(1)), Ok(()));
    // Two, by either count.
    assert_eq!(only_one_gpu(2, Ok(2)), Err(SeveralGpus(2)));
    assert_eq!(only_one_gpu(2, Ok(1)), Err(SeveralGpus(2)));
    assert_eq!(only_one_gpu(1, Ok(3)), Err(SeveralGpus(3)));
    assert_eq!(only_one_gpu(2, Err(NvapiError::Other(-1))), Err(SeveralGpus(2)));
    // A count that cannot be confirmed is not "one".
    assert_eq!(only_one_gpu(1, Err(NvapiError::Other(-1))), Err(OpenFailed(NvapiError::Other(-1))));
    assert_eq!(only_one_gpu(1, Ok(0)), Err(OpenFailed(NvapiError::DeviceNotFound)));
    assert_eq!(only_one_gpu(0, Ok(1)), Err(OpenFailed(NvapiError::DeviceNotFound)));
    assert_eq!(only_one_gpu(0, Ok(0)), Err(OpenFailed(NvapiError::DeviceNotFound)));
}

#[test]
fn a_failed_open_says_what_the_machine_lacks() {
    use PlatformUnavailable::{NoController, NotOffered, OpenFailed};
    // Status -6 from the initialise: no platform controller to open.
    let no_device = crate::nvapi::map_status(-6).unwrap_err();
    assert_eq!(why_not_opened(no_device), NoController);
    assert_eq!(why_not_opened(NvapiError::FunctionUnavailable("f")), NotOffered);
    for other in [NvapiError::Other(-9), NvapiError::NoPermission, NvapiError::LibraryUnavailable] {
        assert_eq!(why_not_opened(other.clone()), OpenFailed(other));
    }
    // Without NVAPI nothing is opened, and the reason says so.
    let unloaded: Result<Nvapi, NvapiError> = Err(NvapiError::LibraryUnavailable);
    let why = open_platform(&unloaded, 1).err();
    assert_eq!(why, Some(PlatformUnavailable::NvapiNotLoaded(NvapiError::LibraryUnavailable)));
}

#[test]
fn the_range_is_nvmls_and_the_board_policys_where_nvml_gives_none() {
    let limits = |range, default, inputs: &PowerInputs| power_limits(range, default, inputs);
    // The laptop: NVML has no range, policy 2 has, the controller the limit.
    let read = limits(Err(not_supported()), Err(not_supported()), &laptop());
    assert!(read.is_complete(), "{:?}", read.errors);
    let expected = PowerLimits {
        min_power_mw: Some(5_000),
        default_power_mw: Some(150_000),
        max_power_mw: Some(175_000),
        current_power_mw: Some(175_000),
    };
    assert_eq!(read.value, expected);

    // NVML answers: its numbers win over the policy's. The limit in force
    // is the lowest source, here the enforced limit.
    let read = limits(Ok((120_000, 380_000)), Ok(330_000), &desktop());
    assert!(read.is_complete());
    let expected = PowerLimits {
        min_power_mw: Some(120_000),
        default_power_mw: Some(330_000),
        max_power_mw: Some(380_000),
        current_power_mw: Some(270_000),
    };
    assert_eq!(read.value, expected);

    // Value by value: only what NVML lacks is taken from the policy.
    let read = limits(Ok((120_000, 380_000)), Err(lost()), &desktop());
    assert!(read.is_complete(), "{:?}", read.errors);
    assert_eq!(read.value.default_power_mw, Some(320_000));
    assert_eq!((read.value.min_power_mw, read.value.max_power_mw), (Some(120_000), Some(380_000)));
    let read = limits(Err(lost()), Ok(330_000), &desktop());
    assert!(read.is_complete());
    assert_eq!((read.value.min_power_mw, read.value.max_power_mw), (Some(100_000), Some(400_000)));
    assert_eq!(read.value.default_power_mw, Some(330_000));
}

#[test]
fn a_power_limit_error_is_recorded_only_for_what_is_still_missing() {
    let item = CapabilityId::PowerLimit.as_str();
    let no_policies = || PowerInputs {
        policies: Partial::complete(Vec::new()),
        management: Err(not_supported()),
        enforced: Ok(170_000),
        platform: Err(PlatformUnavailable::NoController),
    };
    // No range anywhere: said once, although two NVML reads failed alike.
    let read = power_limits(Err(not_supported()), Err(not_supported()), &no_policies());
    assert_eq!(read.errors, [ItemError::new(item, not_supported())]);
    assert_eq!((read.value.min_power_mw, read.value.default_power_mw), (None, None));
    assert_eq!(read.value.current_power_mw, Some(170_000));

    // Only the default is missing: only its error.
    let read = power_limits(Ok((1, 2)), Err(lost()), &no_policies());
    assert_eq!(read.errors, [ItemError::new(item, lost())]);

    // A policy table that could not be read is a source that failed too.
    let unread = PowerInputs { policies: Partial::failed(POLICY_INFO_ITEM, lost()), ..no_policies() };
    let read = power_limits(Err(not_supported()), Err(not_supported()), &unread);
    assert_eq!(read.errors, [ItemError::new(item, not_supported()), ItemError::new(item, lost())]);
    // ... but says nothing when NVML gave the whole range.
    let read = power_limits(Ok((1, 3)), Ok(2), &unread);
    assert!(read.is_complete());

    // No limit in force from any source: every source that failed is named.
    let nothing = PowerInputs {
        policies: entries(&LAPTOP_POLICIES, &LAPTOP_CHANNELS),
        management: Err(not_supported()),
        enforced: Err(lost()),
        platform: Err(PlatformUnavailable::ReadFailed(NvapiError::Other(-9))),
    };
    let read = power_limits(Err(not_supported()), Err(not_supported()), &nothing);
    assert_eq!(read.value.current_power_mw, None);
    // The range is still the policy's, so nothing is said about the range.
    assert_eq!(read.value.max_power_mw, Some(175_000));
    let expected = [
        ItemError::new(item, not_supported()),
        ItemError::new(item, GpuError::vendor_call("NVAPI", -9)),
        ItemError::new(item, lost()),
    ];
    assert_eq!(read.errors, expected);

    // A machine that simply has none of it: one "not supported", which does
    // not keep a baseline from being stored.
    let bare = PowerInputs { enforced: Err(not_supported()), ..no_policies() };
    let read = power_limits(Err(not_supported()), Err(not_supported()), &bare);
    assert_eq!(read.value, PowerLimits::default());
    assert_eq!(read.errors, [ItemError::new(item, not_supported())]);
}

#[test]
fn a_sample_takes_the_lowest_of_the_sources_it_can_afford() {
    // A source alone.
    assert_eq!(sample_limit(Ok(280_000), None, Err(not_supported())), Ok(280_000));
    assert_eq!(sample_limit(Err(not_supported()), Some(175_000), Err(lost())), Ok(175_000));
    assert_eq!(sample_limit(Err(not_supported()), None, Ok(170_000)), Ok(170_000));
    // The enforced limit below the controller's target: a policy limit of
    // 170 W, which the sample does not read, shows through it.
    assert_eq!(sample_limit(Err(not_supported()), Some(175_000), Ok(170_000)), Ok(170_000));
    // The target below the enforced limit, and the management limit below
    // both.
    assert_eq!(sample_limit(Err(not_supported()), Some(150_000), Ok(175_000)), Ok(150_000));
    assert_eq!(sample_limit(Ok(120_000), Some(175_000), Ok(170_000)), Ok(120_000));
    // A failed source beside one that answers does not fail the sample.
    assert_eq!(sample_limit(Err(lost()), Some(175_000), Ok(170_000)), Ok(170_000));
    assert_eq!(sample_limit(Ok(280_000), None, Err(lost())), Ok(280_000));
    assert_eq!(sample_limit(Err(lost()), None, Ok(170_000)), Ok(170_000));
    // None answers: the errors of the two NVML reads, each once.
    let none = sample_limit(Err(not_supported()), None, Err(lost()));
    assert_eq!(none, Err(vec![not_supported(), lost()]));
    let same = sample_limit(Err(lost()), None, Err(lost()));
    assert_eq!(same, Err(vec![lost()]));
}

#[test]
fn the_policies_capability_needs_a_table_that_holds_a_policy() {
    assert_eq!(policies_capability(Ok(13)), CapabilityState::ReadOnly);
    assert_eq!(policies_capability(Ok(1)), CapabilityState::ReadOnly);
    assert_eq!(policies_capability(Ok(0)).reason(), Some("the driver reports no power policies"));
    let refused = GpuError::from(NvapiError::Other(-9));
    let state = policies_capability(Err(refused));
    assert_eq!(state.reason(), Some("NVAPI failed with vendor status -9"));
    let missing = GpuError::from(NvapiError::FunctionUnavailable("power policy info"));
    let state = policies_capability(Err(missing));
    assert_eq!(state.reason(), Some("not supported on this hardware: power policy info"));
    assert_eq!(OVERRIDE_NOT_BUILT, "not built yet");
}

#[test]
fn a_driver_with_another_buffer_version_does_not_hold_a_baseline_back() {
    let item = CapabilityId::PowerLimit.as_str();
    let laptop_without = |policy_read: GpuError| PowerInputs {
        policies: Partial::failed(POLICY_INFO_ITEM, policy_read),
        ..laptop()
    };
    // The driver refuses the version word of policy info: an answer that
    // will not change, so every error left is of the "not supported" kind,
    // which is what lets the engine store a baseline without the range.
    let refused = GpuError::from(NvapiError::VersionRefused("power policy info"));
    assert!(is_not_supported(&refused));
    let text = "not supported on this hardware: power policy info (this driver refused the \
                buffer version this build knows)";
    assert_eq!(refused.to_string(), text);
    let read = power_limits(none(), none(), &laptop_without(refused.clone()));
    let expected = [ItemError::new(item, not_supported()), ItemError::new(item, refused.clone())];
    assert_eq!(read.errors, expected);
    assert!(read.errors.iter().all(|e| is_not_supported(&e.error)));
    // The limit in force is still read, from the platform controller.
    assert_eq!(read.value.current_power_mw, Some(175_000));
    assert_eq!((read.value.min_power_mw, read.value.max_power_mw), (None, None));
    // It is also the reason the capability gives.
    assert_eq!(policies_capability(Err(refused)).reason(), Some(text));

    // Any other vendor status may be gone on the next try, and stays a failure.
    let failed = GpuError::from(NvapiError::Other(-1));
    let read = power_limits(none(), none(), &laptop_without(failed.clone()));
    assert_eq!(read.errors, [ItemError::new(item, not_supported()), ItemError::new(item, failed)]);
    assert!(!read.errors.iter().all(|e| is_not_supported(&e.error)));
}
