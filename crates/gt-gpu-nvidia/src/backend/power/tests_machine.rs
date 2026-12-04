//! Tests that ask the hardware of this machine, read-only. Each holds
//! whatever is fitted, and trivially where there is no NVIDIA GPU.

use gt_core::backend::GpuBackend;
use gt_core::identity::GpuId;
use gt_core::power_policy::PowerPolicyRole;

use super::*;

#[test]
fn the_power_reading_of_this_machine_is_consistent() {
    for b in NvidiaBackend::open_all() {
        let read = b.read_power(b.id());
        let reading = &read.value;
        assert_eq!(reading.limit_mw.is_some(), reading.limit_source.is_some());
        // Table order, each index once, and never index 255.
        assert!(reading.policies.windows(2).all(|pair| pair[0].index < pair[1].index));
        assert!(reading.policies.iter().all(|policy| policy.index < 255));
        for policy in &reading.policies {
            if policy.role != PowerPolicyRole::Other {
                assert!(!policy.placeholder, "policy {} has a role", policy.index);
                assert!(policy.monitor_kind.is_some(), "policy {} has a role", policy.index);
                let same = reading.policies.iter().filter(|other| other.role == policy.role);
                assert_eq!(same.count(), 1, "role {:?}", policy.role);
            }
            // The range is always the table's own.
            let range = [policy.min_raw, policy.default_raw, policy.max_raw];
            assert!(range.iter().all(Option::is_some), "policy {}", policy.index);
        }
        // Without a table there is an error that says why, or none exists.
        if reading.policies.is_empty() && read.error_for(POLICY_INFO_ITEM).is_none() {
            assert!(!b.capabilities(b.id()).value.is_readable(CapabilityId::PowerPolicies));
        }
        // Whatever is missing is either explained or simply not there.
        if reading.enforced_limit_mw.is_none() {
            assert!(read.error_for(ENFORCED_LIMIT_ITEM).is_some());
        }
        // A foreign GPU id is refused before anything is read.
        let other = b.read_power(&GpuId::new("someone-else"));
        assert!(other.value.is_empty());
        assert_eq!(other.error_for("power"), Some(&GpuError::DeviceNotFound));
    }
}

#[test]
fn the_capabilities_of_this_machine_name_every_id_and_agree_with_the_readings() {
    use CapabilityId as C;
    for b in NvidiaBackend::open_all() {
        let caps = b.capabilities(b.id()).value;
        assert_eq!(caps.len(), C::GPU.len());
        assert!(caps.iter().all(|capability| !capability.state.is_writable()));
        let state = |id| caps.state(id).unwrap();
        // The override can be read exactly when the driver key can.
        assert_eq!(state(C::PowerCeilingOverride), state(C::ExternalModifications));

        // The platform power budget is readable exactly when a sample has it.
        let sample = b.sample(b.id(), 0);
        let budget = sample.value.platform_power_budget;
        assert_eq!(budget.is_some(), state(C::PlatformPowerBudget).is_readable());
        let reading = b.read_power(b.id());
        assert_eq!(reading.value.platform.is_some(), budget.is_some());
        if let (Some(budget), Some(platform)) = (budget, reading.value.platform) {
            assert_eq!(budget.envelope_mw.is_some(), platform.envelope_mw.is_some());
        }
        // The client is open on a machine with exactly one NVIDIA GPU only.
        let open = b.lock().platform.is_ok();
        assert!(!open || NvidiaBackend::open_all().len() == 1);
        assert!(open || state(C::PlatformPowerBudget).reason().is_some_and(|r| !r.is_empty()));

        // The policy table is readable exactly when it holds a policy.
        let listed = !reading.value.policies.is_empty();
        assert_eq!(listed, state(C::PowerPolicies).is_readable());
        // The power limit is readable when the limits came out whole.
        let limits = b.read_limits(b.id());
        if state(C::PowerLimit).is_readable() {
            let power = limits.value.power.expect("a readable power limit has values");
            assert!(power.min_power_mw <= power.default_power_mw);
            assert!(power.default_power_mw <= power.max_power_mw);
            assert!(power.current_power_mw.is_some() && power.min_power_mw.is_some());
            assert!(sample.value.power_limit_mw.is_some());
        } else {
            let item = C::PowerLimit.as_str();
            let said = sample.error_for(item).or(limits.error_for(item));
            assert!(said.is_some());
        }
    }
}

#[test]
fn a_backend_opened_on_one_thread_reads_the_same_on_another() {
    let backends = NvidiaBackend::open_all();
    let platform = |b: &NvidiaBackend| b.read_power(b.id()).value.platform.is_some();
    let here: Vec<bool> = backends.iter().map(platform).collect();
    // Read on a second thread, and drop the backends on a third.
    let (there, backends) = std::thread::spawn(move || {
        let there: Vec<bool> = backends.iter().map(platform).collect();
        (there, backends)
    })
    .join()
    .unwrap();
    assert_eq!(here, there);
    std::thread::spawn(move || drop(backends)).join().unwrap();
}

#[test]
fn a_second_set_of_libraries_does_not_take_the_first_ones_client_away() {
    let first = NvidiaBackend::open_all();
    let platform = |set: &[NvidiaBackend]| -> Vec<bool> {
        set.iter().map(|b| b.sample(b.id(), 0).value.platform_power_budget.is_some()).collect()
    };
    let before = platform(&first);
    // A discovery that is repeated opens the libraries again and drops them.
    let second = NvidiaBackend::open_all();
    assert_eq!(platform(&second), before);
    drop(second);
    assert_eq!(platform(&first), before);
}
