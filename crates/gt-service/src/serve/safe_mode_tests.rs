//! A whole run of the service in Safe Mode, on a private pipe name: the
//! app's override values are deleted at start and the journal closed as
//! `removed_in_safe_mode`, nothing is applied (a profile marked "apply at
//! start" is not), every write over the pipe is refused, and each step is
//! in the log.
//!
//! The GPU is on the engine crate's fake backend: its driver key is a list
//! held in memory, and the class key the removal walks is a fake over that
//! same list ([`CeilingRegistry`]). No registry value is created, changed or
//! deleted anywhere, no hardware is touched, and the data folder is a fresh
//! folder under the system temp directory.

use std::sync::atomic::{AtomicBool, Ordering};

use gt_core::{GpuId, OverrideRequest};
use gt_engine::ceiling::journal::{self, Closing, JournalStatus};
use gt_engine::discovery::{DiscoveredGpu, Guarded};
use gt_engine::testing::{fake_map, fake_policies, identity, CeilingRegistry, Fake, FakeCeiling, FakeLimit};
use gt_ipc::methods as m;
use gt_ipc::ErrorCode;
use serde_json::json;

use super::tests::fast;
use super::*;
use crate::pipe_server::wire_tests::Client;
use crate::safe_mode::{SAFE_MODE_MESSAGE, SAFE_MODE_START};
use crate::testing::{
    engine_in, in_session, kept_and_marked, open_client, start_record, system_client, temp_dir,
    test_pipe_name, test_trust, unique_gpu, wait_for, Asked, HandRegistration, MONDAY, TUESDAY,
};

/// A GPU with a temperature limit and a driver key, both in memory.
fn gpu_with(id: &str, limit: &FakeLimit, ceiling: &FakeCeiling) -> DiscoveredGpu {
    let backend = Fake {
        name: "fake",
        limit: Some(limit.clone()),
        ceiling: Some(ceiling.clone()),
        ..Fake::default()
    };
    DiscoveredGpu {
        identity: identity(id, 0x10de, "1.0"),
        backend: Guarded::new(Box::new(backend)),
        fallback_reason: None,
        identity_errors: Vec::new(),
    }
}

