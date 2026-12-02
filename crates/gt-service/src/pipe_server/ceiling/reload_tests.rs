//! `reload_driver`: the request on the engine in use with the watch's seam
//! driven by hand ([`HandWatcher`], which records every restart asked for
//! and answers what the test says; nothing is restarted), and over a real
//! pipe for the access level. The GPU is on the engine crate's fake
//! backend: its driver key and power policies live in memory, and the data
//! folder is a fresh folder under the system temp directory. No device is
//! restarted, no registry value is created, changed or deleted, and no
//! hardware is touched.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gt_core::ceiling::ReloadAnswer;
use gt_core::{GpuId, OverrideRequest, OverrideStatus};
use gt_engine::ceiling::journal;
use gt_engine::discovery::{DiscoveredGpu, Guarded};
use gt_engine::testing::{fake_map, fake_policies, identity, Fake, FakeCeiling, FakeClose};
use gt_ipc::methods as m;
use gt_ipc::ErrorCode;
use gt_platform::adapter_restart::RestartOutcome;
use serde_json::json;

use super::reload_driver;
use crate::adapters::{Adapters, RestartFailure};
use crate::slot::EngineSlot;
use crate::testing::{
    adapter_at, elevated_administrator, engine_in, standard_user, temp_dir, test_trust, unique_gpu,
    HandWatcher,
};

const WHO: &str = r"MACHINE\owner";
const MONDAY: u64 = 3_001;

/// A GPU of its own on the fake backend, closing as `close` says, with the
/// proof written to it in the run of Windows MONDAY by an engine in the
/// slot, and the watch over its one adapter.
struct Rig {
    dir: PathBuf,
    gpu: String,
    adapter: String,
    ceiling: FakeCeiling,
    watcher: Arc<HandWatcher>,
    adapters: Arc<Adapters>,
    slot: Arc<EngineSlot>,
}

/// The GPU `id` on the engine crate's fake backend with `ceiling` and
/// `close`.
fn gpu_of(id: &str, ceiling: &FakeCeiling, close: &FakeClose) -> DiscoveredGpu {
    let backend = Fake {
        name: "fake",
        ceiling: Some(ceiling.clone()),
        close: Some(close.clone()),
        ..Fake::default()
    };
    DiscoveredGpu {
        identity: identity(id, 0x10de, "1.0"),
        backend: Guarded::new(Box::new(backend)),
        fallback_reason: None,
        identity_errors: Vec::new(),
    }
}

impl Rig {
    fn new(tag: &str, close: FakeClose, slot: EngineSlot, proof: bool) -> Self {
        let (dir, gpu, ceiling) = (temp_dir(tag), unique_gpu(tag), FakeCeiling::new());
        let image: Vec<u8> = (0..640u32).map(|i| (i % 233) as u8).collect();
        ceiling.set_map(&image, Ok(fake_map()));
        ceiling.set_power(Some(fake_policies()));
        let mut engine = engine_in(&dir, vec![gpu_of(&gpu, &ceiling, &close)]);
        engine.set_boot_session_source(Arc::new(|| Some(MONDAY)));
        let id = GpuId::new(gpu.as_str());
        engine.put_firmware_image(&id, &image).unwrap();
        if proof {
            engine.apply_override(&id, &OverrideRequest::proof(), WHO).unwrap();
        }
        let slot = Arc::new(slot);
        slot.install(engine);
        let adapter = format!(r"PCI\VEN_10DE&DEV_1234\{gpu}");
        let watcher = HandWatcher::new(vec![adapter_at(&adapter, 1, identity("x", 0x10de, "1.0").pci)]);
        let adapters = Adapters::new(watcher.clone(), Duration::from_millis(300));
        Self { dir, gpu, adapter, ceiling, watcher, adapters, slot }
    }

    fn written(tag: &str) -> Self {
        Self::new(tag, FakeClose::closing(), EngineSlot::new(), true)
    }

