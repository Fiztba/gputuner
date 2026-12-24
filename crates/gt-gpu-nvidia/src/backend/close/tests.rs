//! Tests of closing the libraries: what a closed backend answers to every
//! method of the trait, the wait for a call in flight, and the order of
//! closing. The closed state and the wait need no library at all. The order
//! is checked on libraries that did not load and, where this machine has
//! them, on its real ones, through the same loading the existing tests use;
//! nothing is set anywhere.

use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use gt_core::backend::{BackendHealth, GpuBackend, ItemError};
use gt_core::capability::CapabilityId;
use gt_core::ceiling::{KeyEffect, MapError, OverrideValue, PowerMap};
use gt_core::control::TuningValues;
use gt_core::error::GpuError;
use gt_core::identity::GpuId;
use gt_core::telemetry::TelemetrySample;

use super::*;
use crate::backend::power::open_platform;
use crate::nvapi::platform::PlatformClient;
use crate::nvapi::Nvapi;
use crate::nvml::Nvml;

fn backend_of(libs: Libs) -> NvidiaBackend {
    NvidiaBackend::new(Arc::new(crate::backend::Shared::new(libs)), 0, None)
}

/// A backend whose libraries did not load (and were never opened): it
/// touches no hardware, and it is not closed.
fn not_loaded() -> NvidiaBackend {
    backend_of(Libs {
        platform: Err(PlatformUnavailable::NvapiNotLoaded(NvapiError::LibraryUnavailable)),
        nvml: Err(NvmlError::LibraryUnavailable),
        nvapi: Err(NvapiError::LibraryUnavailable),
    })
}

fn says_restarting(error: &GpuError) -> bool {
    error.to_string().contains("the graphics adapter is restarting")
}

/// Every error is the sentence of a closed backend, and there is one.
fn all_restarting(errors: &[ItemError]) {
    assert!(!errors.is_empty());
    for error in errors {
        assert!(says_restarting(&error.error), "{error}");
    }
}

fn a_map() -> PowerMap {
    PowerMap {
        firmware_version: "95.06.25.00.4A".into(),
        table_offset: 0x1000,
        entry_bytes: 0x40,
        entries: 1,
        field_position: 8,
        policies: Vec::new(),
        key_effect: KeyEffect::NoValues,
    }
}

fn a_value() -> OverrideValue {
    OverrideValue { name: "romOverride00".into(), data_hex: "00".into(), record: None }
}

#[test]
fn the_sentences_say_the_adapter_is_restarting() {
    assert!(says_restarting(&restarting()));
    assert!(says_restarting(&write_refused()));
    assert!(WRITE_REFUSED_RESTARTING.contains("nothing was written"));
    assert_eq!(NvmlError::AdapterRestarting.to_string(), ADAPTER_RESTARTING);
    assert_eq!(NvapiError::AdapterRestarting.to_string(), ADAPTER_RESTARTING);
    assert_eq!(PlatformUnavailable::AdapterRestarting.to_string(), ADAPTER_RESTARTING);
    assert_eq!(GpuError::from(NvmlError::AdapterRestarting), restarting());
    assert_eq!(GpuError::from(NvapiError::AdapterRestarting), restarting());
    assert_eq!(PlatformUnavailable::AdapterRestarting.error(), Some(restarting()));
    assert!(Libs::closed().is_closed());
}

