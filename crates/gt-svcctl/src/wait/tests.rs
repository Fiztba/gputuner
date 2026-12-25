//! Tests of the waiting helper against a fake service control and a fake
//! clock. Nothing here touches Windows or really waits.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::time::Duration;

use super::{wait_for_state_with, Clock};
use crate::control::ServiceControl;
use crate::error::SvcError;
use crate::model::{Desired, FailureActions, Registration, StartType, State, Status};

/// A clock that only moves when it is told to sleep.
struct FakeClock {
    now: Cell<Duration>,
    sleeps: RefCell<Vec<Duration>>,
}

impl FakeClock {
    fn new() -> Self {
        // Not zero, so that a helper measuring from zero would be caught.
        Self { now: Cell::new(Duration::from_secs(1000)), sleeps: RefCell::new(Vec::new()) }
    }

    fn slept(&self) -> Duration {
        self.sleeps.borrow().iter().sum()
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Duration {
        self.now.get()
    }

    fn sleep(&self, duration: Duration) {
        self.sleeps.borrow_mut().push(duration);
        self.now.set(self.now.get() + duration);
    }
}

/// A service control whose status follows a script: each query takes the
/// next answer, and the last one repeats. Everything but `status` is a
/// test failure, because waiting must only ever read.
struct FakeControl {
    script: RefCell<VecDeque<Result<Option<Status>, SvcError>>>,
    queries: Cell<u32>,
}

impl FakeControl {
    fn new(script: Vec<Result<Option<Status>, SvcError>>) -> Self {
        Self { script: RefCell::new(script.into()), queries: Cell::new(0) }
    }

    fn states(states: &[State]) -> Self {
        Self::new(states.iter().map(|state| Ok(Some(status(*state)))).collect())
    }
}

impl ServiceControl for FakeControl {
    fn query(&self) -> Result<Option<(Registration, Status)>, SvcError> {
        panic!("waiting must not read the registration");
    }

    fn status(&self) -> Result<Option<Status>, SvcError> {
        self.queries.set(self.queries.get() + 1);
        let mut script = self.script.borrow_mut();
        if script.len() > 1 {
            script.pop_front().expect("the script is not empty")
        } else {
            script.front().expect("the script is not empty").clone()
        }
    }

    fn probe_changeable(&self) -> Result<(), SvcError> {
        panic!("waiting must not change anything");
    }

    fn create_or_rewrite(&self, _desired: &Desired) -> Result<bool, SvcError> {
        panic!("waiting must not change anything");
    }

    fn set_start_type(&self, _start_type: StartType) -> Result<(), SvcError> {
        panic!("waiting must not change anything");
    }

    fn set_failure_actions(&self, _actions: Option<&FailureActions>) -> Result<(), SvcError> {
        panic!("waiting must not change anything");
    }

    fn start(&self, _arguments: &[String]) -> Result<(), SvcError> {
        panic!("waiting must not change anything");
    }

    fn request_stop(&self) -> Result<(), SvcError> {
        panic!("waiting must not change anything");
    }

