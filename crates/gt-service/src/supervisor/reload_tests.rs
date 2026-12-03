//! A whole reload through the supervisor, its adapter events driven by hand
//! ([`HandWatcher`], which records every restart asked for, tells the
//! watch's handler that the adapter is about to stop as Windows does, and
//! restarts nothing): the request, `Stopping`, `Arrived`, the new engine
//! and its decision; the one more restart after an unplanned load; and the
//! adapter that does not come back (part C), with the values deleted
//! through the fake display class key and, after the second restart,
//! nothing more. The GPU is on the engine crate's fake backend, whose
//! driver key and power policies live in memory; the data folder is a fresh
//! folder under the system temp directory. No device is restarted, no
//! registry value is created, changed or deleted, and no hardware is
//! touched.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicU8;

use gt_core::{GpuId, OverrideRequest, OverrideStatus};
use gt_engine::ceiling::journal::{self, Closing, JournalStatus};
use gt_engine::discovery::{DiscoveredGpu, Guarded};
use gt_engine::testing::{
    fake_map, fake_policies, identity, CeilingRegistry, Fake, FakeCeiling, FakeClose,
};
use gt_ipc::methods::ReloadDriverResult;
use gt_platform::adapter_watch::AdapterEvent::Arrived;

use super::adapter_tests::quiet;
use super::tests::Rig;
use super::*;
use crate::pipe_server::reload_driver;
use crate::testing::{adapter_at, engine_in, temp_dir, test_trust, unique_gpu, wait_for, HandWatcher};

const WHO: &str = r"MACHINE\owner";
const MONDAY: u64 = 4_001;

/// One GPU of its own with the proof written to it in MONDAY, its adapter,
/// a watcher over that adapter that tells the handler `Stopping` on every
/// restart, the display class key in memory over its driver key, and the
/// data folder every engine of the test shares.
struct Machine {
    dir: PathBuf,
    gpu: String,
    adapter: String,
    ceiling: FakeCeiling,
    registry: Arc<CeilingRegistry>,
    watcher: Arc<HandWatcher>,
    /// What the next discovery finds: [`WHOLE`], [`NO_GPU`] or
    /// [`DEGRADED`].
    finds: AtomicU8,
    /// The problem number Windows reports on the adapter's device, as the
    /// service's seam gives it to every engine; `None`: none.
    problem: Arc<std::sync::Mutex<Option<u32>>>,
}

/// What Windows says of the adapter's device, by hand.
struct Problems(Arc<std::sync::Mutex<Option<u32>>>);

impl gt_engine::ceiling::at_start::DeviceProblems for Problems {
    fn problem_of(&self, _gpu: &gt_core::GpuIdentity) -> Option<u32> {
        *self.0.lock().unwrap()
    }
}

/// The GPU whole.
const WHOLE: u8 = 0;
/// No GPU at all.
const NO_GPU: u8 = 1;
/// The GPU with its backend degraded.
const DEGRADED: u8 = 2;

impl Machine {
    fn new(tag: &str) -> Self {
        let (dir, gpu, ceiling) = (temp_dir(tag), unique_gpu(tag), FakeCeiling::new());
        let image: Vec<u8> = (0..720u32).map(|i| (i % 227) as u8).collect();
        ceiling.set_map(&image, Ok(fake_map()));
        ceiling.set_power(Some(fake_policies()));
        let registry = Arc::new(CeilingRegistry::new(ceiling.clone(), 0x10de, 0x1234, Some(MONDAY)));
        let adapter = format!(r"PCI\VEN_10DE&DEV_1234\{gpu}");
        let watcher = HandWatcher::new(vec![adapter_at(&adapter, 1, identity("x", 0x10de, "1.0").pci)]);
        watcher.stop_on_restart(true);
        let problem = Arc::new(std::sync::Mutex::new(None));
        let finds = AtomicU8::new(WHOLE);
        let machine = Self { dir, gpu, adapter, ceiling, registry, watcher, finds, problem };
        let engine = machine.engine();
        engine.put_firmware_image(&machine.id(), &image).unwrap();
        engine.apply_override(&machine.id(), &OverrideRequest::proof(), WHO).unwrap();
        engine.shutdown_within(Duration::from_secs(5));
        machine
    }