/// Every method of the trait, one after the other, on a backend whose
/// libraries are closed: none touches a library, none panics, each answers
/// at once in words that say the adapter is restarting.
#[test]
fn a_closed_backend_answers_every_method_without_a_library() {
    let b = backend_of(Libs::closed());
    let id = b.id().clone();
    let started = Instant::now();

    let description = b.describe();
    assert_eq!(description.unavailable, Some(restarting()));
    assert_eq!(description.library_version, None);
    assert!(!description.is_available());

    let capabilities = b.capabilities(&id);
    assert!(capabilities.is_complete());
    // Nothing reads; whatever would have read through a library says why
    // not. The rest give the reason they give on every machine.
    use CapabilityId as C;
    let fixed = [C::Identity, C::TempMemory];
    for capability in capabilities.value.iter() {
        assert!(!capability.state.is_readable(), "{capability:?}");
        if !fixed.contains(&capability.id) {
            let reason = capability.state.reason().unwrap_or_default();
            assert!(reason.contains("the graphics adapter is restarting"), "{capability:?}");
        }
    }

    let sample = b.sample(&id, 42);
    all_restarting(&sample.errors);
    assert_eq!(sample.value, TelemetrySample::empty(42));

    all_restarting(&b.read_limits(&id).errors);
    let curve = b.read_curve(&id);
    assert_eq!(curve.value, None);
    all_restarting(&curve.errors);
    let power = b.read_power(&id);
    all_restarting(&power.errors);
    assert!(power.value.is_empty());
    let modifications = b.detect_modifications(&id);
    all_restarting(&modifications.errors);
    assert!(modifications.value.is_empty());
    assert_eq!(b.read_override_values(&id), Err(restarting()));
    assert_eq!(b.can_read_firmware_image(&id), Err(restarting()));
    assert_eq!(b.read_firmware_image(&id), Err(restarting()));
    assert_eq!(b.encode_override_values(&id, &a_map(), &[(0x1008, 150_000)]), Err(restarting()));
    let map = b.build_power_map(&id, &[0x55, 0xAA]);
    assert_eq!(map, Err(MapError::CannotRead(ADAPTER_RESTARTING.into())));
    assert!(!map.unwrap_err().refuses_image());
    assert_eq!(b.current_identity(&id), None);
    assert_eq!(b.health(), BackendHealth::Degraded(ADAPTER_RESTARTING.into()));
    let controls = b.read_controls(&id);
    all_restarting(&controls.errors);

    // Every write is refused before anything, also one that names another
    // GPU or a value that would be refused for itself.
    let values = TuningValues { gpu_temp_limit_mc: Some(80_000), ..TuningValues::default() };
    assert_eq!(b.write_control(&id, &values), Err(write_refused()));
    assert_eq!(b.write_control(&GpuId::new("other"), &values), Err(write_refused()));
    let mem = TuningValues { memory_clock_offset_khz: Some(150_000), ..TuningValues::default() };
    assert_eq!(b.write_control(&id, &mem), Err(write_refused()));
    // Not whole MHz: refused all the same, before anything.
    let odd = TuningValues { memory_clock_offset_khz: Some(150_500), ..TuningValues::default() };
    assert_eq!(b.write_control(&id, &odd), Err(write_refused()));
    // Its reading is said with the others, in the same words.
    assert!(controls.error_for("mem_clock_offset").is_some_and(says_restarting));
    assert_eq!(b.write_platform_target(&id, 175_000), Err(write_refused()));
    assert_eq!(b.write_platform_target(&id, 0), Err(write_refused()));
    assert_eq!(b.write_override_values(&id, &[a_value()]), Err(write_refused()));
    assert_eq!(b.delete_override_values(&id, &["romOverride00".into()]), Err(write_refused()));
    assert_eq!(b.delete_override_values(&id, &["other".into()]), Err(write_refused()));

    // Closing again is closing once: true at once, still closed.
    assert!(b.close_within(Duration::ZERO));
    assert!(b.close_within(Duration::from_secs(3)));
    assert_eq!(b.health(), BackendHealth::Degraded(ADAPTER_RESTARTING.into()));
    assert!(b.is_closed());

    // The identity outside the trait reads what Windows' record holds and
    // nothing else.
    let identity = b.identity();
    all_restarting(&identity.errors);

    // None of it waited on anything.
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
}

/// A backend that was open is closed by `close_within`, and so is every
/// other backend that shares its libraries.
#[test]
fn closing_one_backend_closes_every_backend_of_its_discovery() {
    let first = not_loaded();
    let second = NvidiaBackend::new(Arc::clone(&first.libs), 1, None);
    assert!(!first.is_closed() && !second.is_closed());
    assert!(!says_restarting(&first.read_override_values(first.id()).unwrap_err()));
    assert!(second.close_within(Duration::from_secs(3)));
    for b in [&first, &second] {
        assert!(b.is_closed());
        assert_eq!(b.health(), BackendHealth::Degraded(ADAPTER_RESTARTING.into()));
        all_restarting(&b.sample(b.id(), 1).errors);
        assert_eq!(b.write_platform_target(b.id(), 175_000), Err(write_refused()));
    }
}