    fn delete(&self) -> Result<(), SvcError> {
        panic!("waiting must not change anything");
    }
}

fn status(state: State) -> Status {
    Status {
        state,
        process_id: state.process_id_is_valid().then_some(4321),
        pending_process_id: matches!(state, State::StartPending | State::StopPending)
            .then_some(4321),
        win32_exit_code: 0,
        service_exit_code: 0,
        checkpoint: 0,
        wait_hint_ms: 30_000,
    }
}

const SECOND: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(250);

#[test]
fn a_state_already_reached_returns_without_waiting() {
    let ctl = FakeControl::states(&[State::Running]);
    let clock = FakeClock::new();
    let result = wait_for_state_with(&ctl, &clock, State::Running, 60 * SECOND, POLL);
    assert_eq!(result, Ok(status(State::Running)));
    assert_eq!(ctl.queries.get(), 1);
    assert!(clock.sleeps.borrow().is_empty());
}

#[test]
fn running_is_reached_after_a_pending_start() {
    let ctl = FakeControl::states(&[State::StartPending, State::StartPending, State::Running]);
    let clock = FakeClock::new();
    let result = wait_for_state_with(&ctl, &clock, State::Running, 60 * SECOND, POLL);
    assert_eq!(result.map(|s| s.state), Ok(State::Running));
    assert_eq!(ctl.queries.get(), 3);
    assert_eq!(*clock.sleeps.borrow(), vec![POLL, POLL]);
}

#[test]
fn stopped_is_reached_after_a_pending_stop() {
    let ctl = FakeControl::states(&[State::Running, State::StopPending, State::Stopped]);
    let clock = FakeClock::new();
    let result = wait_for_state_with(&ctl, &clock, State::Stopped, 30 * SECOND, POLL);
    assert_eq!(result, Ok(status(State::Stopped)));
    assert_eq!(clock.slept(), 2 * POLL);
}

#[test]
fn a_service_that_stops_while_running_is_wanted_ends_the_wait_early() {
    let mut failed = status(State::Stopped);
    failed.win32_exit_code = 1066;
    failed.service_exit_code = 2;
    let ctl = FakeControl::new(vec![
        Ok(Some(status(State::StartPending))),
        Ok(Some(failed)),
        Ok(Some(status(State::Running))),
    ]);
    let clock = FakeClock::new();
    let result = wait_for_state_with(&ctl, &clock, State::Running, 60 * SECOND, POLL);
    // Not an error and not a timeout: the last status, with the exit codes.
    assert_eq!(result, Ok(failed));
    assert_eq!(ctl.queries.get(), 2);
    assert_eq!(clock.slept(), POLL);
}

#[test]
fn stopped_does_not_end_a_wait_for_another_state() {
    // Only "running was wanted" has the early return.
    let ctl = FakeControl::states(&[State::Stopped, State::Stopped, State::Paused]);
    let clock = FakeClock::new();
    let result = wait_for_state_with(&ctl, &clock, State::Paused, 60 * SECOND, POLL);
    assert_eq!(result.map(|s| s.state), Ok(State::Paused));
    assert_eq!(ctl.queries.get(), 3);
}

#[test]
fn the_deadline_is_absolute_and_carries_the_last_status() {
    let mut last = status(State::StartPending);
    last.checkpoint = 99;
    let ctl = FakeControl::new(vec![Ok(Some(status(State::StartPending))), Ok(Some(last))]);
    let clock = FakeClock::new();
    let result = wait_for_state_with(&ctl, &clock, State::Running, 60 * SECOND, POLL);
    assert_eq!(result, Err(SvcError::Timeout { last }));
    // Exactly the deadline was waited, not a poll more.
    assert_eq!(clock.slept(), 60 * SECOND);
    // One query per poll plus the one at the deadline.
    assert_eq!(ctl.queries.get(), 241);
}

#[test]
fn a_rising_checkpoint_does_not_extend_the_deadline() {
    // A start that hangs while something keeps reporting progress.
    let script = (1..=1000u32)
        .map(|checkpoint| {
            let mut pending = status(State::StartPending);
            pending.checkpoint = checkpoint;
            Ok(Some(pending))
        })
        .collect();
    let ctl = FakeControl::new(script);
    let clock = FakeClock::new();
    let result = wait_for_state_with(&ctl, &clock, State::Running, 10 * SECOND, SECOND);
    match result {
        Err(SvcError::Timeout { last }) => {
            assert_eq!(last.state, State::StartPending);
            assert_eq!(last.checkpoint, 11);
            assert_eq!(last.pending_process_id, Some(4321));
        }
        other => panic!("expected a timeout, got {other:?}"),
    }
    assert_eq!(clock.slept(), 10 * SECOND);
}

#[test]
fn the_last_sleep_is_cut_to_the_deadline() {
    let ctl = FakeControl::states(&[State::StopPending]);
    let clock = FakeClock::new();
    let deadline = Duration::from_millis(2500);
    let result = wait_for_state_with(&ctl, &clock, State::Stopped, deadline, SECOND);
    assert!(matches!(result, Err(SvcError::Timeout { .. })));
    assert_eq!(*clock.sleeps.borrow(), vec![SECOND, SECOND, Duration::from_millis(500)]);
}

#[test]
fn a_deadline_of_zero_still_queries_once() {
    let ctl = FakeControl::states(&[State::StopPending]);
    let clock = FakeClock::new();
    let result = wait_for_state_with(&ctl, &clock, State::Stopped, Duration::ZERO, POLL);
    assert_eq!(result, Err(SvcError::Timeout { last: status(State::StopPending) }));
    assert_eq!(ctl.queries.get(), 1);
    assert!(clock.sleeps.borrow().is_empty());

    let reached = FakeControl::states(&[State::Stopped]);
    let result = wait_for_state_with(&reached, &clock, State::Stopped, Duration::ZERO, POLL);
    assert_eq!(result.map(|s| s.state), Ok(State::Stopped));
}

#[test]
fn a_poll_of_zero_cannot_spin_for_ever() {
    let ctl = FakeControl::states(&[State::StartPending]);
    let clock = FakeClock::new();
    let deadline = Duration::from_millis(20);
    let result = wait_for_state_with(&ctl, &clock, State::Running, deadline, Duration::ZERO);
    assert!(matches!(result, Err(SvcError::Timeout { .. })));
    assert_eq!(clock.slept(), deadline);
    assert_eq!(ctl.queries.get(), 21);
}

#[test]
fn a_service_that_disappears_is_not_installed() {
    let ctl = FakeControl::new(vec![Ok(Some(status(State::StopPending))), Ok(None)]);
    let clock = FakeClock::new();
    let result = wait_for_state_with(&ctl, &clock, State::Stopped, 30 * SECOND, POLL);
    assert_eq!(result, Err(SvcError::NotInstalled));
}

#[test]
fn an_error_of_the_query_is_passed_on() {
    let ctl =
        FakeControl::new(vec![Ok(Some(status(State::StartPending))), Err(SvcError::AccessDenied)]);
    let clock = FakeClock::new();
    let result = wait_for_state_with(&ctl, &clock, State::Running, 30 * SECOND, POLL);
    assert_eq!(result, Err(SvcError::AccessDenied));
    assert_eq!(ctl.queries.get(), 2);
}
