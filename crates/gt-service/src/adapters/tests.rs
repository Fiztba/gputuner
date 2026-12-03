//! The watch's pure parts and its handler on its own: which adapters are
//! watched, the log lines of a report, the wake-up of the supervisor, and
//! the events with no engine in use. Nothing asks Windows anything.

use gt_core::{BusLocation, GpuIdentity, PciIds};
use gt_platform::adapter_watch::{AdapterEvent, WatchReport};

use super::*;
use crate::testing::{adapter_at, unique_gpu, HandWatcher};

fn pci(device_id: u16) -> Option<PciIds> {
    Some(PciIds {
        vendor_id: 0x10de,
        device_id,
        subsystem_vendor_id: None,
        subsystem_device_id: None,
        revision_id: None,
    })
}

fn gpu(id: &str, device_id: u16, bus: Option<u8>) -> GpuIdentity {
    let mut identity = gt_engine::testing::identity(id, 0x10de, "1.0");
    identity.pci = pci(device_id);
    identity.bus = bus.map(|bus| BusLocation { domain: 0, bus, device: 0, function: 0 });
    identity
}

#[test]
fn the_adapters_of_the_gpus_are_found_by_bus_location_or_else_by_their_pci_ids() {
    let present = vec![
        adapter_at(r"PCI\VEN_10DE&DEV_2860\a", 1, pci(0x2860)),
        adapter_at(r"PCI\VEN_10DE&DEV_2860\b", 2, pci(0x2860)),
        adapter_at(r"PCI\VEN_8086&DEV_A788\c", 0, None),
    ];
    // By bus location, also between two adapters of the same model.
    let found = adapters_of(&[gpu("g0", 0x2860, Some(2))], &present);
    assert_eq!(found, Ok(vec![r"PCI\VEN_10DE&DEV_2860\b".to_owned()]));
    // Without a bus location, by PCI ids when only one adapter has them.
    let single = vec![present[0].clone(), present[2].clone()];
    assert_eq!(adapters_of(&[gpu("g0", 0x2860, None)], &single), Ok(vec![present[0].instance_id.clone()]));
    // Two of the same model and no bus location: the engine cannot say.
    let why = adapters_of(&[gpu("g0", 0x2860, None)], &present).unwrap_err();
    assert!(why.contains("g0 matches no single display adapter"), "{why}");
    // Nothing matches, or there is no GPU: neither can it.
    assert!(adapters_of(&[gpu("g0", 0x1111, None)], &present).is_err());
    assert_eq!(adapters_of(&[], &present), Err("the engine has no GPU".to_owned()));
    // Two GPUs on one adapter name it once.
    let both = [gpu("g0", 0x2860, Some(1)), gpu("g1", 0x2860, Some(1))];
    assert_eq!(adapters_of(&both, &present).unwrap().len(), 1);
}

#[test]
fn the_report_says_which_adapters_windows_asks_about_and_which_it_tells_too_late() {
    let report = WatchReport {
        warned: vec!["A".into()],
        late: vec![("B".into(), "CM_Register_Notification failed".into())],
    };
    assert_eq!(report_lines(&report), [
        "adapter watch: Windows asks the service before it stops the display adapter A, and the service closes the vendor's libraries first",
        "adapter watch: the display adapter B is only told after the fact, because its interface could not be held open (CM_Register_Notification failed); the service may not survive a restart of this adapter",
    ]);
    assert!(report_lines(&WatchReport::default()).is_empty());
}

#[test]
fn a_failed_call_to_the_class_installer_may_have_restarted_and_a_failure_before_it_did_not() {
    use gt_platform::adapter_restart::class_installer_failed;
    use gt_platform::devices::DeviceError;
    // The call itself failed: Windows may have stopped the device first.
    let failure = RestartFailure::from(class_installer_failed(0x8007_001F));
    assert!(failure.may_have_restarted, "{failure:?}");
    assert!(failure.text.contains("SetupDiCallClassInstaller failed"), "{failure:?}");
    // The answer could not be read: the same.
    assert!(RestartFailure::from(DeviceError::Failed("unread".into())).may_have_restarted);
    // Before that call nothing was asked: nothing was restarted.
    let before = [
        DeviceError::Api { call: "SetupDiSetClassInstallParamsW", code: 0x8007_0005 },
        DeviceError::Api { call: "SetupDiCreateDeviceInfoList", code: 0x8007_0008 },
        DeviceError::NotFound("gone".into()),
        DeviceError::Refused("not a display adapter".into()),
    ];
    for error in before {
        let text = format!("{error:?}");
        assert!(!RestartFailure::from(error).may_have_restarted, "{text}");
    }
}