/// The firmware image read of a backend whose library did not load says
/// so, and another GPU's id is refused first; nothing is called.
#[test]
fn the_firmware_image_read_without_a_library_says_why() {
    let b = not_loaded();
    let id = b.id().clone();
    let missing = GpuError::LibraryUnavailable { library: "nvapi64.dll".into() };
    assert_eq!(b.can_read_firmware_image(&id), Err(missing.clone()));
    assert_eq!(b.read_firmware_image(&id), Err(missing));
    let other = GpuId::new("other");
    assert_eq!(b.can_read_firmware_image(&other), Err(GpuError::DeviceNotFound));
    assert_eq!(b.read_firmware_image(&other), Err(GpuError::DeviceNotFound));
    assert!(!b.is_closed());
}

#[test]
fn the_firmware_image_reads_errors_have_their_own_sentences() {
    use crate::backend::ceiling::image_read_error;
    use crate::nvapi::image::ImageReadError;
    let said = |error: NvapiError| image_read_error(error).to_string();
    assert_eq!(
        said(NvapiError::FunctionUnavailable("firmware image read")),
        "not supported on this hardware: this driver offers no firmware image read"
    );
    assert_eq!(
        said(NvapiError::NotSupported),
        "not supported on this hardware: the driver does not read this GPU's firmware image"
    );
    assert_eq!(
        said(NvapiError::FirmwareImage(ImageReadError::TooLong)),
        "the driver's firmware image is longer than the 1,024,000 bytes its read hands over, so \
         it was not read"
    );
    assert_eq!(said(NvapiError::Other(-130)), "NVAPI failed with vendor status -130");
    assert_eq!(
        said(NvapiError::VersionRefused("firmware image read")),
        "not supported on this hardware: firmware image read (this driver refused the buffer \
         version this build knows)"
    );
    assert_eq!(image_read_error(NvapiError::AdapterRestarting), restarting());
}

/// Holds the lock of `b`'s libraries on another thread for `hold`, and
/// returns once it is held.
fn hold_the_lock(b: &NvidiaBackend, hold: Duration) -> std::thread::JoinHandle<()> {
    let libs = Arc::clone(&b.libs);
    let (held, is_held) = mpsc::channel();
    let holder = std::thread::spawn(move || {
        let guard = libs.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        held.send(()).unwrap();
        std::thread::sleep(hold);
        drop(guard);
    });
    is_held.recv().unwrap();
    holder
}

#[test]
fn a_call_in_flight_that_does_not_end_in_time_leaves_the_backend_as_it_was() {
    let b = not_loaded();
    let before = b.health();
    let holder = hold_the_lock(&b, Duration::from_millis(1500));
    let started = Instant::now();
    assert!(!b.close_within(Duration::from_millis(200)));
    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(200), "{waited:?}");
    assert!(waited < Duration::from_millis(1200), "{waited:?}");
    // The close gave up with the call still in flight: nothing was closed
    // under it.
    {
        let libs = b.libs.try_lock();
        assert!(libs.is_err(), "the call in flight still holds the lock");
    }
    assert_ne!(before, BackendHealth::Degraded(ADAPTER_RESTARTING.into()));
    holder.join().unwrap();
}

/// A close that gave up at its limit is still owed: the adapter is stopping
/// whether or not the call in flight has ended. The first call that has the
/// lock after it makes the close itself, so that no call asked for after a
/// close reaches a library, on any backend that shares them.
#[test]
fn a_close_that_was_not_in_time_is_made_by_the_next_call_that_has_the_lock() {
    let b = not_loaded();
    let other = NvidiaBackend::new(Arc::clone(&b.libs), 1, None);
    let holder = hold_the_lock(&b, Duration::from_millis(600));
    assert!(!b.close_within(Duration::from_millis(100)));
    holder.join().unwrap();
    // The first call after it, of the other backend: answered as closed.
    all_restarting(&other.sample(other.id(), 1).errors);
    assert!(says_restarting(&b.read_override_values(b.id()).unwrap_err()));
    assert_eq!(b.write_platform_target(b.id(), 175_000), Err(write_refused()));
    for one in [&b, &other] {
        assert!(one.is_closed());
        assert_eq!(one.health(), BackendHealth::Degraded(ADAPTER_RESTARTING.into()));
    }
    // Asked again, the close has nothing left to do and says so at once.
    assert!(b.close_within(Duration::ZERO));
}

