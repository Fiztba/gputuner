//! Waiting for a service to reach a state, with an absolute deadline.
//!
//! Microsoft's documented loop restarts its timer whenever the service's
//! checkpoint has risen. A service whose start hangs while something keeps
//! raising the checkpoint would then be waited on for ever, so the wait here
//! ends at a fixed deadline whatever the checkpoint does. Nothing is ever
//! ended by this code: when the deadline passes, the caller gets the last
//! status to report.
//!
//! Reference (Microsoft Learn): "Starting a service" and "Stopping a
//! service", the polling loops on `dwCheckPoint` and `dwWaitHint`.
//! <https://learn.microsoft.com/en-us/windows/win32/services/starting-a-service>

use std::time::{Duration, Instant};

use crate::control::ServiceControl;
use crate::error::SvcError;
use crate::model::{State, Status};

/// The shortest pause between two status queries, so that a poll interval
/// of zero cannot turn the wait into a busy loop.
const MIN_POLL: Duration = Duration::from_millis(1);

/// Time as the waiting helpers see it, so that tests can run them without
/// real waiting.
pub trait Clock {
    /// Time elapsed since a fixed point of this clock's choosing. Never
    /// goes backwards.
    fn now(&self) -> Duration;
    /// Pauses for `duration`.
    fn sleep(&self, duration: Duration);
}

/// The real clock: monotonic time and a real pause.
#[derive(Debug, Clone, Copy)]
pub struct SystemClock {
    origin: Instant,
}

impl SystemClock {
    /// A clock that counts from now.
    pub fn new() -> Self {
        Self { origin: Instant::now() }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.origin.elapsed()
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// Waits on the real clock until the service is in the state `wanted`. See
/// [`wait_for_state_with`] for the rules.
pub fn wait_for_state(
    ctl: &dyn ServiceControl,
    wanted: State,
    deadline: Duration,
    poll: Duration,
) -> Result<Status, SvcError> {
    wait_for_state_with(ctl, &SystemClock::new(), wanted, deadline, poll)
}

/// Queries the service every `poll` until it is in the state `wanted` or
/// `deadline` has passed since the call.
///
/// - `Ok(status)` with `status.state == wanted`: reached.
/// - `Ok(status)` with `status.state == State::Stopped` while
///   [`State::Running`] was wanted: the service started and stopped again,
///   so waiting longer is pointless. The status holds the exit codes to
///   report. **Callers that wait for "running" must check the state.**
/// - `Err(SvcError::Timeout { last })`: the deadline passed; `last` is the
///   status read last. The deadline is absolute: a rising checkpoint does
///   not extend it.
/// - `Err(SvcError::NotInstalled)`: the service is gone.
/// - Any error of the status query is returned as it is.
///
/// The service is queried at least once, also with a deadline of zero.
pub fn wait_for_state_with(
    ctl: &dyn ServiceControl,
    clock: &dyn Clock,
    wanted: State,
    deadline: Duration,
    poll: Duration,
) -> Result<Status, SvcError> {
    let poll = poll.max(MIN_POLL);
    let started = clock.now();
    loop {
        let status = ctl.status()?.ok_or(SvcError::NotInstalled)?;
        if status.state == wanted {
            return Ok(status);
        }
        if wanted == State::Running && status.state == State::Stopped {
            return Ok(status);
        }
        let elapsed = clock.now().saturating_sub(started);
        if elapsed >= deadline {
            return Err(SvcError::Timeout { last: status });
        }
        // Never sleep past the deadline: the last query happens at it.
        clock.sleep(poll.min(deadline - elapsed));
    }
}

#[cfg(test)]
mod tests;
