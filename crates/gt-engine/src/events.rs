//! Who is listening to an engine, and what they are sent.
//!
//! Two kinds of subscription share one list of listeners:
//!
//! - [`SampleEvent`]s only ([`crate::Engine::subscribe`]): every sample the
//!   sampler takes. What a monitor wants.
//! - [`EngineEvent`]s ([`crate::Engine::subscribe_events`]): the same
//!   samples, every change of a GPU's tuning state, every change of the
//!   stored profiles, every change of a GPU's power-ceiling override and
//!   every change of the cap on the processor's frequency and every change
//!   of the adapter power budget's numbers or of a calibration, in the order
//!   they happen. What the service forwards to its clients.
//!
//! A listener that went away is dropped from the list. One whose queue is
//! full misses the event: a stalled reader costs a bounded amount of memory
//! and never blocks the sampler or an apply. A missed tuning event is made
//! good by asking for the tuning state, a missed profiles event by asking
//! for the list, a missed override event by asking for the override's state,
//! a missed cap event by asking for the cap's state, a missed budget event
//! by asking for the budget.

use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Mutex, MutexGuard, PoisonError};

use gt_core::budget::BudgetState;
use gt_core::cpu_cap::CpuCapState;
use gt_core::search::SearchState;
use gt_core::validation::TestState;
use gt_core::{OverrideState, Profile, TuningState};

use crate::sampler::{SampleEvent, SUBSCRIBER_QUEUE};

/// Something an engine tells its listeners.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineEvent {
    /// A new sample of a GPU or of the machine.
    Sample(SampleEvent),
    /// The tuning state of a GPU changed: values were applied, put back,
    /// found gone, or an incident was recorded.
    Tuning {
        /// The state after the change.
        state: TuningState,
    },
    /// The stored profiles changed: one was added, changed or removed, or
    /// the state of one moved. It is not an event of one GPU: every
    /// listener is told, whatever GPUs it follows.
    Profiles {
        /// The whole list after the change, oldest first.
        profiles: Vec<Profile>,
    },
    /// The power-ceiling override's state on a GPU changed: values were
    /// written, deleted or kept, a firmware image was taken, or the service
    /// decided something by itself (at start, the check after the driver
    /// loaded, a removal by the hold).
    Override {
        /// The state after the change, as `get_override` gives it.
        state: OverrideState,
    },
    /// The cap on the processor's frequency changed: it was set, put back,
    /// dropped, moved to another power plan, or an incident was recorded.
    /// It is not an event of one GPU: every listener is told.
    CpuCap {
        /// The state after the change, as `get_cpu_cap` gives it.
        state: CpuCapState,
    },
    /// The adapter power budget's numbers changed, or a calibration began,
    /// changed its phase or ended. It is not an event of one GPU: every
    /// listener is told.
    Budget {
        /// The state after the change, as `get_budget` gives it.
        state: BudgetState,
    },
    /// A test of a tune began, went on or ended. It is not an event of one
    /// GPU: every listener is told.
    Test {
        /// The state after the change, as `get_test` gives it.
        state: TestState,
    },
    /// The auto-tuner's search began, went on or ended. It is not an event
    /// of one GPU: every listener is told.
    Search {
        /// The state after the change, as `get_search` gives it.
        state: SearchState,
    },
}

/// The listeners of one engine.
#[derive(Default)]
pub(crate) struct Subscribers {
    samples: Mutex<Vec<SyncSender<SampleEvent>>>,
    events: Mutex<Vec<SyncSender<EngineEvent>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sends `event` to every listener in `list` and forgets the ones that went
/// away. A listener whose queue is full misses this event.
fn send_to_all<T: Clone>(list: &Mutex<Vec<SyncSender<T>>>, event: &T) {
    let gone = |tx: &SyncSender<T>| {
        matches!(tx.try_send(event.clone()), Err(TrySendError::Disconnected(_)))
    };
    lock(list).retain(|tx| !gone(tx));
}

impl Subscribers {
    /// Registers a listener for samples only.
    pub(crate) fn subscribe_samples(&self) -> Receiver<SampleEvent> {
        let (tx, rx) = mpsc::sync_channel(SUBSCRIBER_QUEUE);
        lock(&self.samples).push(tx);
        rx
    }

    /// Registers a listener for samples and tuning changes.
    pub(crate) fn subscribe_events(&self) -> Receiver<EngineEvent> {
        let (tx, rx) = mpsc::sync_channel(SUBSCRIBER_QUEUE);
        lock(&self.events).push(tx);
        rx
    }