#[test]
fn in_safe_mode_the_override_is_removed_at_start_and_nothing_is_applied_or_written() {
    let dir = temp_dir("serve-safe-mode");
    let (gpu, limit, ceiling) = (unique_gpu("safe-mode"), FakeLimit::laptop(), FakeCeiling::new());
    let id = GpuId::new(gpu.as_str());
    // A profile kept and marked "apply at start", and the proof written in
    // the run of Windows MONDAY.
    kept_and_marked(&dir, &gpu, &limit);
    let image: Vec<u8> = (0..512u32).map(|i| (i % 239) as u8).collect();
    ceiling.set_map(&image, Ok(fake_map()));
    ceiling.set_power(Some(fake_policies()));
    let writer = in_session(engine_in(&dir, vec![gpu_with(&gpu, &limit, &ceiling)]), Some(MONDAY));
    writer.put_firmware_image(&id, &image).unwrap();
    writer.apply_override(&id, &OverrideRequest::proof(), r"MACHINE\owner").unwrap();
    assert!(writer.shutdown_within(Duration::from_secs(5)));
    drop(writer);
    let written = ceiling.key_now();
    assert_eq!(written.len(), 1);
    let made = limit.writes();

    // Windows starts in Safe Mode on TUESDAY.
    let name = test_pipe_name("safe-mode");
    let stop = Stop::new();
    let start = {
        let (dir, gpu, limit, ceiling) = (dir.clone(), gpu.clone(), limit.clone(), ceiling.clone());
        move || Ok(in_session(engine_in(&dir, vec![gpu_with(&gpu, &limit, &ceiling)]), Some(TUESDAY)))
    };
    let asked = Asked::default();
    let service = Service {
        pipe_name: name.clone(),
        stop: Arc::clone(&stop),
        start_engine: Arc::new(start),
        reload_settings: Box::new(|_| {}),
        identify: system_client(),
        limits: Limits::default(),
        timing: fast(),
        adapters: crate::testing::HandWatcher::new(Vec::new()),
        frames: crate::frames::Frames::new(crate::testing::HandFrames::new()),
        without_pipe: WithoutPipe::CarryOn,
        registration: Some(Box::new(HandRegistration {
            registered: Ok(false),
            register: Ok(()),
            asked: asked.clone(),
        })),
    };
    let safe = SafeMode {
        data_dir: Ok(dir.clone()),
        trust: test_trust(),
        registry: Box::new(CeilingRegistry::new(ceiling.clone(), 0x10de, 0x1234, Some(TUESDAY))),
    };
    let ready = Arc::new(AtomicBool::new(false));
    let became_ready = Arc::clone(&ready);
    let run = thread::spawn(move || {
        serve_in(service, Some(safe), || became_ready.store(true, Ordering::SeqCst))
    });
    wait_for("the service to own its pipe", || ready.load(Ordering::SeqCst));
    let mut client = Client { pipe: open_client(&name), next_id: 1 };
    wait_for("discovery to finish", || client.call(m::GetSystem::NAME, json!({})).outcome.is_ok());

    // The values are gone, and the journal is closed as removed in Safe Mode.
    assert!(ceiling.key_now().is_empty());
    let entry = journal::load(&dir, &test_trust(), &id).unwrap().unwrap();
    assert!(matches!(entry.status, JournalStatus::Closed { how: Closing::RemovedInSafeMode, .. }));
    let state = client.call(m::GetOverride::NAME, json!({ "gpu": gpu })).outcome.unwrap();
    assert_eq!(state["state"]["status"], "removed_in_safe_mode");
    // Nothing was applied: not the profile marked for start, not the hold.
    assert_eq!(limit.writes(), made, "nothing was written to the GPU");
    assert_eq!(start_record(&dir, &gpu), None, "no start-up apply was begun");

    // Every write over the pipe is refused with the sentence for it.
    let writes = [
        (m::Apply::NAME, json!({ "gpu": gpu, "values": { "gpu_temp_limit_mc": 80_000 } })),
        (m::Revert::NAME, json!({ "gpu": gpu })),
        (m::ApplyOverride::NAME, json!({ "gpu": gpu, "request": { "proof": true } })),
        (m::RemoveOverride::NAME, json!({ "gpu": gpu })),
        (m::KeepOverride::NAME, json!({ "gpu": gpu })),
        (m::RemoveForeignOverride::NAME, json!({ "gpu": gpu })),
    ];
    for (method, params) in writes {
        let error = client.call(method, params).outcome.unwrap_err();
        assert_eq!((error.code, error.message.as_str()), (ErrorCode::NotAvailable, SAFE_MODE_MESSAGE), "{method}");
    }
    assert_eq!(limit.writes(), made);
    assert!(ceiling.key_now().is_empty());

    // Every step is in the log.
    assert_eq!(log::capture::containing(SAFE_MODE_START).len(), 1);
    let deleted = format!(
        "Safe Mode: Deleted romOverride00 = {} in the driver key 0000 (Fake NVIDIA adapter).",
        written[0].data_hex
    );
    assert_eq!(log::capture::containing(&deleted).len(), 1, "{deleted}");
    let closed = format!(
        "Safe Mode: Override journal {} (GPU {gpu}): closed as removed in Safe Mode.",
        journal::journal_file_name(&id)
    );
    assert_eq!(log::capture::containing(&closed).len(), 1, "{closed}");
    // The registration is not looked at: Windows started the service by it.
    assert!(asked.all().is_empty());
    let recovery = "tuning recovery: Windows is running in Safe Mode, so nothing is put back";
    assert!(!log::capture::containing(recovery).is_empty());
    assert!(!log::capture::containing("start-up apply: Windows is running in Safe Mode, so nothing is applied at start").is_empty());
    let refused = log::capture::containing(&format!("GPU {gpu}"));
    let refused: Vec<&String> =
        refused.iter().filter(|line| line.contains("refused: Windows is running in Safe Mode")).collect();
    assert_eq!(refused.len(), 6, "{refused:?}");

    drop(client);
    stop.request();
    let outcome = run.join().unwrap();
    assert!(!outcome.abandon);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_start_outside_safe_mode_puts_a_missing_registration_back() {
    let (asked, name, stop) = (Asked::default(), test_pipe_name("safe-mode-again"), Stop::new());
    let service = Service {
        pipe_name: name.clone(),
        stop: Arc::clone(&stop),
        start_engine: Arc::new(|| Ok(crate::testing::engine_without_gpus())),
        reload_settings: Box::new(|_| {}),
        identify: system_client(),
        limits: Limits::default(),
        timing: fast(),
        adapters: crate::testing::HandWatcher::new(Vec::new()),
        frames: crate::frames::Frames::new(crate::testing::HandFrames::new()),
        without_pipe: WithoutPipe::CarryOn,
        registration: Some(Box::new(HandRegistration {
            registered: Ok(false),
            // An answer of this run's own, to find its line in the log.
            register: Err(name.clone()),
            asked: asked.clone(),
        })),
    };
    let run = thread::spawn(move || serve_in(service, None, || {}));
    wait_for("the registration", || !log::capture::containing(&format!("({name})")).is_empty());
    assert_eq!(asked.all(), ["registered", "register"]);
    stop.request();
    assert_eq!(run.join().unwrap().exit_code(), 0, "it is no reason to stop");
}