#[test]
fn a_wake_up_is_taken_once_and_keeps_the_newest_arrival() {
    let adapters = Adapters::new(HandWatcher::new(Vec::new()), CLOSE_LIMIT);
    assert_eq!(adapters.take_wake(Duration::from_millis(10)), None);
    let at = Instant::now();
    adapters.wake(Some(at));
    // A wake-up without an arrival does not forget the arrival before it.
    adapters.wake(None);
    assert_eq!(adapters.take_wake(Duration::ZERO), Some(Woken { arrived: Some(at) }));
    assert_eq!(adapters.take_wake(Duration::from_millis(10)), None, "taken once");
    // A wake-up from another thread ends the wait at once.
    let waker = Arc::clone(&adapters);
    let begun = Instant::now();
    let thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        waker.wake(None);
    });
    assert_eq!(adapters.take_wake(Duration::from_secs(5)), Some(Woken { arrived: None }));
    assert!(begun.elapsed() < Duration::from_secs(2));
    thread.join().unwrap();
}

#[test]
fn with_no_engine_in_use_the_events_close_nothing_and_still_say_so() {
    let adapters = Adapters::new(HandWatcher::new(Vec::new()), CLOSE_LIMIT);
    let slot = EngineSlot::new();
    let id = unique_gpu("no-engine");
    adapters.on_event(&slot, AdapterEvent::Stopping, Some(&id));
    adapters.on_event(&slot, AdapterEvent::Gone, Some(&id));
    let lines = log::capture::containing(&id);
    assert!(lines.iter().any(|line| line.contains("no engine is in use yet, so there was nothing to close")), "{lines:?}");
    assert!(lines.iter().any(|line| line.contains("has gone; no engine is in use yet")), "{lines:?}");
    assert_eq!(adapters.closes(), 1, "the stop is counted, for an engine that is starting");
    adapters.on_event(&slot, AdapterEvent::Arrived, Some(&id));
    assert!(adapters.take_wake(Duration::ZERO).is_some_and(|woken| woken.arrived.is_some()));
}

/// Brief P47-C, finding 2: a stop whose close left a backend open (a call
/// in flight did not end in time) is followed by the adapter's going: the
/// backend that did not close is asked again then, as the engine's own
/// close promises, and the log says so.
#[test]
fn a_backend_that_did_not_close_at_the_stop_is_closed_again_when_the_adapter_is_gone() {
    use gt_engine::discovery::{DiscoveredGpu, Guarded};
    use gt_engine::testing::{identity, Fake, FakeClose};
    let id = unique_gpu("gone-again");
    let close = FakeClose::refusing();
    let backend = Fake { name: "fake", close: Some(close.clone()), ..Fake::default() };
    let found = DiscoveredGpu {
        identity: identity(&id, 0x10de, "1.0"),
        backend: Guarded::new(Box::new(backend)),
        fallback_reason: None,
        identity_errors: Vec::new(),
    };
    let slot = EngineSlot::new();
    let (engine, _) = slot.install(crate::testing::engine_with_gpus(vec![found]));
    let adapters = Adapters::new(HandWatcher::new(Vec::new()), Duration::from_millis(300));
    adapters.on_event(&slot, AdapterEvent::Stopping, Some(&id));
    assert!(engine.is_closed() && !engine.every_backend_closed());
    assert_eq!(close.calls().len(), 1);
    // The call in flight has ended by the time the adapter is gone.
    close.refuse(false);
    adapters.on_event(&slot, AdapterEvent::Gone, Some(&id));
    assert_eq!(close.calls().len(), 2, "the backend that did not close was not asked again");
    assert!(engine.every_backend_closed());
    let lines = log::capture::containing(&id);
    let again = lines.iter().filter(|line| line.contains("so it was closed again now")).count();
    assert_eq!(again, 1, "{lines:?}");
    // Everything closed: a later notice asks nothing.
    adapters.on_event(&slot, AdapterEvent::Gone, Some(&id));
    assert_eq!(close.calls().len(), 2);
    let before = log::capture::containing(&id);
    assert!(before.iter().any(|line| line.contains("the engine in use was closed before it went")), "{before:?}");
}

#[test]
fn a_stop_waits_for_an_engine_being_started_within_its_limit_and_not_for_one_that_never_will() {
    let adapters = Adapters::new(HandWatcher::new(Vec::new()), Duration::from_millis(300));
    let slot = EngineSlot::new();
    let id = unique_gpu("starting");
    // A start that is under way: the handler waits for it, at most its limit.
    let starting = adapters.begin_start();
    let begun = Instant::now();
    adapters.on_event(&slot, AdapterEvent::Stopping, Some(&id));
    let waited = begun.elapsed();
    assert!(waited >= Duration::from_millis(300) && waited < Duration::from_secs(2), "{waited:?}");
    // A start that ended without an engine (it panicked): nothing to wait for.
    drop(starting);
    let begun = Instant::now();
    adapters.on_event(&slot, AdapterEvent::Stopping, Some(&id));
    assert!(begun.elapsed() < Duration::from_millis(200), "{:?}", begun.elapsed());
}
