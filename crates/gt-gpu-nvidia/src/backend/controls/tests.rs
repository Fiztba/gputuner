//! Tests of the controls: the temperature limit's reading, what this
//! machine reads, and how a write is refused.
//!
//! No test here writes anything. This machine's backends are only read.
//! `write_control` is only ever called on a backend that was built without
//! its vendor libraries, which has nothing it could call: it shows the
//! refusals, and they come before any call would be made. The refusals that
//! need a policy table are tried from pure inputs in `backend::lever`.

use std::cell::Cell;
use std::sync::Arc;

use gt_core::backend::GpuBackend;
use gt_core::capability::CapabilityId;
use gt_core::identity::GpuId;

use super::*;
use crate::backend::Libs;
use crate::nvapi::platform::{PacketBuffer, PacketRefusal};
use crate::nvapi::power::PolicyLimitRefusal;
use crate::nvml::NvmlError;

const INFO: ThermalPolicyInfo =
    ThermalPolicyInfo { min_mc: 75_000, default_mc: 87_000, max_mc: 90_000 };

/// A backend whose two libraries did not load, so that it can make no
/// vendor call at all. `platform` is why it has no platform controller
/// client. It touches no hardware.
fn without_libraries(platform: PlatformUnavailable) -> NvidiaBackend {
    let libs = Libs {
        platform: Err(platform),
        nvml: Err(NvmlError::LibraryUnavailable),
        nvapi: Err(NvapiError::LibraryUnavailable),
    };
    NvidiaBackend::new(Arc::new(crate::backend::Shared::new(libs)), 0, None)
}

fn power_limit(power_limit_mw: u32) -> TuningValues {
    TuningValues { power_limit_mw: Some(power_limit_mw), ..TuningValues::default() }
}

/// Each current limit alone, at `limit_ma`.
fn each_current(limit_ma: u32) -> [TuningValues; 3] {
    let none = TuningValues::default();
    [
        TuningValues { core_rail_current_limit_ma: Some(limit_ma), ..none },
        TuningValues { input_current_limit_ma: Some(limit_ma), ..none },
        TuningValues { memory_rail_current_limit_ma: Some(limit_ma), ..none },
    ]
}

fn budget(platform_envelope_mw: u32) -> TuningValues {
    TuningValues { platform_envelope_mw: Some(platform_envelope_mw), ..TuningValues::default() }
}

#[test]
fn the_reading_carries_range_default_and_current() {
    let read = temp_limit_reading(Ok(INFO), Ok(84_000), true);
    assert!(read.is_complete());
    let expected = ControlReading {
        id: ControlId::GpuTempLimit,
        min: Some(75_000),
        default: Some(87_000),
        max: Some(90_000),
        current: Some(84_000),
        writable: true,
    };
    assert_eq!(read.value, [expected]);
}

#[test]
fn a_read_that_failed_leaves_none_and_says_why() {
    let lost = GpuError::DeviceNotFound;
    let no_range = temp_limit_reading(Err(lost.clone()), Ok(87_000), true);
    let [reading] = &no_range.value[..] else { panic!("one reading") };
    assert_eq!((reading.min, reading.default, reading.max), (None, None, None));
    assert_eq!(reading.current, Some(87_000));
    assert_eq!(no_range.error_for("gpu_temp_limit"), Some(&lost));

    let no_current = temp_limit_reading(Ok(INFO), Err(lost.clone()), false);
    let [reading] = &no_current.value[..] else { panic!("one reading") };
    assert_eq!((reading.min, reading.current), (Some(75_000), None));
    assert!(!reading.writable);

    // Nothing is ever replaced by zero, and both failures are kept.
    let nothing = temp_limit_reading(Err(lost.clone()), Err(lost), false);
    let [reading] = &nothing.value[..] else { panic!("one reading") };
    assert_eq!((reading.min, reading.max, reading.current), (None, None, None));
    assert_eq!(nothing.errors.len(), 2);
}

