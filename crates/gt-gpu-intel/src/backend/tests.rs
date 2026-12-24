//! The backend over a library of the test's own. The generic backend inside
//! has an adapter no machine has, so nothing live is read of a GPU.

use std::sync::atomic::{AtomicU32, Ordering};

use gt_core::library::Start;
use gt_core::limiter::LimiterReason;
use gt_core::{BusLocation, PciIds};
use gt_gpu_generic::Luid;

use super::*;
use crate::igcl::Telemetry;
use crate::readings::tests::{card, integrated};

const LUID: Luid = Luid { high: 0x7FFF_FFFF, low: 0xFFFF_FFFE };

/// What the test's library does, and what was done to it.
#[derive(Default)]
struct Script {
    /// The answers to the starts to come, the last for every later one;
    /// `None` is a library that starts.
    starts: Vec<Option<IgclError>>,
    /// Every reading fails with this.
    broken: Option<IgclError>,
    /// The library lists no adapter.
    lists_nothing: bool,
    is_card: bool,
    /// Seconds on the library's clock.
    time: f64,
}

#[derive(Default)]
struct Hand {
    script: Mutex<Script>,
    started: AtomicU32,
    dropped: AtomicU32,
}

impl Hand {
    fn with(change: impl FnOnce(&mut Script)) -> Arc<Self> {
        let hand = Arc::new(Self::default());
        change(&mut hand.script.lock().unwrap());
        hand
    }

    fn set(&self, change: impl FnOnce(&mut Script)) {
        change(&mut self.script.lock().unwrap());
    }

    fn counts(&self) -> (u32, u32) {
        (self.started.load(Ordering::SeqCst), self.dropped.load(Ordering::SeqCst))
    }
}

struct Fake {
    hand: Arc<Hand>,
    adapters: Vec<Adapter>,
}

impl ControlLibrary for Fake {
    fn version(&self) -> String {
        "1.1".into()
    }
    fn adapters(&self) -> &[Adapter] {
        &self.adapters
    }
    fn telemetry(&self, adapter: usize) -> Result<Telemetry, IgclError> {
        let mut script = self.hand.script.lock().unwrap();
        assert_eq!(adapter, 1, "the adapter is found by its LUID");
        script.time += 1.0;
        match &script.broken {
            Some(error) => Err(error.clone()),
            None if script.is_card => Ok(card(script.time)),
            None => Ok(integrated(script.time)),
        }
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.hand.dropped.fetch_add(1, Ordering::SeqCst);
    }
}

fn start_of(hand: &Arc<Hand>) -> Start<Box<dyn ControlLibrary>, IgclError> {
    let hand = Arc::clone(hand);
    Box::new(move || {
        let mut script = hand.script.lock().unwrap();
        hand.started.fetch_add(1, Ordering::SeqCst);
        let answer = match script.starts.len() {
            0 => None,
            1 => script.starts[0].clone(),
            _ => script.starts.remove(0),
        };
        if let Some(error) = answer {
            return Err(error);
        }
        let integrated = !script.is_card;
        let other = Adapter { luid: Luid { high: 0, low: 7 }, integrated: true };
        let ours = Adapter { luid: LUID, integrated };
        let adapters = if script.lists_nothing { Vec::new() } else { vec![other, ours] };
        drop(script);
        Ok(Box::new(Fake { hand: Arc::clone(&hand), adapters }))
    })
}

fn info() -> AdapterInfo {
    AdapterInfo {
        description: "Test Graphics".into(),
        vendor_id: 0x8086,
        device_id: 0x1234,
        subsystem_vendor_id: 1,
        subsystem_device_id: 2,
        revision: 4,
        luid: LUID,
        dedicated_video_memory_bytes: 1 << 27,
    }
}

