//! The profiles follow what feeds the machine ("Milestone 4: a profile for
//! each power source" in `docs/ARCHITECTURE.md`).
//!
//! The watch hands the engine in use every sample its sampler takes; the
//! engine tells from the machine's whether the supply has changed for good.
//! Then the profiles follow it, which **writes to hardware** and so passes
//! through the gate for changes.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::Receiver;

use gt_engine::{Engine, SampleEvent};

use crate::log;
use crate::slot::EngineSlot;

/// Hands the engine in use every sample that has arrived on `samples` since
/// the last call and has the profiles follow the supply when it has changed
/// ([`Engine::follow_supply`]), and logs every line it answers. While it has
/// not, this costs a few looks at memory and one question to Windows
/// ([`Engine::look_at_supply`]). A panic in it is this call's loss only; it
/// is in the log.
pub fn feed_supply(engine: &Engine, slot: &EngineSlot, samples: &Receiver<SampleEvent>) {
    let feed = || {
        engine.look_at_supply();
        for event in samples.try_iter() {
            engine.supply_sample(&event);
        }
        if !engine.supply_changed() {
            return Vec::new();
        }
        slot.change_hardware(|| engine.follow_supply()).unwrap_or_default()
    };
    for line in catch_unwind(AssertUnwindSafe(feed)).unwrap_or_default() {
        log::line(&line);
    }
}
