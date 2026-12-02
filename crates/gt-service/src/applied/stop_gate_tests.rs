//! The stop and the gate for changes to hardware (brief P46-F, finding 2):
//! a change that holds the gate and does not end (a reload whose restart
//! takes long, a vendor call that hangs) must not keep the cap on the
//! processor's frequency in the power plan. The power plan is the engine
//! crate's fake, in memory: no real power plan is read or written, and no
//! hardware is touched.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use super::{settle_at_stop, Stopping};
use crate::slot::{EngineSlot, Refused};
use crate::testing::{cap_engine, cap_plan, temp_dir, unique_plan, wait_for, Gate};

const WHO: &str = r"MACHINE\owner";

/// Waits at most `limit` for `done`; whether it came.
fn within(limit: Duration, done: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    while !done() {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
    true
}

#[test]
fn a_stop_puts_the_cap_back_while_a_change_still_holds_the_gate() {
    let (active, other) = (unique_plan(), unique_plan());
    let plan = cap_plan(&active, &other);
    let dir = temp_dir("stop-gate-cap");
    let slot = Arc::new(EngineSlot::new());
    let (engine, _) = slot.install(cap_engine(&dir, &plan));
    engine.set_cpu_cap(3_000, WHO).unwrap();
    assert_eq!(plan.caps(&active), Some([3_000; 3]));
    // A change holds the gate and does not end until the test says so.
    let gate = Gate::new();
    let holder = {
        let (slot, gate) = (Arc::clone(&slot), gate.clone());
        thread::spawn(move || slot.change_hardware(|| gate.wait()))
    };
    wait_for("the change to hold the gate", || gate.reached());
    let stopping = {
        let slot = Arc::clone(&slot);
        thread::spawn(move || settle_at_stop(&slot, Stopping::Requested))
    };
    let back = within(Duration::from_secs(2), || plan.caps(&active) == Some([0; 3]));
    // Nothing new starts once the stop has begun, and it is refused at once,
    // not after the change in flight.
    let asking = {
        let slot = Arc::clone(&slot);
        thread::spawn(move || slot.change_hardware(|| ()))
    };
    let at_once = within(Duration::from_millis(500), || asking.is_finished());
    let still_waits = !stopping.is_finished();
    gate.open();
    assert_eq!(holder.join().unwrap(), Ok(()), "the change in flight ends as it would");
    stopping.join().unwrap();
    assert!(back, "the cap stayed in the power plan while a change held the gate");
    assert_eq!(asking.join().unwrap(), Err(Refused::Stopping));
    assert!(at_once, "a change asked for during the stop waited for the gate");
    assert!(still_waits, "what needs the hardware waits for the gate");
    assert_eq!(plan.caps(&active), Some([0; 3]));
    assert!(engine.shutdown_within(Duration::from_secs(5)));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A change already inside the gate when the stop began sets a cap after
/// the stop put it back: the stop puts it back again once it has the gate.
#[test]
fn a_cap_set_by_a_change_in_flight_is_put_back_once_the_gate_is_had() {
    let (active, other) = (unique_plan(), unique_plan());
    let plan = cap_plan(&active, &other);
    let dir = temp_dir("stop-gate-late-cap");
    let slot = Arc::new(EngineSlot::new());
    let (engine, _) = slot.install(cap_engine(&dir, &plan));
    let gate = Gate::new();
    let holder = {
        let (slot, gate, engine) = (Arc::clone(&slot), gate.clone(), Arc::clone(&engine));
        thread::spawn(move || {
            slot.change_hardware(|| {
                gate.wait();
                engine.set_cpu_cap(2_000, WHO).map(|_| ())
            })
        })
    };
    wait_for("the change to hold the gate", || gate.reached());
    let stopping = {
        let slot = Arc::clone(&slot);
        thread::spawn(move || settle_at_stop(&slot, Stopping::Requested))
    };
    thread::sleep(Duration::from_millis(200));
    gate.open();
    assert!(holder.join().unwrap().unwrap().is_ok(), "the change in flight was made");
    stopping.join().unwrap();
    assert_eq!(plan.caps(&active), Some([0; 3]), "put back after the change in flight");
    assert!(engine.shutdown_within(Duration::from_secs(5)));
    let _ = std::fs::remove_dir_all(&dir);
}
