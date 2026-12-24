//! The backend over a library of the test's own. The generic backend inside
//! has an adapter no machine has, so nothing live is read of a GPU. When the
//! library is started again is tested where that is decided
//! (`gt_core::library`).

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

use gt_core::library::Start;
use gt_core::{BusLocation, PciIds};
use gt_gpu_generic::Luid;

use super::*;
use crate::adlx::{Metrics, Supported};
use crate::readings::tests::card;

const LUID: Luid = Luid { high: 0x7FFF_FFFF, low: 0xFFFF_FFFE };
const EVERYTHING: [Metric; 11] = [
    Metric::Usage,
    Metric::Clock,
    Metric::MemoryClock,
    Metric::Temperature,
    Metric::Hotspot,
    Metric::ChipPower,
    Metric::BoardPower,
    Metric::FanSpeed,
    Metric::Voltage,
    Metric::MemoryTemperature,
    Metric::FanDuty,
];

/// What the test's library does.
#[derive(Default)]
struct Script {
    /// It does not start.
    refuses: Option<AdlxError>,
    /// Every reading fails with this.
    broken: Option<AdlxError>,
    /// The library does not list the GPU.
    lists_another: bool,
    /// The GPU is a processor's own.
    integrated: bool,
    supported: Option<Vec<Metric>>,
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
        hand.set(change);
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

impl MetricsLibrary for Fake {
    fn version(&self) -> String {
        "1.5".into()
    }
    fn adapters(&self) -> &[Adapter] {
        &self.adapters
    }
    fn metrics(&self, adapter: usize) -> Result<Metrics, AdlxError> {
        assert_eq!(adapter, 1, "the adapter is found by its LUID");
        let script = self.hand.script.lock().unwrap();
        script.broken.clone().map_or_else(|| Ok(card()), Err)
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.hand.dropped.fetch_add(1, Ordering::SeqCst);
    }
}

fn start_of(hand: &Arc<Hand>) -> Start<Box<dyn MetricsLibrary>, AdlxError> {
    let hand = Arc::clone(hand);
    Box::new(move || {
        let script = hand.script.lock().unwrap();
        hand.started.fetch_add(1, Ordering::SeqCst);
        if let Some(error) = &script.refuses {
            return Err(error.clone());
        }
        let metrics = script.supported.clone().unwrap_or(EVERYTHING.to_vec());
        let supported = metrics.into_iter().fold(Supported::default(), Supported::with);
        let other = Adapter { luid: Luid { high: 0, low: 7 }, card: true, supported };
        let luid = if script.lists_another { Luid { high: 0, low: 8 } } else { LUID };
        let ours = Adapter { luid, card: !script.integrated, supported };
        Ok(Box::new(Fake { hand: Arc::clone(&hand), adapters: vec![other, ours] }))
    })
}

fn info() -> AdapterInfo {
    AdapterInfo {
        description: "Test Graphics".into(),
        vendor_id: 0x1002,
        device_id: 0x1234,
        subsystem_vendor_id: 1,
        subsystem_device_id: 2,
        revision: 4,
        luid: LUID,
        dedicated_video_memory_bytes: 1 << 34,
    }
}

fn device() -> DisplayAdapter {
    let pci = PciIds {
        vendor_id: 0x1002,
        device_id: 0x1234,
        subsystem_vendor_id: None,
        subsystem_device_id: None,
        revision_id: None,
    };
    DisplayAdapter {
        instance_id: "PCI\\TEST".into(),
        pci: Some(pci),
        bus: Some(BusLocation { domain: 0, bus: 3, device: 0, function: 0 }),
        description: None,
        driver_version: Some("32.0.1.2".into()),
        driver_date: Some("1-2-2026".into()),
    }
}

/// The backend over `hand`, which waits for nothing before it tries again.
fn backend(hand: &Arc<Hand>) -> AmdBackend {
    let shared = Arc::new(Closing::new(Shared::new(start_of(hand), [Duration::ZERO; 3])));
    AmdBackend::new(GenericBackend::new(0, info()), shared, &[device()])
}

fn refused() -> AdlxError {
    AdlxError::Code { call: "ADLXInitialize", code: 3 }
}

fn reason(backend: &AmdBackend, id: CapabilityId) -> Option<String> {
    let set = backend.capabilities(backend.id()).value;
    set.state(id).unwrap().reason().map(str::to_owned)
}

#[test]
fn a_card_shows_everything_the_library_has() {
    let backend = backend(&Hand::with(|_| {}));
    let sample = backend.sample(backend.id(), 1);
    assert!(sample.errors.iter().all(|error| error.item != LIBRARY_ITEM), "{:?}", sample.errors);
    let sample = sample.value;
    assert_eq!((sample.power_mw, sample.gpu_util_percent), (Some(304_500), Some(98)));
    assert_eq!((sample.core_temp_mc, sample.hotspot_temp_mc), (Some(61_500), Some(78_250)));
    assert_eq!((sample.memory_temp_mc, sample.core_voltage_uv), (Some(84_000), Some(1_093_000)));
    assert_eq!((sample.core_clock_khz, sample.memory_clock_khz), (Some(2_505_000), Some(2_487_000)));
    assert_eq!(sample.fans.len(), 1);
    // AMD's library does not say what limits: that is no "nothing limits".
    assert_eq!(sample.limiter, None);
    assert_eq!(sample.memory_total_bytes, Some(1 << 34));

    let set = backend.capabilities(backend.id()).value;
    assert_eq!(set.len(), CapabilityId::GPU.len());
    // Nothing can be set.
    assert!(set.iter().all(|capability| !capability.state.is_writable()));
    use CapabilityId as C;
    for id in [C::PowerDraw, C::TempCore, C::TempHotspot, C::TempMemory, C::Clocks, C::Voltage, C::Fans] {
        assert_eq!(set.state(id), Some(&CapabilityState::ReadOnly), "{id}");
    }
    assert_eq!(reason(&backend, C::LimiterReasons).as_deref(), Some(NO_LIMITER));
    assert_eq!(reason(&backend, C::PowerLimit).as_deref(), Some(NOT_BUILT));
    assert_eq!(reason(&backend, C::PowerPolicies).as_deref(), Some(NVIDIA_ONLY));
}

#[test]
fn a_processors_own_graphics_show_no_power() {
    let few = vec![Metric::Usage, Metric::Clock, Metric::ChipPower];
    let backend = backend(&Hand::with(|script| {
        script.integrated = true;
        script.supported = Some(few);
    }));
    assert_eq!(backend.sample(backend.id(), 1).value.power_mw, None);
    assert_eq!(reason(&backend, CapabilityId::PowerDraw).as_deref(), Some(WHOSE_POWER));
    assert_eq!(reason(&backend, CapabilityId::Clocks), None);
    assert_eq!(reason(&backend, CapabilityId::Voltage).as_deref(), Some(NOT_REPORTED));
    assert_eq!(reason(&backend, CapabilityId::Fans).as_deref(), Some(NO_FANS_OF_ITS_OWN));
}

#[test]
fn what_the_library_has_no_value_for_stays_windows() {
    let adapter = Adapter { luid: LUID, card: true, supported: Supported::default() };
    let windows = TelemetrySample {
        gpu_util_percent: Some(12),
        core_temp_mc: Some(40_000),
        memory_used_bytes: Some(5),
        ..TelemetrySample::empty(1)
    };
    let mut sample = windows.clone();
    fill(&mut sample, &adapter, Readings::default());
    assert_eq!(sample, windows);
    fill(&mut sample, &adapter, Readings::of(&card()));
    assert_eq!((sample.gpu_util_percent, sample.core_temp_mc), (Some(98), Some(61_500)));
    assert_eq!(sample.memory_used_bytes, Some(5));
}

#[test]
fn who_the_gpu_is_does_not_depend_on_the_library() {
    let with = backend(&Hand::with(|_| {})).identity();
    assert!(with.is_complete());
    assert_eq!(with.value.id.as_str(), "generic:1002:1234:0");
    assert_eq!(with.value.vendor, GpuVendor::Amd);
    assert_eq!(with.value.driver.version.as_deref(), Some("32.0.1.2"));
    assert_eq!(with.value.bus.map(|bus| bus.bus), Some(3));
    // Three that are no fault, and one that is reported.
    for (error, reported) in [
        (AdlxError::NotInstalled, false),
        (AdlxError::TooOld, false),
        (AdlxError::SignedOut, false),
        (refused(), true),
    ] {
        let without = backend(&Hand::with(|script| script.refuses = Some(error)));
        let identity = without.identity();
        assert_eq!(identity.value, with.value);
        assert_eq!(identity.error_for(LIBRARY_ITEM).is_some(), reported);
        assert_eq!(without.current_identity(without.id()), Some(with.value.clone()));
        assert_eq!(without.current_identity(&GpuId::new("other")), None);
        // Nothing here asks for the discovery to be repeated.
        assert_eq!(without.health(), BackendHealth::Ready);
        assert!(without.describe().is_available());
    }
}

#[test]
fn without_the_library_windows_readings_remain_and_the_reason_is_said() {
    let hand = Hand::with(|script| script.refuses = Some(AdlxError::NotInstalled));
    let missing = backend(&hand);
    for at in 1..20 {
        let sample = missing.sample(missing.id(), at);
        assert!(sample.errors.iter().all(|error| error.item != LIBRARY_ITEM));
        assert_eq!(sample.value.memory_total_bytes, Some(1 << 34));
        assert_eq!(sample.value.core_clock_khz, None);
    }
    assert_eq!(hand.counts(), (1, 0));
    assert_eq!(missing.describe().library_version, None);
    let why = reason(&missing, CapabilityId::Clocks).unwrap();
    assert!(why.contains("no ADLX library"), "{why}");

    let unlisted = backend(&Hand::with(|script| script.lists_another = true));
    let sample = unlisted.sample(unlisted.id(), 1);
    assert!(sample.errors.iter().all(|error| error.item != LIBRARY_ITEM));
    assert_eq!(
        reason(&unlisted, CapabilityId::Clocks).as_deref(),
        Some("AMD's library does not list this GPU")
    );
    // A fault is in every sample.
    let faulty = backend(&Hand::with(|script| script.refuses = Some(refused())));
    assert!(faulty.sample(faulty.id(), 1).error_for(LIBRARY_ITEM).is_some());
}

#[test]
fn a_service_reads_again_once_somebody_has_signed_in() {
    let hand = Hand::with(|script| script.refuses = Some(AdlxError::SignedOut));
    let backend = backend(&hand);
    // Far more passes than a failing library is given tries.
    for at in 1..100 {
        let sample = backend.sample(backend.id(), at);
        assert!(sample.errors.iter().all(|error| error.item != LIBRARY_ITEM));
        assert_eq!(sample.value.core_clock_khz, None);
    }
    let why = reason(&backend, CapabilityId::Clocks).unwrap();
    assert!(why.contains("signed in to Windows"), "{why}");
    // Signed in.
    hand.set(|script| script.refuses = None);
    assert_eq!(backend.sample(backend.id(), 100).value.core_clock_khz, Some(2_505_000));
    assert_eq!(reason(&backend, CapabilityId::Clocks), None);
    assert_eq!(backend.describe().library_version.as_deref(), Some("1.5"));
    let started = hand.counts().0;
    // Signed out: the library is ended in the pass that hears of it.
    hand.set(|script| script.broken = Some(AdlxError::SignedOut));
    assert_eq!(backend.sample(backend.id(), 101).value.core_clock_khz, None);
    assert_eq!(hand.counts(), (started, 1));
    // Somebody else signs in.
    hand.set(|script| script.broken = None);
    assert_eq!(backend.sample(backend.id(), 102).value.core_clock_khz, Some(2_505_000));
    assert_eq!(hand.counts(), (started + 1, 1));
}

#[test]
fn a_closed_backend_says_so_and_calls_nothing() {
    let hand = Hand::with(|_| {});
    let backend = backend(&hand);
    backend.sample(backend.id(), 1);
    assert!(backend.close_within(Duration::ZERO) && backend.close_within(Duration::ZERO));
    let restarting = |text: String| assert!(text.contains("the graphics adapter is restarting"), "{text}");
    for at in 2..20 {
        let sample = backend.sample(backend.id(), at);
        assert_eq!(sample.value, TelemetrySample::empty(at));
        restarting(sample.errors[0].error.to_string());
    }
    restarting(reason(&backend, CapabilityId::Clocks).unwrap());
    restarting(backend.health().degraded_reason().unwrap().to_owned());
    restarting(backend.describe().unavailable.unwrap().to_string());
    assert!(backend.identity().error_for(LIBRARY_ITEM).is_some());
    // It was given back once, and is not started again.
    assert_eq!(hand.counts(), (1, 1));
}

#[test]
fn every_gpu_of_a_discovery_shares_the_library() {
    let hand = Hand::with(|_| {});
    let shared = Arc::new(Closing::new(Shared::new(start_of(&hand), RETRY_AFTER)));
    let one = |index| AmdBackend::new(GenericBackend::new(index, info()), Arc::clone(&shared), &[]);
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
}

#[test]
fn the_backend_can_go_to_any_thread() {
    let backend: Box<dyn GpuBackend> = Box::new(backend(&Hand::with(|_| {})));
    std::thread::spawn(move || assert!(backend.describe().is_available())).join().unwrap();
}