/// Without a close asked for, a call closes nothing.
#[test]
fn a_call_closes_nothing_while_no_close_was_asked_for() {
    let b = not_loaded();
    let before = b.health();
    let holder = hold_the_lock(&b, Duration::from_millis(50));
    holder.join().unwrap();
    assert!(!says_restarting(&b.read_override_values(b.id()).unwrap_err()));
    assert!(!b.is_closed());
    assert_eq!(b.health(), before);
}

#[test]
fn a_call_in_flight_that_ends_in_time_is_waited_for() {
    let b = not_loaded();
    let holder = hold_the_lock(&b, Duration::from_millis(150));
    let started = Instant::now();
    assert!(b.close_within(Duration::from_secs(3)));
    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(100), "{waited:?}");
    assert!(waited < Duration::from_secs(3), "{waited:?}");
    holder.join().unwrap();
    assert!(b.is_closed());
    assert_eq!(b.health(), BackendHealth::Degraded(ADAPTER_RESTARTING.into()));
}

#[test]
fn a_lock_poisoned_by_a_panic_is_closed_all_the_same() {
    let b = not_loaded();
    let libs = Arc::clone(&b.libs);
    let panicked = std::thread::spawn(move || {
        let _guard = libs.lock().unwrap();
        panic!("a call that panicked while it held the lock");
    })
    .join();
    assert!(panicked.is_err());
    assert!(b.libs.is_poisoned());
    assert!(b.close_within(Duration::from_secs(3)));
    assert!(b.is_closed());
}

/// What each part of `libs` is, as text that tells the closed state from
/// any other, so that a step can be compared with the state before it.
fn parts(libs: &Libs) -> [String; 3] {
    let nvml = match &libs.nvml {
        Ok(_) => "open".to_owned(),
        Err(e) => format!("{e:?}"),
    };
    let platform = match &libs.platform {
        Ok(_) => "open".to_owned(),
        Err(e) => format!("{e:?}"),
    };
    let nvapi = match &libs.nvapi {
        Ok(_) => "open".to_owned(),
        Err(e) => format!("{e:?}"),
    };
    [nvml, platform, nvapi]
}

/// Closes `libs` and checks that NVML went first, the platform
/// controller's client second and NVAPI last, each at its own step and
/// nothing else with it.
fn check_the_order(mut libs: Libs) {
    let closed = parts(&Libs::closed());
    let before = parts(&libs);
    let mut steps = Vec::new();
    libs.close_observed(|part, now| {
        let now = parts(now);
        let done = steps.len() + 1;
        for i in 0..3 {
            let want = if i < done { &closed[i] } else { &before[i] };
            assert_eq!(&now[i], want, "after {part:?}, part {i}");
        }
        steps.push(part);
    });
    assert_eq!(steps, [Part::Nvml, Part::PlatformClient, Part::Nvapi]);
    assert_eq!(steps, CLOSING_ORDER);
    assert!(libs.is_closed());
    // Closing again runs the same steps over parts that are closed.
    libs.close_observed(|_, now| assert_eq!(parts(now), closed));
    assert!(libs.is_closed());
}

#[test]
fn the_libraries_close_in_the_order_of_the_probe() {
    check_the_order(Libs {
        platform: Err(PlatformUnavailable::NoController),
        nvml: Err(NvmlError::LibraryUnavailable),
        nvapi: Err(NvapiError::LibraryUnavailable),
    });
}