#[test]
fn reading_the_controls_of_this_machine_is_consistent() {
    // Machine independent: whatever is fitted here, a reading is either
    // complete and ordered, or explained. Read-only.
    for b in NvidiaBackend::open_all() {
        let read = b.read_controls(b.id());
        let said = |id: ControlId| read.error_for(id.as_str());
        // In the order they are written in. The temperature limit and the
        // power limit always have a reading; the V/F curve has one, between
        // them, where the table's get calls give a point that can be
        // changed; a current limit has one only where its policy is
        // reported, and the platform power budget only where a platform
        // controller answers.
        let [temp, rest @ ..] = &read.value[..] else {
            panic!("two controls at least: {:?}", read.value)
        };
        let (vf, rest) = match rest {
            [vf, rest @ ..] if vf.id == ControlId::VfCurve => (Some(vf), rest),
            rest => (None, rest),
        };
        let [power, rest @ ..] = rest else { panic!("two controls at least: {:?}", read.value) };
        assert_eq!((temp.id, power.id), (ControlId::GpuTempLimit, ControlId::PowerLimit));
        // The V/F curve: a default of 0, a range in whole MHz or none (and
        // then said why), writable only where the set call resolves.
        match vf {
            Some(vf) => {
                assert_eq!(vf.default, Some(0));
                assert_eq!(vf.min.is_some(), vf.max.is_some(), "{vf:?}");
                if vf.min.is_none() {
                    assert!(said(ControlId::VfCurve).is_some());
                }
                let offers_set = {
                    let libs = b.lock();
                    b.nvapi_gpu(&libs).is_ok_and(|g| g.can_set_vf_table())
                };
                assert_eq!(vf.writable, offers_set);
            }
            None => assert!(said(ControlId::VfCurve).is_some()),
        }
        if said(ControlId::GpuTempLimit).is_none() {
            assert!(temp.min <= temp.default && temp.default <= temp.max);
            assert!(temp.min.is_some() && temp.current.is_some());
        }

        // The power limit's range is the one the limits report.
        let limits = b.read_limits(b.id()).value.power.unwrap_or_default();
        assert_eq!(power.min, limits.min_power_mw.map(i64::from));
        assert_eq!(power.default, limits.default_power_mw.map(i64::from));
        assert_eq!(power.max, limits.max_power_mw.map(i64::from));
        // It can be written only through a policy whose set call the driver
        // offers, and then it reads a value within its range.
        let offers_policy_set = {
            let libs = b.lock();
            b.nvapi_gpu(&libs).is_ok_and(|g| g.can_set_power_policy_limit())
        };
        assert!(!power.writable || (offers_policy_set && power.current.is_some()));
        if power.writable {
            assert!(power.min <= power.current && power.current <= power.max);
        }
        if power.current.is_none() {
            assert!(said(ControlId::PowerLimit).is_some());
        }

        // Then each current limit whose policy the driver reports, in the
        // order they are written in. Each is writable only through a
        // policy whose set call the driver offers, and then reads its own
        // limit within its range. One that has no reading says why.
        let currents = [
            ControlId::CoreRailCurrentLimit,
            ControlId::InputCurrentLimit,
            ControlId::MemoryRailCurrentLimit,
        ];
        let split = rest.iter().take_while(|r| currents.contains(&r.id)).count();
        let (current_readings, rest) = rest.split_at(split);
        let read_ids: Vec<ControlId> = current_readings.iter().map(|r| r.id).collect();
        let expected: Vec<ControlId> =
            currents.into_iter().filter(|id| read_ids.contains(id)).collect();
        assert_eq!(read_ids, expected);
        for id in currents {
            match current_readings.iter().find(|r| r.id == id) {
                Some(reading) => {
                    assert!(!reading.writable || (offers_policy_set && reading.current.is_some()));
                    assert!(reading.min.is_some() && reading.max.is_some(), "{reading:?}");
                    if reading.writable {
                        assert!(reading.min <= reading.current && reading.current <= reading.max);
                    }
                }
                None => assert!(said(id).is_some(), "{id}"),
            }
        }

        // Last, the memory clock offset, where NVML answers its get call:
        // a range in whole MHz with the value in force, and a default of 0.
        // Writable only where the set call is exported. One that has no
        // reading says why.
        let (rest, mem_clock) = match rest {
            [rest @ .., last] if last.id == ControlId::MemClockOffset => (rest, Some(last)),
            rest => (rest, None),
        };
        match mem_clock {
            Some(mem) => {
                assert_eq!(mem.default, Some(0));
                let (min, max) = (mem.min.unwrap(), mem.max.unwrap());
                assert!(min <= max && min % 1000 == 0 && max % 1000 == 0, "{mem:?}");
                assert!(mem.current.is_some_and(|now| now % 1000 == 0), "{mem:?}");
                let offers_set = {
                    let libs = b.lock();
                    b.nvml_device(&libs).is_ok_and(|d| d.can_set_clock_offsets())
                };
                assert_eq!(mem.writable, offers_set);
                assert!(said(ControlId::MemClockOffset).is_none());
            }
            None => assert!(said(ControlId::MemClockOffset).is_some()),
        }

        let can_write = b.lock().platform.as_ref().is_ok_and(PlatformClient::can_write);
        match rest {
            [] => assert!(said(ControlId::PlatformEnvelope).is_some()),
            [budget] => {
                assert_eq!(budget.id, ControlId::PlatformEnvelope);
                assert_eq!((budget.default, budget.max), (None, None));
                assert!(budget.current.is_some_and(|envelope_mw| envelope_mw > 0));
                // Its minimum is the controller's GPU target, when it has one.
                assert!(budget.min.is_none_or(|min| min > 0));
                assert_eq!(budget.writable, can_write);
                assert!(said(ControlId::PlatformEnvelope).is_none());
            }
            more => panic!("nothing else after the platform power budget: {more:?}"),
        }

        // The capability list still says read-only: controls carry the
        // write state.
        let caps = b.capabilities(b.id()).value;
        for id in [CapabilityId::ThermalLimit, CapabilityId::PowerLimit] {
            assert!(!caps.is_writable(id));
        }
        assert!(!caps.is_writable(CapabilityId::PlatformPowerBudget));
    }
}