    /// Tells every listener about a new sample.
    pub(crate) fn publish_sample(&self, event: &SampleEvent) {
        send_to_all(&self.samples, event);
        // Not built at all when nobody listens for the wider kind.
        if !lock(&self.events).is_empty() {
            send_to_all(&self.events, &EngineEvent::Sample(event.clone()));
        }
    }

    /// Tells the listeners about a test of a tune.
    pub(crate) fn publish_test(&self, state: &TestState) {
        send_to_all(&self.events, &EngineEvent::Test { state: state.clone() });
    }

    /// Tells the listeners about the auto-tuner's search.
    pub(crate) fn publish_search(&self, state: &SearchState) {
        send_to_all(&self.events, &EngineEvent::Search { state: state.clone() });
    }

    /// Tells the listeners for tuning changes about a GPU's new state.
    pub(crate) fn publish_tuning(&self, state: &TuningState) {
        send_to_all(&self.events, &EngineEvent::Tuning { state: state.clone() });
    }

    /// Tells the same listeners that the stored profiles changed, with the
    /// whole list as it is now.
    pub(crate) fn publish_profiles(&self, profiles: &[Profile]) {
        send_to_all(&self.events, &EngineEvent::Profiles { profiles: profiles.to_vec() });
    }

    /// Tells the same listeners about the new state of a GPU's power-ceiling
    /// override.
    pub(crate) fn publish_override(&self, state: &OverrideState) {
        send_to_all(&self.events, &EngineEvent::Override { state: state.clone() });
    }

    /// Tells the same listeners about the new state of the cap on the
    /// processor's frequency.
    pub(crate) fn publish_cpu_cap(&self, state: &CpuCapState) {
        send_to_all(&self.events, &EngineEvent::CpuCap { state: state.clone() });
    }

    /// Tells the same listeners about the new state of the adapter power
    /// budget's numbers and calibration.
    pub(crate) fn publish_budget(&self, state: &BudgetState) {
        send_to_all(&self.events, &EngineEvent::Budget { state: state.clone() });
    }

    /// How many listeners for samples only are still sent to.
    #[cfg(test)]
    pub(crate) fn sample_listeners(&self) -> usize {
        lock(&self.samples).len()
    }

    /// Closes every subscription: each listener sees its channel end.
    pub(crate) fn clear(&self) {
        lock(&self.samples).clear();
        lock(&self.events).clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gt_core::{GpuId, SystemSample};

    fn sample(at: u64) -> SampleEvent {
        SampleEvent::System { sample: SystemSample::empty(at) }
    }

    #[test]
    fn samples_reach_both_kinds_and_tuning_and_profiles_only_the_wider_one() {
        let hub = Subscribers::default();
        let samples = hub.subscribe_samples();
        let events = hub.subscribe_events();
        let state = TuningState::none(GpuId::new("g0"));
        hub.publish_sample(&sample(1));
        hub.publish_tuning(&state);
        // The whole list, and an empty list is a list too: the last profile
        // was deleted.
        hub.publish_profiles(&[]);
        hub.publish_sample(&sample(2));
        assert_eq!(samples.try_iter().collect::<Vec<_>>(), [sample(1), sample(2)]);
        // In the order they happened.
        let expected = [
            EngineEvent::Sample(sample(1)),
            EngineEvent::Tuning { state },
            EngineEvent::Profiles { profiles: Vec::new() },
            EngineEvent::Sample(sample(2)),
        ];
        assert_eq!(events.try_iter().collect::<Vec<_>>(), expected);
    }

    #[test]
    fn a_listener_that_left_is_forgotten_and_a_full_queue_only_misses_events() {
        let hub = Subscribers::default();
        let gone = hub.subscribe_events();
        let slow = hub.subscribe_events();
        drop(gone);
        for at in 0..(SUBSCRIBER_QUEUE as u64 + 10) {
            hub.publish_sample(&sample(at));
        }
        assert_eq!(lock(&hub.events).len(), 1, "the one that left is no longer sent to");
        assert_eq!(slow.try_iter().count(), SUBSCRIBER_QUEUE);
        // It listens again once it has caught up.
        hub.publish_tuning(&TuningState::none(GpuId::new("g0")));
        assert!(matches!(slow.try_recv(), Ok(EngineEvent::Tuning { .. })));
        hub.clear();
        assert!(matches!(slow.try_recv(), Err(mpsc::TryRecvError::Disconnected)));
        assert!(matches!(hub.subscribe_samples().try_recv(), Err(mpsc::TryRecvError::Empty)));
    }
}