/// The same with this machine's libraries, loaded as discovery loads them
/// (the client only where exactly one NVIDIA GPU answers). Loading,
/// opening the client and closing all set nothing. A machine without them
/// checks the order on what failed to load.
#[test]
fn this_machines_libraries_close_in_the_order_of_the_probe_and_open_again() {
    let nvml = Nvml::load();
    let nvapi = Nvapi::load();
    let platform = open_platform(&nvapi, 1);
    let had = (nvml.is_ok(), nvapi.is_ok());
    check_the_order(Libs { platform, nvml, nvapi });
    // Opened again in the same process, they answer as before.
    let nvml = Nvml::load();
    let nvapi = Nvapi::load();
    assert_eq!((nvml.is_ok(), nvapi.is_ok()), had);
    if let Ok(api) = &nvapi {
        assert!(api.physical_gpus().is_ok());
    }
}

/// Two sets of the libraries in one process, as a repeated discovery makes
/// beside the engine in use (`gt-service`, `supervisor/discover.rs`): the
/// one that is let go must not take the other's libraries away. Each set
/// unloads NVAPI and shuts NVML down when it goes; whether the libraries
/// count their users themselves was read from no document, so it is tried
/// here, in both orders, on the libraries this machine has. Reads only.
#[test]
fn a_set_of_libraries_that_goes_leaves_another_set_of_the_process_in_use() {
    if let Ok(first) = Nvapi::load() {
        let before = first.physical_gpus().map(|gpus| gpus.len()).ok();
        let second = Nvapi::load().expect("NVAPI loads a second time beside the first");
        assert_eq!(second.physical_gpus().map(|gpus| gpus.len()).ok(), before);
        // The newer one goes (a discovery whose result is not wanted).
        drop(second);
        let after = first.physical_gpus().map(|gpus| gpus.len()).ok();
        assert_eq!(after, before, "NVAPI still answers after the second set went");
        // The older one goes (an engine that was replaced).
        let second = Nvapi::load().expect("NVAPI loads again");
        drop(first);
        let after = second.physical_gpus().map(|gpus| gpus.len()).ok();
        assert_eq!(after, before, "NVAPI still answers after the first set went");
        eprintln!("two sets of NVAPI: {before:?} GPUs answered throughout");
    }
    if let Ok(first) = Nvml::load() {
        let name = |nvml: &Nvml| nvml.device_by_index(0).and_then(|device| device.name()).ok();
        let before = name(&first);
        let second = Nvml::load().expect("NVML loads a second time beside the first");
        assert_eq!(name(&second), before);
        drop(second);
        assert_eq!(name(&first), before, "NVML still answers after the second set went");
        let second = Nvml::load().expect("NVML loads again");
        drop(first);
        assert_eq!(name(&second), before, "NVML still answers after the first set went");
        eprintln!("two sets of NVML: the first device's name was read throughout: {}", before.is_some());
    }
}

/// The client keeps NVAPI loaded: with the `Nvapi` it was opened through
/// dropped first, it still reads, and it is closed before the library is
/// unloaded when it goes.
#[test]
fn a_client_outlives_the_nvapi_value_it_was_opened_through() {
    let Ok(api) = Nvapi::load() else { return };
    let Ok(gpus) = api.physical_gpus().map(|g| g.len()) else { return };
    if gpus != 1 {
        return;
    }
    let Ok(client) = PlatformClient::open(&api) else { return };
    let here = client.read();
    drop(api);
    assert_eq!(client.read().is_ok(), here.is_ok());
    drop(client);
}

/// The discovery of this machine, closed and opened again, as the example
/// does. Read-only.
#[test]
fn this_machines_backends_close_and_a_new_discovery_reads_again() {
    let backends = NvidiaBackend::open_all();
    let Some(first) = backends.first() else { return };
    let id = first.id().clone();
    let before = first.sample(&id, 1);
    assert!(first.close_within(Duration::from_secs(3)));
    for b in &backends {
        all_restarting(&b.sample(b.id(), 2).errors);
        assert_eq!(b.health(), BackendHealth::Degraded(ADAPTER_RESTARTING.into()));
    }
    drop(backends);
    let again = NvidiaBackend::open_all();
    let Some(first) = again.iter().find(|b| *b.id() == id) else {
        panic!("the GPU {id} was not found again");
    };
    let after = first.sample(&id, 3);
    assert_eq!(after.value.core_temp_mc.is_some(), before.value.core_temp_mc.is_some());
}
