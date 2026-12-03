//! The restarts that wait for an engine with their GPU, and the evidence
//! that a restart happened, on their own (brief P46-F, findings 1 and 5).
//! The engines are the service's test engines on its fake backend; one of
//! them hangs in its read of the power side, as a vendor call can. Nothing
//! asks Windows anything, and nothing is restarted.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gt_core::GpuId;
use gt_platform::adapter_watch::AdapterEvent;

use super::super::Adapters;
use crate::slot::EngineSlot;
use crate::testing::{engine_with_gpus, power_stuck_gpu, wait_for, Gate, HandWatcher};

fn adapters() -> Arc<Adapters> {
    Adapters::new(HandWatcher::new(Vec::new()), Duration::from_millis(300))
}

/// Finding 5: `engine_taken` judges each waiting restart with a vendor call
/// (`well_for_reload` reads the power side). A call that hangs there must
/// not keep a client inside the gate from noting Windows' answer to its
/// restart, and an entry noted meanwhile is neither lost nor judged.
#[test]
fn a_vendor_call_that_hangs_while_an_engine_is_taken_blocks_no_answer() {
    let gate = Gate::new();
    let engine = Arc::new(engine_with_gpus(vec![power_stuck_gpu("g0", &gate)]));
    let adapters = adapters();
    adapters.reload_answered(&GpuId::new("g0"), "a0", 1);
    let taking = {
        let (adapters, engine) = (Arc::clone(&adapters), Arc::clone(&engine));
        std::thread::spawn(move || adapters.engine_taken(&engine))
    };
    wait_for("the vendor call to hang", || gate.reached());
    // A client inside the gate notes Windows' answer to another restart.
    let noted = Arc::new(AtomicBool::new(false));
    let noting = {
        let (adapters, noted) = (Arc::clone(&adapters), Arc::clone(&noted));
        std::thread::spawn(move || {
            adapters.reload_answered(&GpuId::new("g1"), "a1", 1);
            noted.store(true, Ordering::SeqCst);
        })
    };
    let deadline = Instant::now() + Duration::from_millis(500);
    while !noted.load(Ordering::SeqCst) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let in_time = noted.load(Ordering::SeqCst);
    gate.open();
    noting.join().unwrap();
    let back = taking.join().unwrap();
    assert!(in_time, "noting an answer waited for a vendor call that hung");
    assert_eq!(back.iter().map(|reload| reload.gpu.clone()).collect::<Vec<_>>(), [GpuId::new("g0")]);
    let waiting = adapters.reloads();
    assert_eq!(waiting.iter().map(|reload| reload.gpu.clone()).collect::<Vec<_>>(), [GpuId::new("g1")]);
    assert!(engine.shutdown_within(Duration::from_secs(5)));
}

/// An entry that was answered again (a newer restart of the same GPU) or
/// taken out (the wait ran out) while the list was judged is left as it is
/// now: the newer one waits on, and the one taken out is not given back.
#[test]
fn entries_changed_while_the_list_is_judged_are_left_as_they_are_now() {
    let gate = Gate::new();
    let engine = Arc::new(engine_with_gpus(vec![power_stuck_gpu("g0", &gate), power_stuck_gpu("g2", &gate)]));
    let adapters = adapters();
    adapters.reload_answered(&GpuId::new("g0"), "a0", 1);
    adapters.reload_answered(&GpuId::new("g2"), "a2", 1);
    let taking = {
        let (adapters, engine) = (Arc::clone(&adapters), Arc::clone(&engine));
        std::thread::spawn(move || adapters.engine_taken(&engine))
    };
    wait_for("the vendor call to hang", || gate.reached());
    // g0 is answered again (restart 2), and g2's wait runs out.
    adapters.reload_answered(&GpuId::new("g0"), "a0", 2);
    let due = adapters.reloads_due(Duration::ZERO);
    assert_eq!(due.len(), 2, "both were waiting: {due:?}");
    adapters.reload_answered(&GpuId::new("g0"), "a0", 2);
    gate.open();
    let back = taking.join().unwrap();
    assert!(back.is_empty(), "nothing judged is still the same: {back:?}");
    let waiting = adapters.reloads();
    assert_eq!(waiting.len(), 1);
    assert_eq!((waiting[0].gpu.clone(), waiting[0].attempt), (GpuId::new("g0"), 2));
    assert!(engine.shutdown_within(Duration::from_secs(5)));
}