#[test]
fn the_controls_of_a_foreign_gpu_id_are_not_read() {
    for b in NvidiaBackend::open_all() {
        let read = b.read_controls(&GpuId::new("someone-else"));
        assert!(read.value.is_empty());
        assert_eq!(read.error_for("controls"), Some(&GpuError::DeviceNotFound));
    }
}

#[test]
fn a_backend_without_its_libraries_explains_every_control_and_shows_no_zero() {
    let nvml = GpuError::LibraryUnavailable { library: "nvml.dll".into() };
    let nvapi = GpuError::LibraryUnavailable { library: "nvapi64.dll".into() };
    let not_loaded = PlatformUnavailable::NvapiNotLoaded(NvapiError::LibraryUnavailable);
    let b = without_libraries(not_loaded);
    let read = b.read_controls(b.id());
    let ids: Vec<ControlId> = read.value.iter().map(|reading| reading.id).collect();
    assert_eq!(ids, [ControlId::GpuTempLimit, ControlId::PowerLimit]);
    for reading in &read.value {
        let values = [reading.min, reading.default, reading.max, reading.current];
        assert_eq!(values, [None; 4], "{}", reading.id);
        assert!(!reading.writable, "{}", reading.id);
    }
    let said = |item: &str| -> Vec<&GpuError> {
        read.errors.iter().filter(|e| e.item == item).map(|e| &e.error).collect()
    };
    assert_eq!(said("gpu_temp_limit"), [&nvapi, &nvapi]);
    // Each source that failed is named once, the platform controller too.
    assert_eq!(said("power_limit"), [&nvml, &nvapi]);
    assert_eq!(said("platform_envelope"), [&nvapi]);
    // The policy table could not be read: said once for each current limit.
    for item in ["core_rail_current_limit", "input_current_limit", "memory_rail_current_limit"] {
        assert_eq!(said(item), [&nvapi], "{item}");
    }
    // The memory clock offset has no reading, and says NVML is missing.
    assert_eq!(said("mem_clock_offset"), [&nvml]);
    // So have the fans.
    assert_eq!(said("fans"), [&nvml]);
    // The V/F curve has no reading, and says NVAPI is missing: its range is
    // not looked at without a curve.
    assert_eq!(said("vf_curve"), [&nvapi]);
    assert_eq!(read.errors.len(), 11);

    // A machine that simply has no platform controller: that is an answer,
    // given in the sentence the capability gives, and said for the budget
    // alone.
    let b = without_libraries(PlatformUnavailable::NoController);
    let read = b.read_controls(b.id());
    let sentence = "this machine has no platform power controller";
    assert_eq!(read.error_for("platform_envelope"), Some(&GpuError::not_supported(sentence)));
    let caps = b.capabilities(b.id()).value;
    let state = caps.state(CapabilityId::PlatformPowerBudget).unwrap();
    assert_eq!(state.reason(), Some(sentence));
    let said: Vec<&GpuError> =
        read.errors.iter().filter(|e| e.item == "power_limit").map(|e| &e.error).collect();
    assert_eq!(said, [&nvml, &nvapi]);
}