    fn id(&self) -> GpuId {
        GpuId::new(self.gpu.as_str())
    }

    /// An engine as the service starts one, in the run of Windows MONDAY,
    /// with the display class key.
    fn engine(&self) -> Engine {
        let finds = self.finds.load(Ordering::SeqCst);
        let health = match finds {
            DEGRADED => gt_core::BackendHealth::Degraded("nvml.dll could not be loaded (a test)".into()),
            _ => gt_core::BackendHealth::Ready,
        };
        let backend = Fake {
            name: "fake",
            ceiling: Some(self.ceiling.clone()),
            close: Some(FakeClose::closing()),
            health,
            ..Fake::default()
        };
        let found = DiscoveredGpu {
            identity: identity(&self.gpu, 0x10de, "1.0"),
            backend: Guarded::new(Box::new(backend)),
            fallback_reason: None,
            identity_errors: Vec::new(),
        };
        let gpus = if finds == NO_GPU { Vec::new() } else { vec![found] };
        let mut engine = engine_in(&self.dir, gpus);
        engine.set_boot_session_source(Arc::new(|| Some(MONDAY)));
        engine.use_class_key(self.registry.clone());
        engine.use_device_status(Arc::new(Problems(Arc::clone(&self.problem))));
        engine
    }

    /// The supervisor over this machine, with `timing`.
    fn rig(self: &Arc<Self>, timing: Timing) -> Rig {
        let machine = Arc::clone(self);
        Rig::start_watched(timing, self.watcher.clone(), move || Ok(machine.engine()))
    }

    /// The request of `WHO` on the engine in use.
    fn reload(&self, rig: &Rig) -> ReloadDriverResult {
        let engine = rig.slot.get().expect("an engine in use");
        let (lines, answer) = reload_driver(&rig.slot, &rig.adapters, &engine, &self.id(), WHO);
        answer.unwrap_or_else(|failure| panic!("{failure:?}: {lines:?}"))
    }

    /// The driver loads again with the board power maximum at `max_mw`,
    /// and the adapter's interface arrives.
    fn back_with(&self, max_mw: u32) {
        let mut reading = fake_policies();
        reading.policies[0].max_raw = Some(max_mw);
        self.ceiling.set_power(Some(reading));
        assert!(self.watcher.fire(Arrived, Some(&self.adapter)));
    }

    fn journal(&self) -> journal::OverrideJournal {
        journal::load(&self.dir, &test_trust(), &self.id()).unwrap().expect("a journal")
    }

    fn status(&self, rig: &Rig) -> Option<OverrideStatus> {
        let engine = rig.slot.get()?;
        if engine.is_closed() {
            return None;
        }
        engine.override_state(&self.id()).ok().map(|state| state.status)
    }

    fn lines(&self, part: &str) -> Vec<String> {
        log::capture::containing(&self.gpu).into_iter().filter(|line| line.contains(part)).collect()
    }