fn device(bus: u8) -> DisplayAdapter {
    let pci = PciIds {
        vendor_id: 0x8086,
        device_id: 0x1234,
        subsystem_vendor_id: None,
        subsystem_device_id: None,
        revision_id: None,
    };
    DisplayAdapter {
        instance_id: format!("PCI\\TEST\\{bus}"),
        pci: Some(pci),
        bus: Some(BusLocation { domain: 0, bus, device: 0, function: 0 }),
        description: None,
        driver_version: Some("32.0.1.2".into()),
        driver_date: Some("1-2-2026".into()),
    }
}

/// The backend over `hand`, which waits for nothing before it tries again.
fn backend(hand: &Arc<Hand>) -> IntelBackend {
    backend_waiting(hand, [Duration::ZERO; 3])
}

fn backend_waiting(hand: &Arc<Hand>, retry_after: [Duration; 3]) -> IntelBackend {
    let shared = Arc::new(Closing::new(Shared::new(start_of(hand), retry_after)));
    IntelBackend::new(GenericBackend::new(0, info()), shared, &[device(3)])
}

fn refused() -> IgclError {
    IgclError::Code { call: "ctlInit", code: 0x4000_0003 }
}

fn reason(backend: &IntelBackend, id: CapabilityId) -> Option<String> {
    let set = backend.capabilities(backend.id()).value;
    set.state(id).unwrap().reason().map(str::to_owned)
}

#[test]
fn integrated_graphics_show_no_power_and_no_limiter() {
    let backend = backend(&Hand::with(|_| {}));
    let first = backend.sample(backend.id(), 1);
    assert!(first.errors.iter().all(|error| error.item != LIBRARY_ITEM), "{:?}", first.errors);
    // One reading of a counter says nothing yet.
    assert_eq!(first.value.gpu_util_percent, None);
    let sample = backend.sample(backend.id(), 2).value;
    assert_eq!((sample.core_clock_khz, sample.core_voltage_uv), (Some(700_000), Some(302_000)));
    assert_eq!(sample.gpu_util_percent, Some(25));
    assert_eq!((sample.power_mw, sample.limiter), (None, None));
    assert_eq!(sample.memory_total_bytes, Some(1 << 27));

    assert_eq!(reason(&backend, CapabilityId::Clocks), None);
    assert_eq!(reason(&backend, CapabilityId::Voltage), None);
    assert_eq!(reason(&backend, CapabilityId::PowerDraw).as_deref(), Some(PACKAGE_POWER));
    assert_eq!(reason(&backend, CapabilityId::LimiterReasons).as_deref(), Some(NOT_REPORTED));
    assert_eq!(reason(&backend, CapabilityId::Fans).as_deref(), Some(NO_FANS_OF_ITS_OWN));
}

#[test]
fn a_card_shows_everything_the_library_has() {
    let backend = backend(&Hand::with(|script| script.is_card = true));
    backend.sample(backend.id(), 1);
    let sample = backend.sample(backend.id(), 2).value;
    assert_eq!((sample.power_mw, sample.core_temp_mc), (Some(190_000), Some(61_500)));
    assert_eq!((sample.memory_temp_mc, sample.memory_clock_khz), (Some(70_000), Some(2_187_500)));
    assert_eq!(sample.fans.len(), 2);
    assert!(sample.limiter.unwrap().contains(LimiterReason::Power));
    let set = backend.capabilities(backend.id()).value;
    for capability in set.iter() {
        // Nothing can be set.
        assert!(!capability.state.is_writable(), "{capability:?}");
    }
    use CapabilityId as C;
    for id in [C::PowerDraw, C::TempCore, C::TempMemory, C::Clocks, C::Voltage, C::Fans, C::LimiterReasons] {
        assert_eq!(set.state(id), Some(&CapabilityState::ReadOnly), "{id}");
    }
    assert_eq!(set.len(), CapabilityId::GPU.len());
    // Asking for the capabilities is not a sample: the next sample's rates
    // still run from the sample before.
    assert_eq!(backend.sample(backend.id(), 3).value.power_mw, Some(190_000));
}

