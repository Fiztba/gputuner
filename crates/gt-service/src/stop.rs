//! Why and when the service stops.
//!
//! One flag ends every loop. It is set either because a stop was asked for
//! (the service control manager, Ctrl+C) or because something inside the
//! service failed. A stop that was asked for always ends with exit code 0,
//! whatever else went wrong on the way down, so that Windows does not treat
//! it as a failure and restart the service.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::exit::ServiceExit;

/// Something inside the service that makes it stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// The exit code this failure stands for.
    pub exit: ServiceExit,
    /// What happened, as a plain sentence for the log.
    pub reason: String,
    /// True when a thread is stuck or unsafe to keep, so that the process
    /// has to be ended at once instead of being wound down.
    pub abandon: bool,
}

/// The stop state shared by every thread of the service.
#[derive(Debug, Default)]
pub struct Stop {
    /// Polled by every loop.
    flag: Arc<AtomicBool>,
    /// A stop was asked for from outside.
    requested: AtomicBool,
    /// What failed inside, oldest first.
    failures: Mutex<Vec<Failure>>,
}

impl Stop {
    /// A stop state with nothing set.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Asks the service to stop: a request of the service control manager
    /// or Ctrl+C. Only touches atomics, so a control handler may call it.
    pub fn request(&self) {
        self.requested.store(true, Ordering::SeqCst);
        self.flag.store(true, Ordering::SeqCst);
    }

    fn record(&self, exit: ServiceExit, reason: String, abandon: bool) {
        self.failures
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Failure { exit, reason, abandon });
        self.flag.store(true, Ordering::SeqCst);
    }

    /// Makes the service stop because something failed. It winds down
    /// within its limits and reports `exit`, unless a stop was asked for.
    /// Nothing is logged here: the thread that ends the service logs every
    /// failure, because the caller may be in no state to write a file.
    pub fn fail(&self, exit: ServiceExit, reason: impl Into<String>) {
        self.record(exit, reason.into(), false);
    }

    /// As [`Stop::fail`], for a failure that leaves a thread stuck in a call
    /// that cannot be cancelled, or acting as a client: the process is ended
    /// without waiting for anything.
    pub fn fail_and_abandon(&self, exit: ServiceExit, reason: impl Into<String>) {
        self.record(exit, reason.into(), true);
    }

    /// Whether the service is stopping, for whatever reason.
    pub fn is_set(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    /// The flag itself, for code that polls an `AtomicBool`.
    pub fn flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.flag)
    }

    /// Whether a stop was asked for from outside.
    pub fn was_requested(&self) -> bool {
        self.requested.load(Ordering::SeqCst)
    }

    /// What failed inside the service, oldest first.
    pub fn failures(&self) -> Vec<Failure> {
        self.failures.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// How a run of the service ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    /// A stop was asked for from outside.
    pub requested: bool,
    /// The first thing that failed inside the service, if anything did.
    pub failure: Option<ServiceExit>,
    /// Threads were left behind (stuck, or not gone within their limit): the
    /// caller must report "stopped" and end the process instead of
    /// returning from `main`.
    pub abandon: bool,
}

impl Outcome {
    /// How a run ended in which the thread that runs the service panicked.
    /// Other threads may still be at work, so the process has to be ended.
    /// When a stop had been asked for, the panic is not reported as an
    /// error: Windows would restart a service that was told to stop.
    pub fn after_panic(requested: bool) -> Self {
        Self { requested, failure: Some(ServiceExit::Panic), abandon: true }
    }

    /// The exit to report. A stop that was asked for is never an error.
    pub fn reported(&self) -> Option<ServiceExit> {
        if self.requested {
            None
        } else {
            self.failure
        }
    }

    /// The exit code to report: 0, or the code of what failed.
    pub fn exit_code(&self) -> u32 {
        self.reported().map_or(0, ServiceExit::code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_requested_stop_always_reports_zero() {
        let stop = Stop::new();
        assert!(!stop.is_set() && !stop.was_requested());
        stop.request();
        assert!(stop.is_set() && stop.was_requested());
        assert!(stop.flag().load(Ordering::SeqCst));
        // Something also failed on the way down: still zero.
        stop.fail(ServiceExit::SamplerStalled, "the sampler stalled");
        let failure = stop.failures().first().map(|f| f.exit);
        let outcome = Outcome { requested: stop.was_requested(), failure, abandon: true };
        assert_eq!(outcome.exit_code(), 0);
        assert_eq!(outcome.reported(), None);
    }

    #[test]
    fn the_first_failure_decides_the_exit_code() {
        let stop = Stop::new();
        stop.fail(ServiceExit::PipeInstanceNotCreated, "first");
        stop.fail_and_abandon(ServiceExit::DiscoveryTimedOut, "second");
        assert!(stop.is_set() && !stop.was_requested());
        let failures = stop.failures();
        assert_eq!(failures.len(), 2);
        assert_eq!(
            (failures[0].exit, failures[0].abandon),
            (ServiceExit::PipeInstanceNotCreated, false)
        );
        assert_eq!((failures[1].exit, failures[1].abandon), (ServiceExit::DiscoveryTimedOut, true));
        let outcome = Outcome { requested: false, failure: Some(failures[0].exit), abandon: true };
        assert_eq!(outcome.exit_code(), 7);
        let clean = Outcome { requested: false, failure: None, abandon: false };
        assert_eq!(clean.exit_code(), 0);
    }

    #[test]
    fn a_panic_ends_the_process_and_is_an_error_only_when_no_stop_was_asked_for() {
        let unasked = Outcome::after_panic(false);
        assert_eq!((unasked.exit_code(), unasked.abandon), (3, true));
        let asked = Outcome::after_panic(true);
        assert_eq!((asked.exit_code(), asked.abandon), (0, true));
    }
}