#[test]
fn a_budget_without_a_client_that_can_write_is_refused_with_the_reason() {
    use PlatformUnavailable::{NoController, NotOffered, NvapiNotLoaded, OpenFailed, SeveralGpus};
    let reasons = [
        (NoController, "this machine has no platform power controller"),
        (
            NotOffered,
            "this graphics driver does not offer the platform power controller's calls",
        ),
        (
            SeveralGpus(2),
            "this machine has 2 NVIDIA GPUs, and the platform power controller does not say which \
             of them its values are about",
        ),
        (
            OpenFailed(NvapiError::Other(-9)),
            "the platform power controller could not be opened (NVAPI status -9)",
        ),
        (
            NvapiNotLoaded(NvapiError::LibraryUnavailable),
            "nvapi64.dll did not load or start (nvapi64.dll is not available), so the platform \
             power controller cannot be asked",
        ),
    ];
    let both = TuningValues { platform_envelope_mw: Some(250_000), ..power_limit(150_000) };
    for (why, sentence) in reasons {
        let b = without_libraries(why);
        let refused = Err(GpuError::not_supported(sentence));
        // Asked first, because it needs no call at all.
        for values in [budget(250_000), both] {
            assert_eq!(b.write_control(b.id(), &values), refused, "{values:?}");
        }
    }
    let b = without_libraries(NoController);
    let refused = b.write_control(b.id(), &budget(250_000)).unwrap_err();
    let text = "not supported on this hardware: this machine has no platform power controller";
    assert_eq!(refused.to_string(), text);
}

#[test]
fn a_power_limit_needs_the_policy_and_not_the_platform_controller() {
    // Without NVAPI there is no policy to write through, whatever the
    // platform controller: the refusal names the library, and nothing was
    // called. Which refusals the policy lever gives is tried from pure
    // inputs in `backend::lever`.
    let no_nvapi = GpuError::LibraryUnavailable { library: "nvapi64.dll".into() };
    for why in [PlatformUnavailable::NoController, PlatformUnavailable::NotOffered] {
        let b = without_libraries(why);
        assert_eq!(b.write_control(b.id(), &power_limit(150_000)), Err(no_nvapi.clone()));
    }
}

#[test]
fn a_current_limit_without_vendor_libraries_is_refused_for_each_of_the_three() {
    // There is no GPU to read the policies of, so no lever: the refusal
    // names the library, and nothing was called. Which refusals the policy
    // lever gives is tried from pure inputs in `backend::currents`.
    let no_nvapi = GpuError::LibraryUnavailable { library: "nvapi64.dll".into() };
    let b = without_libraries(PlatformUnavailable::NoController);
    for values in each_current(10_000) {
        assert_eq!(b.write_control(b.id(), &values), Err(no_nvapi.clone()), "{values:?}");
        // Named together with the power limit and the temperature limit,
        // the same: nothing comes before it.
        let more = TuningValues { gpu_temp_limit_mc: Some(80_000), ..power_limit(150_000) };
        let more = more.overlaid_with(&values);
        assert_eq!(b.write_control(b.id(), &more), Err(no_nvapi.clone()), "{more:?}");
        // Named together with a budget that has no lever, the budget's
        // refusal comes first, because it needs no call at all.
        let with_budget = budget(250_000).overlaid_with(&values);
        let no_lever = GpuError::not_supported("this machine has no platform power controller");
        assert_eq!(b.write_control(b.id(), &with_budget), Err(no_lever));
        // Another GPU's id is refused before the values are looked at.
        let other = GpuId::new("someone-else");
        assert_eq!(b.write_control(&other, &values), Err(GpuError::DeviceNotFound));
    }
}

