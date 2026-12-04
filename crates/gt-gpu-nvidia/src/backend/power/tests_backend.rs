//! Tests of a whole backend whose vendor libraries did not load: how the
//! readings, the limits and the capabilities are wired to the power rules.
//! They touch no hardware.

use gt_core::backend::GpuBackend;

use super::tests::items;
use super::*;

/// A backend whose two libraries did not load. `platform` is why it has no
/// platform controller client. It touches no hardware.
fn without_libraries(platform: PlatformUnavailable) -> NvidiaBackend {
    let libs = Libs {
        platform: Err(platform),
        nvml: Err(crate::nvml::NvmlError::LibraryUnavailable),
        nvapi: Err(NvapiError::LibraryUnavailable),
    };
    NvidiaBackend::new(std::sync::Arc::new(crate::backend::Shared::new(libs)), 0, None)
}

#[test]
fn a_backend_without_its_libraries_explains_everything_and_shows_no_zero() {
    use CapabilityId as C;
    let not_loaded = PlatformUnavailable::NvapiNotLoaded(NvapiError::LibraryUnavailable);
    let b = without_libraries(not_loaded.clone());
    let id = b.id().clone();
    let nvml = GpuError::LibraryUnavailable { library: "nvml.dll".into() };
    let nvapi = GpuError::LibraryUnavailable { library: "nvapi64.dll".into() };

    let power = b.read_power(&id);
    assert!(power.value.is_empty());
    let expected =
        ["policy_info", "platform_controller", "enforced_power_limit", "management_power_limit"];
    assert_eq!(items(&power.errors), expected);
    assert_eq!(power.error_for(POLICY_INFO_ITEM), Some(&nvapi));
    assert_eq!(power.error_for(PLATFORM_CONTROLLER_ITEM), Some(&nvapi));
    assert_eq!(power.error_for(ENFORCED_LIMIT_ITEM), Some(&nvml));
    assert_eq!(power.error_for(MANAGEMENT_LIMIT_ITEM), Some(&nvml));

    // A sample says once why it has no limit, and why it has no budget.
    let sample = b.sample(&id, 7);
    assert_eq!((sample.value.power_limit_mw, sample.value.platform_power_budget), (None, None));
    let said = |item: &str| -> Vec<GpuError> {
        sample.errors.iter().filter(|e| e.item == item).map(|e| e.error.clone()).collect()
    };
    assert_eq!(said("power_limit"), [nvml.clone()]);
    assert_eq!(said("platform_power_budget"), [nvapi.clone()]);

    // The limits name each source that failed, once.
    let limits = b.read_limits(&id);
    assert_eq!(limits.value.power, None);
    let said: Vec<&GpuError> =
        limits.errors.iter().filter(|e| e.item == "power_limit").map(|e| &e.error).collect();
    assert_eq!(said, [&nvml, &nvapi]);

    let caps = b.capabilities(&id).value;
    assert_eq!(caps.len(), C::GPU.len());
    let reason = |id| caps.state(id).and_then(CapabilityState::reason).map(str::to_owned);
    assert_eq!(reason(C::PlatformPowerBudget), Some(not_loaded.to_string()));
    assert_eq!(reason(C::PowerPolicies), Some(nvapi.to_string()));
    // The override is as readable as the driver key, which needs the
    // adapter Windows lists; this backend has none.
    let no_adapter = Some("the display adapter was not found".to_owned());
    assert_eq!(reason(C::PowerCeilingOverride), no_adapter);
    assert_eq!(reason(C::ExternalModifications), no_adapter);
    assert_eq!(reason(C::PowerLimit), Some(nvml.to_string()));
}

#[test]
fn a_machine_without_a_platform_controller_is_not_told_about_one_in_every_reading() {
    let b = without_libraries(PlatformUnavailable::NoController);
    let id = b.id().clone();
    let power = b.read_power(&id);
    assert_eq!(items(&power.errors), ["policy_info", "enforced_power_limit", "management_power_limit"]);
    let sample = b.sample(&id, 7);
    assert!(sample.error_for("platform_power_budget").is_none());
    assert_eq!(sample.value.platform_power_budget, None);
    let caps = b.capabilities(&id).value;
    let state = caps.state(CapabilityId::PlatformPowerBudget).unwrap();
    assert_eq!(state.reason(), Some("this machine has no platform power controller"));
}