#[test]
fn who_the_gpu_is_does_not_depend_on_the_library() {
    let with = backend(&Hand::with(|_| {})).identity();
    let without = backend(&Hand::with(|script| script.starts = vec![Some(IgclError::NotInstalled)]));
    assert_eq!(with, without.identity());
    assert!(with.is_complete());
    assert_eq!(with.value.id.as_str(), "generic:8086:1234:0");
    assert_eq!(with.value.driver.version.as_deref(), Some("32.0.1.2"));
    assert_eq!(with.value.bus.map(|bus| bus.bus), Some(3));
    // A fault is reported, a library that is not there is not one.
    let faulty = backend(&Hand::with(|script| script.starts = vec![Some(refused())])).identity();
    assert_eq!(faulty.value, with.value);
    assert!(faulty.error_for(LIBRARY_ITEM).is_some());
    assert_eq!(without.current_identity(without.id()), Some(with.value));
    assert_eq!(without.current_identity(&GpuId::new("other")), None);
}

#[test]
fn without_the_library_windows_readings_remain_and_the_reason_is_said() {
    let hand = Hand::with(|script| script.starts = vec![Some(IgclError::NotInstalled)]);
    let backend = backend(&hand);
    for at in 1..30 {
        let sample = backend.sample(backend.id(), at);
        assert!(sample.errors.iter().all(|error| error.item != LIBRARY_ITEM));
        assert_eq!(sample.value.memory_total_bytes, Some(1 << 27));
        assert_eq!(sample.value.core_clock_khz, None);
    }
    // It is not looked for again, and discovery is not asked to be repeated.
    assert_eq!(hand.counts(), (1, 0));
    assert_eq!(backend.health(), BackendHealth::Ready);
    assert!(backend.describe().is_available());
    assert_eq!(backend.describe().library_version, None);
    let why = reason(&backend, CapabilityId::Clocks).unwrap();
    assert!(why.contains("no Intel control library"), "{why}");
}

#[test]
fn a_library_that_fails_to_start_is_tried_three_times_more() {
    let hand = Hand::with(|script| script.starts = vec![Some(refused())]);
    let backend = backend(&hand);
    assert_eq!(backend.health(), BackendHealth::Ready);
    for at in 1..20 {
        let sample = backend.sample(backend.id(), at);
        assert!(sample.error_for(LIBRARY_ITEM).is_some());
    }
    assert_eq!(hand.counts(), (4, 0));

    // It comes up at the second try.
    let hand = Hand::with(|script| script.starts = vec![Some(refused()), Some(refused()), None]);
    let backend = super::tests::backend(&hand);
    assert_eq!(backend.sample(backend.id(), 1).value.core_clock_khz, None);
    assert_eq!(backend.sample(backend.id(), 2).value.core_clock_khz, Some(700_000));
    assert_eq!(hand.counts(), (3, 0));
    assert_eq!(backend.describe().library_version.as_deref(), Some("1.1"));
    assert!(backend.identity().is_complete());

    // Not before its time.
    let hand = Hand::with(|script| script.starts = vec![Some(refused())]);
    let backend = backend_waiting(&hand, [Duration::from_secs(3600); 3]);
    (1..20).for_each(|at| drop(backend.sample(backend.id(), at)));
    assert_eq!(hand.counts().0, 1);
}

#[test]
fn a_library_that_stops_answering_is_started_anew() {
    let hand = Hand::with(|_| {});
    let backend = backend(&hand);
    backend.sample(backend.id(), 1);
    hand.set(|script| script.broken = Some(refused()));
    // Nine failures are borne, with the reason in each sample.
    for at in 2..11 {
        assert!(backend.sample(backend.id(), at).error_for(LIBRARY_ITEM).is_some());
    }
    assert_eq!(hand.counts(), (1, 0));
    backend.sample(backend.id(), 11);
    assert_eq!(hand.counts(), (1, 1));
    hand.set(|script| script.broken = None);
    assert_eq!(backend.sample(backend.id(), 12).value.core_clock_khz, Some(700_000));
    assert_eq!(hand.counts(), (2, 1));
    // A reading in between begins the count anew.
    for round in 0..5 {
        hand.set(|script| script.broken = Some(refused()));
        (0..9).for_each(|at| drop(backend.sample(backend.id(), 100 * round + at)));
        hand.set(|script| script.broken = None);
        backend.sample(backend.id(), 100 * round + 50);
    }
    assert_eq!(hand.counts(), (2, 1));
    // One that never answers again is given up after three more starts.
    hand.set(|script| script.broken = Some(refused()));
    (1000..1100).for_each(|at| drop(backend.sample(backend.id(), at)));
    assert_eq!(hand.counts(), (5, 5));
}