#[test]
fn the_refusal_comes_before_anything_is_written() {
    let b = without_libraries(PlatformUnavailable::NoController);
    let no_nvapi = GpuError::LibraryUnavailable { library: "nvapi64.dll".into() };
    // The temperature limit alone gets as far as asking for the GPU, which
    // this backend does not have.
    let temp = TuningValues { gpu_temp_limit_mc: Some(80_000), ..TuningValues::default() };
    assert_eq!(b.write_control(b.id(), &temp), Err(no_nvapi.clone()));
    // Named together with a budget that has no lever, it is not reached:
    // the answer is the missing lever, and nothing was tried before it.
    let no_lever = GpuError::not_supported("this machine has no platform power controller");
    let with_budget = TuningValues { gpu_temp_limit_mc: Some(80_000), ..budget(250_000) };
    assert_eq!(b.write_control(b.id(), &with_budget), Err(no_lever));
    // Named together with a power limit, the GPU that is not there is the
    // answer, before the temperature limit is set.
    let with_power = TuningValues { gpu_temp_limit_mc: Some(80_000), ..power_limit(150_000) };
    assert_eq!(b.write_control(b.id(), &with_power), Err(no_nvapi));
}

#[test]
fn a_memory_clock_offset_without_nvml_is_refused_before_anything_is_written() {
    // There is no NVML to read the range from or to set through: the refusal
    // names the library, and nothing was called. What the two calls do is
    // tried through their fakes in `backend::mem_clock`.
    let b = without_libraries(PlatformUnavailable::NoController);
    let no_nvml = GpuError::LibraryUnavailable { library: "nvml.dll".into() };
    let none = TuningValues::default();
    for offset_khz in [150_000, -200_000, 0] {
        let mem = TuningValues { memory_clock_offset_khz: Some(offset_khz), ..none };
        assert_eq!(b.write_control(b.id(), &mem), Err(no_nvml.clone()), "{offset_khz}");
        // Another GPU's id is refused before the values are looked at.
        let other = GpuId::new("someone-else");
        assert_eq!(b.write_control(&other, &mem), Err(GpuError::DeviceNotFound));
    }
    // Named with a budget that has no lever, the budget's refusal comes
    // first, because it needs no call at all; named with the temperature
    // limit, the GPU that is not there is the answer, before either is set.
    let mem = TuningValues { memory_clock_offset_khz: Some(150_000), ..none };
    let no_lever = GpuError::not_supported("this machine has no platform power controller");
    assert_eq!(b.write_control(b.id(), &budget(250_000).overlaid_with(&mem)), Err(no_lever));
    let no_nvapi = GpuError::LibraryUnavailable { library: "nvapi64.dll".into() };
    let with_temp = TuningValues { gpu_temp_limit_mc: Some(80_000), ..mem };
    assert_eq!(b.write_control(b.id(), &with_temp), Err(no_nvapi));
}

#[test]
fn a_write_of_nothing_or_to_a_foreign_gpu_asks_for_nothing() {
    let b = without_libraries(PlatformUnavailable::NoController);
    // Nothing named: nothing to do.
    assert_eq!(b.write_control(b.id(), &TuningValues::default()), Ok(()));
    // Another GPU's id is refused before the values are looked at.
    let other = GpuId::new("someone-else");
    assert_eq!(b.write_control(&other, &power_limit(150_000)), Err(GpuError::DeviceNotFound));
    assert_eq!(b.write_control(&other, &budget(250_000)), Err(GpuError::DeviceNotFound));
}

