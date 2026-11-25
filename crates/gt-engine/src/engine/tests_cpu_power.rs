//! The CPU package's draw through the engine: in every system sample, in
//! the event and in the history, and as the system capability `cpu_power`.
//! The meter is a fake; nothing here reads hardware.

use std::sync::mpsc::Receiver;

use super::tests::discovery_of;
use super::*;
use crate::testing::{FakeCpuMeter, FakeSystem};

fn engine_over(system: FakeSystem) -> Engine {
    let config = SamplerConfig::fast(5);
    Engine::from_parts_with_system(discovery_of(Vec::new()), Vec::new(), config, Arc::new(system))
        .unwrap()
}

/// The next system sample that `wanted` accepts, within ten seconds.
fn next_system(events: &Receiver<SampleEvent>, wanted: impl Fn(&SystemSample) -> bool) -> SystemSample {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match events.recv_timeout(left).expect("a system sample in time") {
            SampleEvent::System { sample } if wanted(&sample) => return sample,
            _ => {}
        }
    }
}

fn cpu_state(engine: &Engine) -> Option<CapabilityState> {
    engine.system_capabilities().state(CapabilityId::CpuPower).cloned()
}

#[test]
fn the_draw_is_in_the_sample_the_event_and_the_history() {
    let meter = FakeCpuMeter::reading(Some(43_070));
    let engine = engine_over(FakeSystem::on_ac_discharging().with_cpu_meter(&meter));
    let events = engine.subscribe();
    let streamed = next_system(&events, |s| s.cpu_package_power_mw.is_some());
    assert_eq!(streamed.cpu_package_power_mw, Some(43_070));
    // The battery readings come as before, beside it.
    assert_eq!(streamed.battery_rate_mw, Some(-18_250));
    assert_eq!(streamed.battery_assist, Some(true));
    let latest = engine.latest_system().unwrap();
    assert!(latest.timestamp_ms >= streamed.timestamp_ms);
    assert_eq!(latest.cpu_package_power_mw, Some(43_070));
    let history = engine.system_history(None, usize::MAX).samples;
    assert!(history.contains(&streamed));
    // The serialised sample carries the field as the wire examples have it.
    let json = serde_json::to_value(streamed).unwrap();
    assert_eq!(json["cpu_package_power_mw"], 43_070);
    assert_eq!(engine.cpu_power_at_start(), Ok(()));
    assert_eq!(cpu_state(&engine), Some(CapabilityState::ReadOnly));
}

#[test]
fn a_meter_that_cannot_be_opened_costs_only_this_field() {
    let reason = "this machine has no \"Energy Meter\" performance counters";
    let meter = FakeCpuMeter::unopenable(reason);
    let engine = engine_over(FakeSystem::on_ac_discharging().with_cpu_meter(&meter));
    let events = engine.subscribe();
    let sample = next_system(&events, |_| true);
    assert_eq!(sample.cpu_package_power_mw, None);
    assert_eq!(sample.battery_rate_mw, Some(-18_250));
    assert_eq!(sample.battery_percent, Some(74));
    assert_eq!(sample.battery_assist, Some(true));
    assert_eq!(engine.cpu_power_at_start(), Err(reason.to_owned()));
    assert_eq!(cpu_state(&engine), Some(CapabilityState::unavailable(reason)));
    // The battery's capabilities are not affected.
    let set = engine.system_capabilities();
    assert_eq!(set.state(CapabilityId::BatteryTelemetry), Some(&CapabilityState::ReadOnly));
    assert_eq!(set.state(CapabilityId::AdapterBudget), Some(&CapabilityState::ReadOnly));
    let json = serde_json::to_value(engine.report("0.1.0")).unwrap();
    assert_eq!(json["system_capabilities"][2]["id"], "cpu_power");
    assert_eq!(json["system_capabilities"][2]["state"], "unavailable");
    assert_eq!(json["system_capabilities"][2]["reason"], reason);
}

#[test]
fn a_source_with_no_meter_says_so() {
    let engine = engine_over(FakeSystem::default());
    assert_eq!(engine.cpu_power_at_start(), Err(crate::sampler::NO_CPU_METER.to_owned()));
    assert_eq!(cpu_state(&engine), Some(CapabilityState::unavailable(crate::sampler::NO_CPU_METER)));
}

#[test]
fn the_draw_is_read_when_the_battery_cannot_be() {
    let meter = FakeCpuMeter::reading(Some(30_500));
    let engine = engine_over(FakeSystem::failing("battery state unreadable").with_cpu_meter(&meter));
    let events = engine.subscribe();
    let sample = next_system(&events, |s| s.cpu_package_power_mw.is_some());
    assert_eq!(sample.cpu_package_power_mw, Some(30_500));
    assert_eq!((sample.on_ac, sample.battery_present, sample.battery_assist), (None, None, None));
    let set = engine.system_capabilities();
    assert_eq!(set.state(CapabilityId::CpuPower), Some(&CapabilityState::ReadOnly));
    let unreadable = CapabilityState::unavailable("battery state unreadable");
    assert_eq!(set.state(CapabilityId::BatteryTelemetry), Some(&unreadable));
}

#[test]
fn a_reading_that_fails_is_null_and_comes_back() {
    let meter = FakeCpuMeter::reading(Some(43_070));
    let engine = engine_over(FakeSystem::default().with_cpu_meter(&meter));
    let events = engine.subscribe();
    next_system(&events, |s| s.cpu_package_power_mw == Some(43_070));
    meter.set_reading(None);
    // Not the number from before, and not zero: nothing.
    let failed = next_system(&events, |s| s.cpu_package_power_mw.is_none());
    assert_eq!(failed.on_ac, Some(true));
    // A failing reading does not make the capability unavailable: the
    // meter is still open.
    assert_eq!(cpu_state(&engine), Some(CapabilityState::ReadOnly));
    meter.set_reading(Some(51_000));
    next_system(&events, |s| s.cpu_package_power_mw == Some(51_000));
    // The pass that comes back reads the meter it had; a reopening is at
    // least a minute away and is tested on the meter's own keeper.
    assert_eq!(meter.opens(), 1);
    let history = engine.system_history(None, usize::MAX).samples;
    assert!(history.iter().any(|s| s.cpu_package_power_mw.is_none()));
    assert!(history.iter().any(|s| s.cpu_package_power_mw == Some(51_000)));
}

#[test]
fn the_pass_owns_the_field_whatever_the_source_put_there() {
    let stale = SystemSample { cpu_package_power_mw: Some(99_999), ..FakeSystem::default().sample() };
    let engine = engine_over(FakeSystem::answering(Ok(stale)));
    let events = engine.subscribe();
    let sample = next_system(&events, |_| true);
    assert_eq!(sample.cpu_package_power_mw, None);
}