#[test]
fn a_gpu_the_library_does_not_list_is_read_through_windows() {
    let hand = Hand::with(|script| script.lists_nothing = true);
    let backend = backend(&hand);
    let sample = backend.sample(backend.id(), 1);
    assert!(sample.errors.iter().all(|error| error.item != LIBRARY_ITEM));
    assert!(backend.identity().is_complete());
    let why = reason(&backend, CapabilityId::Clocks).unwrap();
    assert_eq!(why, "Intel's control library does not list this GPU");
}

#[test]
fn a_closed_backend_says_so_and_calls_nothing() {
    let hand = Hand::with(|_| {});
    let backend = backend(&hand);
    backend.sample(backend.id(), 1);
    assert!(backend.close_within(Duration::ZERO) && backend.close_within(Duration::ZERO));
    assert_eq!(hand.counts(), (1, 1));
    let restarting = |text: String| assert!(text.contains("the graphics adapter is restarting"), "{text}");
    for at in 2..30 {
        let sample = backend.sample(backend.id(), at);
        assert_eq!(sample.value, TelemetrySample::empty(at));
        restarting(sample.errors[0].error.to_string());
    }
    restarting(reason(&backend, CapabilityId::Clocks).unwrap());
    restarting(backend.health().degraded_reason().unwrap().to_owned());
    restarting(backend.describe().unavailable.unwrap().to_string());
    assert!(backend.identity().error_for(LIBRARY_ITEM).is_some());
    // It is not started again.
    assert_eq!(hand.counts(), (1, 1));
}

#[test]
fn every_gpu_of_a_discovery_shares_the_library() {
    let hand = Hand::with(|_| {});
    let shared = Arc::new(Closing::new(Shared::new(start_of(&hand), RETRY_AFTER)));
    let one = |index| {
        IntelBackend::new(GenericBackend::new(index, info()), Arc::clone(&shared), &[])
    };
    let (first, second) = (one(0), one(1));
    assert_ne!(first.id(), second.id());
    assert!(first.close_within(Duration::ZERO));
    assert!(!second.health().is_ready());
    assert_eq!(hand.counts(), (1, 1));
    assert!(open_all(Vec::new()).is_empty());
}

#[test]
fn another_gpus_id_is_refused_and_nothing_is_read_of_what_is_not_built() {
    let backend = backend(&Hand::with(|_| {}));
    let other = GpuId::new("someone-else");
    assert_eq!(backend.sample(&other, 7).error_for("sample"), Some(&GpuError::DeviceNotFound));
    assert!(!backend.capabilities(&other).is_complete());
    let id = backend.id();
    assert_eq!(backend.read_limits(id).value, GpuLimits::default());
    assert!(backend.read_curve(id).value.is_none() && backend.read_power(id).value.is_empty());
    assert!(backend.detect_modifications(id).value.is_empty());
    assert!(backend.read_controls(id).value.is_empty());
    assert_eq!(reason(&backend, CapabilityId::PowerLimit).as_deref(), Some(NOT_BUILT));
    assert_eq!(reason(&backend, CapabilityId::PowerPolicies).as_deref(), Some(NVIDIA_ONLY));
}

#[test]
fn the_backend_can_go_to_any_thread() {
    let backend: Box<dyn GpuBackend> = Box::new(backend(&Hand::with(|_| {})));
    std::thread::spawn(move || assert!(backend.describe().is_available())).join().unwrap();
}