#[test]
fn a_budget_reaches_the_envelope_field_and_the_target_is_never_written() {
    // The packet of the development laptop as it read on 2026-11-14, and
    // what a write of the platform power budget would send for it. Built in
    // memory; nothing is sent.
    let mut read = PacketBuffer::prepared().as_bytes().to_vec();
    let recorded = [(0x2C, 305_000_u32), (0x30, 150_000), (0x34, 175_000), (0x38, 175_000)];
    for (offset, value) in recorded {
        read[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    let field = |bytes: &[u8], offset: usize| {
        u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
    };
    let send = packet_to_send(&read, 250_000).unwrap();
    let send = send.as_bytes();
    assert_eq!((field(send, 0x2C), field(send, 0x38)), (250_000, 175_000));
    assert_eq!((field(send, 0x30), field(send, 0x34)), (150_000, 175_000));
}

#[test]
fn the_lever_is_a_client_that_offers_the_set_call() {
    // No client is needed to try the rule: `()` stands in for one.
    let open: Result<(), &PlatformUnavailable> = Ok(());
    assert_eq!(writable_client(open, |_| true), Ok(()));
    let refused = writable_client(open, |_| false).unwrap_err();
    assert_eq!(refused, GpuError::not_supported(NO_SET_CALL));
    let text = "not supported on this hardware: this graphics driver does not offer the call \
                that sets the platform power controller's values";
    assert_eq!(refused.to_string(), text);
    // Without a client there is nothing to ask about a set call.
    let asked = Cell::new(false);
    let offers_set = |_: &()| {
        asked.set(true);
        true
    };
    let why = PlatformUnavailable::NoController;
    let sentence = "this machine has no platform power controller";
    let refused = writable_client(Err::<(), _>(&why), offers_set);
    assert_eq!(refused, Err(GpuError::not_supported(sentence)));
    assert!(!asked.get());
    // A failed read does not make a lever either.
    let why = PlatformUnavailable::ReadFailed(NvapiError::Other(-9));
    let sentence = "the platform power controller could not be read (NVAPI status -9)";
    let refused = writable_client(Err::<(), _>(&why), |_| true);
    assert_eq!(refused, Err(GpuError::not_supported(sentence)));
}

#[test]
fn a_write_refused_for_lack_of_rights_says_so_in_plain_words() {
    // Status -137, "invalid user privilege": what the set call answered on
    // the development laptop to a process that was not elevated.
    let denied = crate::nvapi::map_status(-137).unwrap_err();
    assert_eq!(denied, NvapiError::NoPermission);
    let error = write_error(ControlId::PowerLimit, denied.clone());
    let text = "access denied: the graphics driver answered \"invalid user privilege\" to setting \
                the power limit, as it does to a process that is not elevated";
    assert_eq!(error.to_string(), text);
    let error = write_error(ControlId::PlatformEnvelope, denied);
    let named = "to setting the platform power budget, as it does";
    assert!(matches!(&error, GpuError::AccessDenied { what } if what.contains(named)), "{error}");

    // Everything else is reported as for any other NVAPI call.
    let others = [
        NvapiError::Other(-9),
        NvapiError::MalformedData,
        NvapiError::LibraryUnavailable,
        NvapiError::FunctionUnavailable("platform controller packet set"),
        NvapiError::from(PacketRefusal::StateUnknown),
        NvapiError::from(PolicyLimitRefusal::NotOnePolicy(2)),
    ];
    for other in others {
        let expected = GpuError::from(other.clone());
        assert_eq!(write_error(ControlId::PowerLimit, other), expected);
    }
}

#[test]
fn a_refused_change_is_the_callers_mistake_unless_the_driver_holds_something_unexpected() {
    use PacketRefusal::{EnvelopeBelowTarget, StateUnknown, Zero};
    let below = EnvelopeBelowTarget { envelope_mw: 170_000, target_mw: 175_000 };
    for refusal in [Zero, below] {
        let error = GpuError::from(NvapiError::from(refusal));
        assert_eq!(error, GpuError::InvalidArgument { what: refusal.to_string() });
    }
    let error = GpuError::from(NvapiError::from(below));
    let text = "invalid argument: a platform power budget of 170.0 W would be below the 175.0 W \
                the platform power controller grants the GPU, which is the lowest budget it keeps";
    assert_eq!(error.to_string(), text);
    // A controller that reports no value is nobody's wrong argument.
    let error = GpuError::from(NvapiError::from(StateUnknown));
    assert_eq!(error, GpuError::other(StateUnknown.to_string()));

    // The same for a policy limit: a value or a place that cannot be set is
    // the caller's mistake, a buffer the driver filled otherwise is not.
    use PolicyLimitRefusal::{NoLimit, NoSuchPlace, NotOnePolicy, OtherType};
    for refusal in [PolicyLimitRefusal::Zero, NoLimit, NoSuchPlace(255)] {
        let error = GpuError::from(NvapiError::from(refusal));
        assert_eq!(error, GpuError::InvalidArgument { what: refusal.to_string() });
    }
    for refusal in [NotOnePolicy(2), OtherType { index: 2, expected: 0, found: 0x0E }] {
        let error = GpuError::from(NvapiError::from(refusal));
        assert_eq!(error, GpuError::other(refusal.to_string()));
    }
}