    fn id(&self) -> GpuId {
        GpuId::new(self.gpu.as_str())
    }

    fn reload(&self) -> super::Reloaded {
        let engine = self.slot.get().expect("an engine");
        reload_driver(&self.slot, &self.adapters, &engine, &self.id(), WHO)
    }

    fn record(&self) -> Option<journal::ReloadRecord> {
        journal::load(&self.dir, &test_trust(), &self.id()).unwrap().and_then(|entry| entry.reload)
    }

    fn woken(&self) -> bool {
        self.adapters.take_wake(Duration::ZERO).is_some()
    }

    fn finish(self) {
        if let Some(engine) = self.slot.take() {
            engine.shutdown_within(Duration::from_secs(5));
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn has(lines: &[String], text: &str) -> bool {
    lines.iter().any(|line| line.contains(text))
}

#[test]
fn windows_restarted_the_adapter_and_the_answer_is_restarting_with_the_time_it_began() {
    let rig = Rig::written("reload-restarting");
    let (lines, answer) = rig.reload();
    let result = answer.unwrap();
    assert_eq!(result.answer, ReloadAnswer::Restarting);
    assert_eq!(result.state.status, OverrideStatus::Written);
    let record = rig.record().expect("the record stays");
    assert_eq!(result.state.reload_begun_at_unix_s, Some(record.begun_at_unix_s));
    assert_eq!(rig.watcher.restarts(), [rig.adapter.clone()]);
    assert!(rig.slot.get().unwrap().is_closed(), "closed before the restart");
    let waiting = rig.adapters.reloads();
    assert_eq!(waiting.len(), 1);
    assert_eq!((waiting[0].gpu.clone(), waiting[0].attempt), (rig.id(), 1));
    // Every step is logged with the client's account, in order.
    let asked = format!("reload_driver by {WHO} on GPU {}", rig.gpu);
    assert!(lines.iter().all(|line| line.starts_with(&asked)), "{lines:?}");
    let at = |text: &str| lines.iter().position(|line| line.contains(text)).unwrap_or_else(|| panic!("{text}: {lines:?}"));
    let steps = [
        "records that the reload begins",
        "the engine in use was closed before the display adapter",
        "Windows is asked to restart the display adapter",
        "Windows restarted the display adapter",
        "answered restarting",
    ];
    let order: Vec<usize> = steps.iter().map(|step| at(step)).collect();
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{lines:?}");
    assert!(!rig.woken(), "the adapter's return wakes discovery");
    assert_eq!(rig.ceiling.key_now().len(), 1, "nothing deleted");
    rig.finish();
}

#[test]
fn windows_asking_for_a_restart_of_the_computer_takes_the_record_back() {
    let rig = Rig::written("reload-windows-restart");
    rig.watcher.answer_restart(Ok(RestartOutcome::WindowsRestartNeeded));
    let (lines, answer) = rig.reload();
    let result = answer.unwrap();
    assert_eq!(result.answer, ReloadAnswer::WindowsRestartNeeded);
    assert_eq!((result.state.status, result.state.reload_begun_at_unix_s), (OverrideStatus::Written, None));
    assert!(rig.record().is_none(), "taken back");
    assert!(rig.woken(), "discovery is woken");
    assert!(rig.adapters.reloads().is_empty());
    assert!(has(&lines, "Windows could not stop the display adapter"), "{lines:?}");
    assert!(has(&lines, "answered windows_restart_needed; the override stays written"), "{lines:?}");
    rig.finish();
}

#[test]
fn a_restart_that_failed_is_an_error_and_one_whose_answer_was_lost_is_taken_as_restarting() {
    let rig = Rig::written("reload-failed");
    rig.watcher.answer_restart(Err(RestartFailure {
        text: "restarting a display adapter is refused (a test)".into(),
        may_have_restarted: false,
    }));
    let (lines, answer) = rig.reload();
    let (code, message) = answer.unwrap_err();
    assert_eq!(code, ErrorCode::Internal);
    assert!(message.contains("Windows could not restart the display adapter") && message.contains("refused (a test)"), "{message}");
    assert!(rig.record().is_none() && rig.woken());
    assert!(has(&lines, "not reloaded:"), "{lines:?}");
    rig.finish();
    // Windows was asked and its answer could not be read: the adapter may be
    // restarting, the record stays, and the wait decides.
    let rig = Rig::written("reload-answer-lost");
    rig.watcher.answer_restart(Err(RestartFailure {
        text: "the device's install parameters could not be read (a test)".into(),
        may_have_restarted: true,
    }));
    let (lines, answer) = rig.reload();
    assert_eq!(answer.unwrap().answer, ReloadAnswer::Restarting);
    assert!(rig.record().is_some());
    assert_eq!(rig.adapters.reloads().len(), 1);
    assert!(has(&lines, "may have restarted it although the call did not end as it should (the device's install parameters could not be read (a test)); the adapter is taken to be restarting"), "{lines:?}");
    rig.finish();
}

/// Brief P41-R, R3: the errors the platform gives, through the seam. An
/// error of `SetupDiCallClassInstaller` itself may come after Windows
/// stopped the device, so it is answered as one whose answer could not be
/// read: `restarting`, the record stays and the wait is armed. A failure
/// before that call (setting the parameters) asked nothing: an error, the
/// record taken back, "nothing was restarted".
#[test]
fn a_failed_class_installer_call_is_restarting_and_a_failure_before_it_is_nothing_restarted() {
    use gt_platform::adapter_restart::class_installer_failed;
    use gt_platform::devices::DeviceError;
    let rig = Rig::written("reload-installer-failed");
    rig.watcher.answer_restart(Err(RestartFailure::from(class_installer_failed(0x8007_001F))));
    let (lines, answer) = rig.reload();
    let result = answer.unwrap_or_else(|failure| panic!("{failure:?}: {lines:?}"));
    assert_eq!(result.answer, ReloadAnswer::Restarting);
    let record = rig.record().expect("the record stays");
    assert_eq!(result.state.reload_begun_at_unix_s, Some(record.begun_at_unix_s));
    let waiting = rig.adapters.reloads();
    assert_eq!(waiting.len(), 1, "the wait is armed");
    assert_eq!((waiting[0].gpu.clone(), waiting[0].attempt), (rig.id(), 1));
    assert!(has(&lines, "SetupDiCallClassInstaller failed with code 0x8007001f"), "{lines:?}");
    assert!(has(&lines, "the adapter is taken to be restarting"), "{lines:?}");
    assert!(!has(&lines, "nothing was restarted"), "{lines:?}");
    assert!(!rig.woken(), "the adapter's return, or the wait, decides");
    assert_eq!(rig.ceiling.key_now().len(), 1, "nothing deleted");
    rig.finish();
    // A failure before the class installer was called.
    let rig = Rig::written("reload-params-failed");
    let before = DeviceError::Api { call: "SetupDiSetClassInstallParamsW", code: 0x8007_0005 };
    rig.watcher.answer_restart(Err(RestartFailure::from(before)));
    let (lines, answer) = rig.reload();
    let (code, message) = answer.unwrap_err();
    assert_eq!(code, ErrorCode::Internal);
    assert!(message.contains("SetupDiSetClassInstallParamsW failed") && message.contains("nothing was restarted"), "{message}");
    assert!(rig.record().is_none(), "taken back");
    assert!(rig.adapters.reloads().is_empty(), "no wait");
    assert!(rig.woken());
    assert!(has(&lines, "not reloaded:"), "{lines:?}");
    rig.finish();
}

#[test]
fn a_backend_that_does_not_close_in_time_makes_no_restart() {
    let rig = Rig::new("reload-not-closed", FakeClose::refusing(), EngineSlot::new(), true);
    let (lines, answer) = rig.reload();
    let (code, message) = answer.unwrap_err();
    assert_eq!(code, ErrorCode::Unavailable);
    assert!(message.starts_with("the graphics driver was not reloaded: a call in flight did not end within 0.3 s"), "{message}");
    assert!(rig.watcher.restarts().is_empty(), "nothing restarted");
    assert!(rig.record().is_none(), "taken back");
    assert!(rig.woken(), "discovery is woken so that a working engine returns");
    assert!(has(&lines, "the record that a reload of the graphics driver began is taken back"), "{lines:?}");
    rig.finish();
}

#[test]
fn every_refusal_restarts_nothing() {
    // Nothing written.
    let rig = Rig::new("reload-refused-none", FakeClose::closing(), EngineSlot::new(), false);
    let (lines, answer) = rig.reload();
    assert_eq!(answer.unwrap_err().0, ErrorCode::NotAvailable);
    assert!(has(&lines, "not reloaded: the override on this GPU is none"), "{lines:?}");
    assert!(rig.watcher.restarts().is_empty() && !rig.slot.get().unwrap().is_closed());
    rig.finish();
    // The adapter is not among the present ones.
    let rig = Rig::written("reload-refused-adapter");
    let none = HandWatcher::new(Vec::new());
    let adapters = Adapters::new(none.clone(), Duration::from_millis(300));
    let engine = rig.slot.get().unwrap();
    let (_, answer) = reload_driver(&rig.slot, &adapters, &engine, &rig.id(), WHO);
    let (code, message) = answer.unwrap_err();
    assert_eq!(code, ErrorCode::NotAvailable);
    assert!(message.starts_with("the GPU's display adapter is not found among the present ones"), "{message}");
    assert!(none.restarts().is_empty() && rig.record().is_none());
    rig.finish();
    // Safe Mode: no change to hardware at all.
    let rig = Rig::new("reload-refused-safe", FakeClose::closing(), EngineSlot::new().with_safe_mode(true), true);
    let (lines, answer) = rig.reload();
    assert_eq!(answer.unwrap_err().0, ErrorCode::NotAvailable);
    assert!(has(&lines, "refused: Windows is running in Safe Mode"), "{lines:?}");
    assert!(rig.watcher.restarts().is_empty() && rig.record().is_none());
    rig.finish();
    // A closed engine: the adapter is restarting.
    let rig = Rig::written("reload-refused-closed");
    rig.slot.get().unwrap().close_hardware(Duration::from_secs(1));
    let (_, answer) = rig.reload();
    assert_eq!(answer.unwrap_err(), (ErrorCode::Unavailable, gt_engine::ADAPTER_RESTARTING.to_owned()));
    assert!(rig.watcher.restarts().is_empty());
    rig.finish();
    // A reload under way.
    let rig = Rig::written("reload-refused-twice");
    rig.reload().1.unwrap();
    let engine = rig.slot.get().unwrap();
    // The new engine would refuse it the same way; the closed one says so.
    assert_eq!(rig.reload().1.unwrap_err().0, ErrorCode::Unavailable);
    drop(engine);
    assert_eq!(rig.watcher.restarts().len(), 1, "one restart");
    rig.finish();
    // The service is stopping.
    let rig = Rig::written("reload-refused-stopping");
    rig.slot.end_tuning();
    let (_, answer) = rig.reload();
    assert_eq!(answer.unwrap_err().0, ErrorCode::Unavailable);
    assert!(rig.watcher.restarts().is_empty() && rig.record().is_none());
    rig.finish();
}

/// Brief P46-F, finding 3: the request took the engine in use from its
/// session and waited for the gate; meanwhile a repeated discovery's engine
/// was taken into use in its place. The request must not close the old
/// engine and restart the adapter under the new one, which would go on
/// sampling and holding while the driver goes: it is refused with a
/// sentence the client can show, and nothing is closed or restarted.
#[test]
fn a_request_whose_engine_was_replaced_meanwhile_restarts_nothing() {
    let rig = Rig::written("reload-replaced");
    let old = rig.slot.get().unwrap();
    let mut next = engine_in(&rig.dir, vec![gpu_of(&rig.gpu, &rig.ceiling, &FakeClose::closing())]);
    next.set_boot_session_source(Arc::new(|| Some(MONDAY)));
    let (next, replaced) = rig.slot.install(next);
    assert!(Arc::ptr_eq(&replaced.unwrap(), &old));
    let (lines, answer) = reload_driver(&rig.slot, &rig.adapters, &old, &rig.id(), WHO);
    let (code, message) = answer.unwrap_err();
    assert_eq!(code, ErrorCode::Unavailable);
    assert!(message.contains("the engine in use was replaced while this request waited") && message.contains("nothing was restarted"), "{message}");
    assert!(rig.watcher.restarts().is_empty(), "nothing restarted");
    assert!(!next.is_closed() && !old.is_closed(), "nothing closed");
    assert!(rig.record().is_none(), "no record");
    assert!(has(&lines, "not reloaded: the engine in use was replaced"), "{lines:?}");
    // On the engine in the slot the request is made as usual.
    let (_, answer) = reload_driver(&rig.slot, &rig.adapters, &next, &rig.id(), WHO);
    assert_eq!(answer.unwrap().answer, ReloadAnswer::Restarting);
    assert!(next.is_closed());
    assert!(old.shutdown_within(Duration::from_secs(5)));
    drop(old);
    rig.finish();
}

#[test]
fn the_method_needs_the_override_level_and_answers_over_the_pipe() {
    use super::super::super::wire_tests::Server;
    let (dir, gpu, ceiling) = (temp_dir("reload-wire"), unique_gpu("reload-wire"), FakeCeiling::new());
    let image: Vec<u8> = (0..640u32).map(|i| (i % 229) as u8).collect();
    ceiling.set_map(&image, Ok(fake_map()));
    ceiling.set_power(Some(fake_policies()));
    let mut engine = engine_in(&dir, vec![gpu_of(&gpu, &ceiling, &FakeClose::closing())]);
    engine.set_boot_session_source(Arc::new(|| Some(MONDAY)));
    let id = GpuId::new(gpu.as_str());
    engine.put_firmware_image(&id, &image).unwrap();
    engine.apply_override(&id, &OverrideRequest::proof(), WHO).unwrap();
    let adapter = format!(r"PCI\VEN_10DE&DEV_1234\{gpu}");
    let watcher = HandWatcher::new(vec![adapter_at(&adapter, 1, identity("x", 0x10de, "1.0").pci)]);
    let adapters = Adapters::new(watcher.clone(), Duration::from_millis(300));
    // A client without `override` is refused before anything is done.
    let server = Server::start_watched(
        "reload-wire-user",
        None,
        standard_user("S-1-5-21-10-20-30-1001"),
        Default::default(),
        Arc::clone(&adapters),
    );
    server.ctx.slot.install(engine);
    let mut client = server.connect();
    let error = client.refused(m::ReloadDriver::NAME, json!({ "gpu": gpu }));
    assert_eq!(error.code, ErrorCode::AccessDenied);
    assert!(watcher.restarts().is_empty());
    drop(client);
    let engine = server.ctx.slot.take().unwrap();
    server.stop();
    // An elevated administrator: the restart is asked for.
    let engine = Arc::try_unwrap(engine).ok().expect("the only holder");
    let server = Server::start_watched(
        "reload-wire-admin",
        Some(engine),
        elevated_administrator("S-1-5-21-10-20-30-500"),
        Default::default(),
        Arc::clone(&adapters),
    );
    let mut client = server.connect();
    let result = client.ok::<m::ReloadDriver>(json!({ "gpu": gpu }));
    assert_eq!(result.answer, ReloadAnswer::Restarting);
    assert!(result.state.reload_begun_at_unix_s.is_some());
    assert_eq!(watcher.restarts(), [adapter]);
    drop(client);
    server.stop();
    let _ = fs::remove_dir_all(&dir);
}