/// Brief P48-V, finding 1: the lid closes two seconds after Windows answered
/// a restart and opens eight hours later. `std::time::Instant` counts the
/// time the machine was suspended (QueryPerformanceCounter), so the wait as
/// it was counted, `now.duration_since(answered) >= wait` on `Instant`s, was
/// over at the wake, before discovery had run. Counted on the awake clock it
/// has two seconds behind it, and runs out only after thirty seconds of
/// awake time.
#[test]
fn a_sleep_inside_the_wait_after_a_restart_does_not_end_it() {
    let wait = crate::supervisor::RELOAD_WAIT;
    let slept = Duration::from_secs(8 * 3_600);
    let awake = Duration::from_secs(2);
    // The decision as it was made, on the clock that counts the sleep.
    let answered_then = Instant::now();
    let woke_then = answered_then + slept + awake;
    assert!(woke_then.duration_since(answered_then) >= wait, "the old wait was over at the wake");

    let adapters = adapters();
    let gpu = GpuId::new("g0");
    adapters.reload_answered(&gpu, "a0", 1);
    let answered = adapters.reloads()[0].answered;
    // At the wake the awake clock has moved by two seconds.
    let woke = answered.after(awake);
    assert!(!adapters.reloads()[0].is_due(woke, wait));
    assert!(adapters.reloads_due_at(wait, woke).is_empty(), "not due after a sleep");
    assert_eq!(adapters.reloads().len(), 1, "it waits on");
    // A moment before thirty seconds of awake time it still waits; at
    // thirty it is due, and taken out.
    let almost = answered.after(wait - Duration::from_millis(1));
    assert!(adapters.reloads_due_at(wait, almost).is_empty());
    let due = adapters.reloads_due_at(wait, answered.after(wait));
    assert_eq!(due.len(), 1, "{due:?}");
    assert_eq!((due[0].gpu.clone(), due[0].attempt), (gpu, 1));
    assert!(adapters.reloads().is_empty());
}

/// Finding 1: what the watch sees of an adapter whose restart this app
/// asked for is the evidence that it restarted; an event about another
/// adapter, a cancelled stop, and an event before the restart was asked
/// for are not.
#[test]
fn the_watch_sees_the_evidence_of_a_restart_it_was_told_to_look_out_for() {
    let adapters = adapters();
    let slot = EngineSlot::new();
    let gpu = GpuId::new("g0");
    adapters.on_event(&slot, AdapterEvent::Arrived, Some("A0"));
    adapters.arm_restart(&gpu, "a0", 11);
    assert_eq!(adapters.restart_seen(&gpu), None, "an arrival before the request is none");
    adapters.on_event(&slot, AdapterEvent::StopCancelled, Some("a0"));
    adapters.on_event(&slot, AdapterEvent::Stopping, Some("a1"));
    adapters.on_event(&slot, AdapterEvent::Arrived, None);
    assert_eq!(adapters.restart_seen(&gpu), None);
    adapters.on_event(&slot, AdapterEvent::Stopping, Some("A0"));
    let seen = adapters.restart_seen(&gpu).expect("seen");
    assert!(seen.contains("the adapter watch saw the display adapter A0 stop after Windows was asked to restart it"), "{seen}");
    // The first evidence stays.
    adapters.on_event(&slot, AdapterEvent::Arrived, Some("a0"));
    assert_eq!(adapters.restart_seen(&gpu), Some(seen));
    adapters.disarm(&gpu);
    assert_eq!(adapters.restart_seen(&gpu), None);
    // Windows' own answer.
    adapters.arm_restart(&gpu, "a0", 12);
    adapters.restart_made(&gpu);
    let answered = adapters.restart_seen(&gpu).expect("answered");
    assert!(answered.contains("Windows answered that it restarted the display adapter a0"), "{answered}");
}
