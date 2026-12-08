//! The safeguard's samples: the limiter reasons of every sample the
//! engine's sampler takes, handed to the engine in use for its count of
//! hardware brakes ([`gt_engine::Engine::brake_event`]).

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Weak};

use gt_engine::{Engine, SampleEvent};

use crate::log;
use crate::slot::EngineSlot;

/// Hands the engine in use the limiter reasons of every sample that has
/// arrived on `samples` since the last call, for the safeguard's count of
/// samples that report a hardware power brake or a hardware thermal
/// slowdown ([`Engine::brake_event`]), and logs every line it answers.
/// While a limit above the factory maximum is applied, five such samples in
/// a row set it aside, which **writes to hardware** (it is put back), so
/// each is passed through the gate for changes: once the service is
/// stopping, and in Safe Mode, the samples are let go of unread. With
/// nothing raised applied each costs one look at memory. Returns how many
/// samples were handed on.
///
/// Each sample is also handed to the fan loop ([`Engine::fan_event`]) in
/// the same pass through the gate: while a fan setting of this app's is
/// applied, it **writes the fans** when the speed wanted changes, and lets
/// them go to the driver when it must. Its lines are logged (the guard
/// taking hold and letting go, the loop letting go, a fan setting applied
/// again), and a fan setting found gone is logged as the watch logs a drop;
/// a loop that works says nothing.
///
/// A sample whose handling panics is that sample's loss only; the panic is
/// in the log.
pub fn feed_brakes(engine: &Engine, slot: &EngineSlot, samples: &Receiver<SampleEvent>) -> usize {
    let mut fed = 0;
    for event in samples.try_iter() {
        let counted = || {
            slot.change_hardware(|| {
                let mut lines = engine.brake_event(&event);
                let fans = engine.fan_event(&event);
                lines.extend(fans.lines);
                lines.extend(fans.dropped.iter().map(super::dropped_line));
                lines
            })
            .ok()
        };
        let lines = catch_unwind(AssertUnwindSafe(counted)).ok().flatten();
        if let Some(lines) = lines {
            fed += 1;
            for line in &lines {
                log::line(line);
            }
        }
    }
    fed
}

/// The samples of the engine in use, for [`feed_brakes`]: subscribed to
/// again whenever another engine has taken its place, so that the count
/// always follows the engine that applies. It does not keep an engine
/// alive: it holds a weak reference, only to tell which one the
/// subscription is to.
#[derive(Default)]
pub struct Samples {
    of: Option<(Weak<Engine>, Receiver<SampleEvent>)>,
}

impl Samples {
    /// The samples of `engine` that arrived since the last call; a new
    /// subscription, empty, when `engine` is not the one subscribed to.
    pub fn of(&mut self, engine: &Arc<Engine>) -> &Receiver<SampleEvent> {
        let same = |(of, _): &(Weak<Engine>, Receiver<SampleEvent>)| {
            std::ptr::eq(of.as_ptr(), Arc::as_ptr(engine))
        };
        if !self.of.as_ref().is_some_and(same) {
            self.of = Some((Arc::downgrade(engine), engine.subscribe()));
        }
        &self.of.get_or_insert_with(|| (Arc::downgrade(engine), engine.subscribe())).1
    }
}