    fn tidy(&self, rig: Rig) {
        rig.end();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_whole_reload_brings_an_engine_that_checks_the_proof_at_once() {
    let machine = Arc::new(Machine::new("sup-reload-proof"));
    let rig = machine.rig(quiet());
    wait_for("the engine", || machine.status(&rig) == Some(OverrideStatus::Written));
    let first = rig.slot.get().unwrap();
    let answered = machine.reload(&rig);
    assert_eq!(answered.answer, gt_core::ceiling::ReloadAnswer::Restarting);
    assert!(first.is_closed());
    assert_eq!(machine.watcher.restarts(), [machine.adapter.clone()]);
    assert_eq!(rig.adapters.reloads().len(), 1, "waiting for an engine with the GPU");
    // Windows told the watch's handler first, as it does.
    let told = log::capture::containing(&machine.adapter);
    assert!(told.iter().any(|line| line.contains("Windows is about to stop the display adapter")), "{told:?}");
    machine.back_with(174_000);
    wait_for("the check made at once", || machine.status(&rig) == Some(OverrideStatus::OnTrial));
    assert!(!Arc::ptr_eq(&rig.slot.get().unwrap(), &first), "a new engine");
    // The state changes before its lines reach the log: wait for them.
    wait_for("the check's line", || {
        machine.lines("the check passed at once after the reload of the graphics driver").len() == 1
    });
    wait_for("the proof's line", || machine.lines("the proof passed, and that is recorded").len() == 1);
    wait_for("the wait to end", || rig.adapters.reloads().is_empty());
    wait_for("its line", || machine.lines("a well engine with the GPU was taken into use").len() == 1);
    assert_eq!(machine.watcher.restarts().len(), 1, "one restart");
    machine.tidy(rig);
}

#[test]
fn an_unplanned_load_is_unexpected_and_the_adapter_is_restarted_once_more_and_no_third_time() {
    let machine = Arc::new(Machine::new("sup-reload-unexpected"));
    let rig = machine.rig(quiet());
    wait_for("the engine", || machine.status(&rig) == Some(OverrideStatus::Written));
    machine.reload(&rig);
    machine.back_with(170_000);
    wait_for("the second restart", || machine.watcher.restarts().len() == 2);
    // The restart is counted before its line reaches the log.
    wait_for("its line", || machine.lines("Windows restarted the display adapter").len() == 1);
    assert!(machine.ceiling.key_now().is_empty(), "the values are deleted");
    let record = machine.journal().reload.expect("the second restart's record");
    assert_eq!(record.attempt, 2);
    assert!(matches!(machine.journal().status, JournalStatus::Closed { how: Closing::Unexpected, .. }));
    machine.back_with(175_000);
    wait_for("the driver let go", || machine.status(&rig) == Some(OverrideStatus::Unexpected));
    assert!(machine.journal().reload.is_none());
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(machine.watcher.restarts().len(), 2, "no third restart");
    machine.tidy(rig);
}

#[test]
fn an_adapter_that_does_not_come_back_is_handled_through_the_registry_alone_then_left_to_windows() {
    let machine = Arc::new(Machine::new("sup-reload-not-back"));
    let rig = machine.rig(Timing { reload_wait: Duration::from_millis(300), ..quiet() });
    wait_for("the engine", || machine.status(&rig) == Some(OverrideStatus::Written));
    machine.reload(&rig);
    // No arrival: after the wait the values go through the class key, the
    // override is closed as reload failed, and the adapter is restarted
    // once more.
    wait_for("the second restart", || machine.watcher.restarts().len() == 2);
    assert_eq!(machine.registry.deleted(), ["romOverride00"]);
    assert!(machine.ceiling.key_now().is_empty());
    assert!(matches!(machine.journal().status, JournalStatus::Closed { how: Closing::ReloadFailed, .. }));
    wait_for("the lines", || {
        machine.lines("no well engine with the GPU was taken into use within 0 s after Windows answered").len() == 1
            && machine.lines("so GPUTuner's values are deleted through the registry alone").len() == 1
    });
    // Thirty more seconds (here: the short wait) the same way: nothing
    // more is done by itself.
    wait_for("the last word", || !machine.lines("nothing more is done by itself: Windows has to be restarted").is_empty());
    wait_for("the record to be taken back", || machine.journal().reload.is_none());
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(machine.watcher.restarts().len(), 2, "never more than two");
    assert_eq!(machine.registry.deleted().len(), 1);
    machine.tidy(rig);
}

/// A reload whose new engine is not well, as `unwell` makes it, ends as an
/// adapter that does not come back: `reload_failed` through the registry
/// alone and exactly one more restart, never a third.
fn unwell_return_is_reload_failed(tag: &str, unwell: impl FnOnce(&Machine)) -> String {
    let machine = Arc::new(Machine::new(tag));
    let wait = Duration::from_millis(1_500);
    let rig = machine.rig(Timing { reload_wait: wait, ..quiet() });
    wait_for("the engine", || machine.status(&rig) == Some(OverrideStatus::Written));
    let first = rig.slot.get().unwrap();
    // From before Windows is asked: the wait cannot have begun earlier.
    let asked = Instant::now();
    machine.reload(&rig);
    unwell(&machine);
    machine.back_with(174_000);
    wait_for("the new engine", || rig.slot.get().is_some_and(|engine| !Arc::ptr_eq(&engine, &first)));
    // Taken into use, and the wait goes on. Only while the wait cannot be
    // over: on a machine so busy that the new engine came after it (seen
    // under load with a wait of 400 ms, 2026-12-02) the list being empty
    // says nothing, and what follows is checked all the same.
    let waiting = rig.adapters.reloads().len();
    if asked.elapsed() < wait {
        assert_eq!(waiting, 1, "an unwell engine ends no wait");
    }
    wait_for("the second restart", || machine.watcher.restarts().len() == 2);
    assert_eq!(machine.registry.deleted(), ["romOverride00"]);
    assert!(machine.ceiling.key_now().is_empty());
    assert!(matches!(machine.journal().status, JournalStatus::Closed { how: Closing::ReloadFailed, .. }));
    assert!(machine.lines("closed as removed at start").is_empty(), "the built row does not decide");
    wait_for("the last word", || !machine.lines("nothing more is done by itself: Windows has to be restarted").is_empty());
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(machine.watcher.restarts().len(), 2, "exactly one second restart");
    assert_eq!(machine.registry.deleted().len(), 1);
    let gpu = machine.gpu.clone();
    machine.tidy(rig);
    gpu
}

#[test]
fn a_new_engine_without_the_gpu_ends_in_reload_failed() {
    unwell_return_is_reload_failed("sup-reload-no-gpu", |machine| machine.finds.store(NO_GPU, Ordering::SeqCst));
}

#[test]
fn a_new_engine_with_its_backend_degraded_ends_in_reload_failed() {
    unwell_return_is_reload_failed("sup-reload-degraded", |machine| machine.finds.store(DEGRADED, Ordering::SeqCst));
}

#[test]
fn a_new_engine_whose_power_policies_cannot_be_read_ends_in_reload_failed() {
    unwell_return_is_reload_failed("sup-reload-unread", |machine| {
        machine.ceiling.fail_power(Some(gt_core::GpuError::other("the driver did not answer (a test)")));
    });
}

/// Brief P41-R, R2: the adapter comes back with a problem code while the
/// vendor's library still answers. The decision at start leaves it to the
/// wait, and the wait no longer finds the engine well: the values are
/// deleted, the adapter is restarted once more, `reload_failed`.
#[test]
fn a_new_engine_whose_device_reports_a_problem_ends_in_reload_failed() {
    let gpu = unwell_return_is_reload_failed("sup-reload-problem", |machine| {
        *machine.problem.lock().unwrap() = Some(43);
    });
    let lines = log::capture::containing(&gpu);
    let decided = "its display adapter's device reports a problem to Windows (code 43";
    let waits = |line: &&String| line.contains(decided) && line.contains("the wait after Windows' answer decides");
    assert!(lines.iter().any(|line| waits(&line)), "{lines:?}");
}

/// The narrower point of R2, on the service's side: a check after the
/// reload that is made after the wait's engine was taken into use (as the
/// watch's retry of one that could not read makes it; here the engine is
/// asked to decide again by hand, since the rig has no watch) leaves the
/// wait running, and what it decided is carried out: a check that passed
/// settles it at the end of the wait with nothing deleted, and one that
/// wants the adapter restarted once more has it restarted **at once**,
/// long before the wait is over (here a wait of a minute), and not
/// `reload_failed`.
#[test]
fn a_check_made_after_the_engine_was_taken_is_carried_out() {
    let cases = [("sup-reload-late-check-pass", 174_000, 1_500), ("sup-reload-late-check-wrong", 170_000, 60_000)];
    for (tag, max_mw, wait_ms) in cases {
        let machine = Arc::new(Machine::new(tag));
        let rig = machine.rig(Timing { reload_wait: Duration::from_millis(wait_ms), ..quiet() });
        wait_for("the engine", || machine.status(&rig) == Some(OverrideStatus::Written));
        let first = rig.slot.get().unwrap();
        machine.reload(&rig);
        machine.ceiling.fail_power(Some(gt_core::GpuError::other("the driver did not answer (a test)")));
        machine.back_with(max_mw);
        wait_for("the new engine", || rig.slot.get().is_some_and(|engine| !Arc::ptr_eq(&engine, &first)));
        // The supervisor looks at the waits right after it watches the new
        // engine's adapters: give it that moment before the policies answer.
        let watching = "adapter watch: watching the display adapters of the engine's GPUs";
        wait_for("the new engine's watch", || machine.lines(watching).len() == 2);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(rig.adapters.reloads().len(), 1, "{tag}: an engine that cannot read ends no wait");
        // The policies answer again, and the check is made.
        machine.ceiling.fail_power(None);
        let engine = rig.slot.get().unwrap();
        let lines = engine.override_at_start(true);
        let checked = Instant::now();
        assert!(lines.iter().any(|line| line.contains("the check after the driver loaded is made at once")), "{tag}: {lines:?}");
        drop(engine);
        if max_mw == 174_000 {
            assert_eq!(machine.status(&rig), Some(OverrideStatus::OnTrial));
            wait_for("the end of the wait", || rig.adapters.reloads().is_empty());
            let settled = "was settled within the wait after Windows answered restart 1";
            let deadline = Instant::now() + Duration::from_secs(30);
            while machine.lines(settled).is_empty() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(machine.lines(settled).len(), 1, "{tag}: {:?}", machine.lines(""));
            assert_eq!(machine.watcher.restarts().len(), 1, "{tag}: no second restart");
            assert!(machine.registry.deleted().is_empty(), "{tag}: nothing deleted through the registry");
            assert_eq!(machine.ceiling.key_now().len(), 1, "{tag}");
        } else {
            assert!(machine.ceiling.key_now().is_empty(), "{tag}: the check deleted the values");
            let deadline = Instant::now() + Duration::from_secs(30);
            while machine.watcher.restarts().len() < 2 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(machine.watcher.restarts().len(), 2, "{tag}: {lines:?} {:?}", machine.lines(""));
            // At once: the wait of a minute has hardly begun.
            assert!(checked.elapsed() < Duration::from_secs(30), "{tag}: {:?}", checked.elapsed());
            assert!(matches!(machine.journal().status, JournalStatus::Closed { how: Closing::Unexpected, .. }), "{tag}");
            assert!(machine.registry.deleted().is_empty(), "{tag}: not reload_failed");
            machine.back_with(175_000);
            wait_for("the driver let go", || machine.status(&rig) == Some(OverrideStatus::Unexpected));
            std::thread::sleep(Duration::from_millis(1_000));
            assert_eq!(machine.watcher.restarts().len(), 2, "{tag}: no third restart");
        }
        machine.tidy(rig);
    }
}

/// Brief P46-F, finding 1 (a): the call that restarts the adapter fails in
/// a way that may have restarted it, and Windows did not: no notice comes,
/// the interface is still there, and the supervisor's own look brings a new
/// engine on a driver that never reloaded. Its check finds every touched
/// maximum at factory. That is no verdict: the override stays written, no
/// proof is recorded, and the record is taken back, so that the next
/// request is not refused as one under way.
#[test]
fn a_restart_windows_did_not_make_is_no_verdict_and_records_no_proof() {
    let machine = Arc::new(Machine::new("sup-reload-unseen"));
    let timing = Timing {
        notice_wait: Duration::from_millis(100),
        presence_every: Duration::from_millis(50),
        ..quiet()
    };
    let rig = machine.rig(timing);
    wait_for("the engine", || machine.status(&rig) == Some(OverrideStatus::Written));
    let first = rig.slot.get().unwrap();
    machine.watcher.answer_restart(Err(crate::adapters::RestartFailure {
        text: "SetupDiCallClassInstaller failed (a test)".into(),
        may_have_restarted: true,
    }));
    assert_eq!(machine.reload(&rig).answer, gt_core::ceiling::ReloadAnswer::Restarting);
    assert!(machine.journal().reload.is_some_and(|record| record.restarted.is_none()), "nothing says it restarted");
    // Windows did not restart it: no notice, and its interface is there.
    machine.watcher.set_interface(&machine.adapter, true);
    wait_for("the new engine", || rig.slot.get().is_some_and(|engine| !Arc::ptr_eq(&engine, &first)));
    let not_made = "the reload was not made, so nothing can be said of the values";
    wait_for("its decision", || {
        !machine.lines(not_made).is_empty()
            || machine.status(&rig).is_some_and(|status| status != OverrideStatus::Written)
    });
    assert_eq!(machine.status(&rig), Some(OverrideStatus::Written), "{:?}", machine.lines(""));
    wait_for("its line", || !machine.lines(not_made).is_empty());
    let journal = machine.journal();
    assert!(journal.is_written() && journal.reload.is_none() && journal.check.is_none(), "{journal:?}");
    assert_eq!(machine.ceiling.key_now().len(), 1, "nothing deleted");
    let engine = rig.slot.get().unwrap();
    assert_eq!(engine.override_state(&machine.id()).unwrap().proof, None, "no proof recorded");
    assert!(machine.lines("the proof failed").is_empty() && machine.lines("closed as ineffective").is_empty());
    wait_for("the wait to end", || rig.adapters.reloads().is_empty());
    // The next request is not refused as one under way.
    drop(engine);
    assert_eq!(machine.reload(&rig).answer, gt_core::ceiling::ReloadAnswer::Restarting);
    machine.tidy(rig);
}

/// The same failed call, where Windows did restart the adapter: the watch
/// saw it stop while the call was made, so the restart is known, and a
/// driver that reports the factory values after it is `ineffective` as
/// before, with the proof recorded as failed.
#[test]
fn a_restart_the_watch_saw_keeps_the_verdict() {
    let machine = Arc::new(Machine::new("sup-reload-seen"));
    let rig = machine.rig(quiet());
    wait_for("the engine", || machine.status(&rig) == Some(OverrideStatus::Written));
    machine.watcher.answer_restart(Err(crate::adapters::RestartFailure {
        text: "SetupDiCallClassInstaller failed (a test)".into(),
        may_have_restarted: true,
    }));
    machine.watcher.stop_on_any_restart(true);
    machine.reload(&rig);
    let record = machine.journal().reload.expect("under way");
    let seen = record.restarted.expect("known to have happened");
    assert!(seen.contains("the adapter watch saw the display adapter") && seen.contains("stop"), "{seen}");
    machine.back_with(175_000);
    wait_for("the verdict", || machine.status(&rig) == Some(OverrideStatus::Ineffective));
    wait_for("the proof's line", || machine.lines("the proof failed, and that is recorded").len() == 1);
    machine.tidy(rig);
}

/// An arrival the watch sees after a call whose answer was lost is the
/// evidence too: the discovery it wakes records it before the new engine
/// decides, and the verdict stands.
#[test]
fn an_arrival_after_a_lost_answer_is_evidence_of_the_restart() {
    let machine = Arc::new(Machine::new("sup-reload-arrived"));
    let rig = machine.rig(quiet());
    wait_for("the engine", || machine.status(&rig) == Some(OverrideStatus::Written));
    machine.watcher.answer_restart(Err(crate::adapters::RestartFailure {
        text: "the device's install parameters could not be read (a test)".into(),
        may_have_restarted: true,
    }));
    machine.reload(&rig);
    assert!(machine.journal().reload.is_some_and(|record| record.restarted.is_none()));
    machine.back_with(175_000);
    wait_for("the verdict", || machine.status(&rig) == Some(OverrideStatus::Ineffective));
    // The evidence is in the record before the engine decides; the
    // discovery writes its lines to the log after it has decided, so the
    // line is waited for (the verdict was seen without it once under load,
    // 2026-12-02).
    let known = "the restart of the display adapter is known to have happened";
    wait_for("the line of the evidence", || !machine.lines(known).is_empty());
    let seen = machine.lines(known);
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert!(seen[0].contains("arrive"), "{seen:?}");
    machine.tidy(rig);
}

#[test]
fn a_well_engine_late_in_the_wait_ends_it() {
    let machine = Arc::new(Machine::new("sup-reload-late"));
    let wait = Duration::from_millis(3_000);
    let rig = machine.rig(Timing { reload_wait: wait, ..quiet() });
    wait_for("the engine", || machine.status(&rig) == Some(OverrideStatus::Written));
    let answered = Instant::now();
    machine.reload(&rig);
    // Late in the wait (here: two of its three seconds).
    std::thread::sleep(Duration::from_millis(2_000));
    machine.back_with(174_000);
    wait_for("the wait to end", || rig.adapters.reloads().is_empty());
    assert!(answered.elapsed() < wait, "ended within the wait: {:?}", answered.elapsed());
    wait_for("the check made at once", || machine.status(&rig) == Some(OverrideStatus::OnTrial));
    std::thread::sleep(wait.saturating_sub(answered.elapsed()) + Duration::from_millis(300));
    assert_eq!(machine.watcher.restarts().len(), 1, "no second restart");
    assert!(machine.registry.deleted().is_empty());
    machine.tidy(rig);
}
