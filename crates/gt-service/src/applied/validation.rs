//! A test of a tune while the service runs, and when it stops
//! ("Milestone 3: validation" in `docs/ARCHITECTURE.md`).
//!
//! The watch hands the engine in use every sample its sampler takes, which a
//! test under way gathers, and gives it one look on every wait: that look
//! ends a test whose reports stopped, whose machine slept or was unplugged,
//! or whose tune is no longer applied. **A test that failed puts back what
//! is applied**, so both pass through the gate for changes to hardware. A
//! stop and a shutdown end a test before what it tests is put back.
//!
//! The auto-tuner's search ("Milestone 6: the auto-tuner") is looked at in
//! the same way, between its tests too: whatever ends it, what was applied
//! before is applied again.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::Receiver;

use gt_engine::{Engine, SampleEvent};

use super::cpu_cap::stop_words;
use super::Stopping;
use crate::log;
use crate::slot::EngineSlot;

/// Hands the engine in use every sample that has arrived on `samples` since
/// the last call, then has it look at a test or a search under way
/// ([`Engine::test_tick`]), and logs every line it answers. With none under
/// way this costs a few looks at memory. A panic in it is this call's
/// loss only; it is in the log.
pub fn feed_test(engine: &Engine, slot: &EngineSlot, samples: &Receiver<SampleEvent>) {
    let feed = || {
        for event in samples.try_iter() {
            engine.test_sample(&event);
        }
        if !engine.wants_test_tick() {
            return Vec::new();
        }
        slot.change_hardware(|| engine.test_tick()).unwrap_or_default()
    };
    for line in catch_unwind(AssertUnwindSafe(feed)).unwrap_or_default() {
        log::line(&line);
    }
}

/// Ends a test or a search under way for a stop of the service or a shutdown of Windows:
/// it is not finished. Files only. Logs what came of it.
pub(super) fn test_at_stop(engine: &Engine, stopping: Stopping) {
    let end = || engine.end_test_for_stop(stop_words(stopping));
    for line in catch_unwind(AssertUnwindSafe(end)).unwrap_or_default() {
        log::line(&format!("stopping: {line}"));
    }
}
