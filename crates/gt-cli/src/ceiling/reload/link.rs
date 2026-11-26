//! The connection the steps of a command that reloads go through.
//!
//! When the adapter is back, the service takes the new engine into use and
//! only then tells every connected client's session to leave. So a read
//! that sees the reload ended can still come through a connection from
//! before, a moment before the service drops it, and even a connection made
//! a moment after the wait ended can be dropped by the same disconnect.
//! Two rules follow:
//!
//! - Once a wait has ended, no step uses a connection from before: the next
//!   request goes through a new one ([`Link::stale`]).
//! - A step whose connection is lost before any answer came is tried again
//!   on a new connection, one try a second for up to [`RETRY_LIMIT`] on the
//!   world's clock ([`Link::deliver`]). A removal is simply sent again: one
//!   that already happened answers with the state it left. A reload is not
//!   sent blindly a second time: the state is read first, and a reload under
//!   way says that the first request arrived. So does a status that has
//!   moved on from the one the reload was asked in, after a request that was
//!   written and lost: the reload has ended already, and asking again would
//!   only be refused.

use std::time::Duration;

use gt_core::{OverrideState, OverrideStatus};
use gt_ipc::Method;
use serde_json::{json, Value};

use super::wait::World;
use crate::ceiling::apply::explain_change;
use crate::ceiling::{explain_read, state_of};
use crate::source::{CliError, Source};
use crate::tune::Gpu;

/// How long a step is tried again after its connection was lost before an
/// answer came.
pub const RETRY_LIMIT: Duration = Duration::from_secs(10);

/// The pause between two tries of a step.
pub const RETRY_PAUSE: Duration = Duration::from_secs(1);

/// The connection a command's steps go through: the command's own at
/// first, then connections the world makes.
pub(crate) struct Link<'s> {
    /// The command's own connection, while it may still be used.
    first: Option<&'s mut dyn Source>,
    /// A connection made since.
    fresh: Option<Box<dyn Source>>,
}

/// One request a step sends.
pub(crate) struct Request<'r> {
    /// The method.
    pub method: Method,
    /// Its parameters.
    pub params: Value,
    /// The command as the user types it, for the messages.
    pub command: &'static str,
    /// The GPU, for the read before a reload is sent again.
    pub gpu: &'r Gpu,
}

/// What came of delivering a request.
pub(crate) enum Delivered {
    /// The service's answer.
    Answer(Value),
    /// A `reload_driver` whose answer was lost: the state read afterwards
    /// says that a reload is under way, so the first request arrived.
    UnderWay(OverrideState),
    /// A `reload_driver` that was written and whose answer was lost: the
    /// state read afterwards shows no reload under way and a status other
    /// than the one it was asked in, so the reload arrived and has ended.
    Ended(OverrideState),
}

/// What a failure of a step's request means.
enum Failed {
    /// The connection was lost before the request was written: it did not
    /// reach the service.
    Unsent(String),
    /// The request was written and the connection was lost before its
    /// answer: whether the service carried it out is not known.
    SentAndLost(String),
    /// The service is not there yet, or not ready.
    NotYet(String),
    /// Anything else, as the user is told it.
    Stop(CliError),
}

impl<'s> Link<'s> {
    /// The command's own connection.
    pub(crate) fn new(first: &'s mut dyn Source) -> Self {
        Self { first: Some(first), fresh: None }
    }

    /// The connection in use, if there is one.
    pub(crate) fn current(&mut self) -> Option<&mut dyn Source> {
        if let Some(fresh) = self.fresh.as_mut() {
            return Some(fresh.as_mut());
        }
        match self.first.as_mut() {
            Some(first) => Some(&mut **first),
            None => None,
        }
    }

    /// The connection in use is lost, or may be dropped at any moment: the
    /// next request goes through a new one.
    pub(crate) fn stale(&mut self) {
        self.first = None;
        self.fresh = None;
    }

    /// Takes `source`, a new connection, into use.
    pub(crate) fn take(&mut self, source: Box<dyn Source>) {
        self.fresh = Some(source);
    }

    /// The connection in use, or a new one from `world`. `Err` with what
    /// a failed connection means.
    fn connection(&mut self, world: &mut dyn World) -> Result<&mut dyn Source, Failed> {
        if self.current().is_none() {
            match world.connect() {
                Ok(source) => self.take(source),
                Err(error) => return Err(after_connect(error)),
            }
        }
        self.current().ok_or_else(|| Failed::NotYet("no connection was made".to_owned()))
    }

    /// Sends `request` and returns the service's answer. A connection lost
    /// before an answer came, or one that cannot be made, is tried again on
    /// a new connection every [`RETRY_PAUSE`] for up to [`RETRY_LIMIT`].
    /// For `reload_driver`, every try after a lost one first reads the
    /// state; a reload under way means the first request arrived, and it is
    /// not sent again; nor is it when an earlier try was written and lost
    /// and the status has since moved on from `last`'s `written` or
    /// `removal_pending` ([`Delivered::Ended`]). `last` is the state at the
    /// last read, for that and for the message when the request never got
    /// through. Every refusal is as the user is told it ([`explain_change`]).
    pub(crate) fn deliver(
        &mut self,
        world: &mut dyn World,
        request: &Request<'_>,
        last: Option<&OverrideState>,
    ) -> Result<Delivered, CliError> {
        let start = world.now();
        let before = last.map(|state| state.status);
        let mut last = last.cloned();
        let mut sent_and_lost: Option<String> = None;
        let mut reason = String::new();
        let mut tried = false;
        loop {
            let lost_from = before.filter(|_| sent_and_lost.is_some());
            match self.attempt(world, request, tried, lost_from, &mut last) {
                Ok(delivered) => return Ok(delivered),
                Err(Failed::Stop(error)) => return Err(error),
                Err(Failed::SentAndLost(why)) => {
                    reason.clone_from(&why);
                    sent_and_lost = Some(why);
                }
                Err(Failed::Unsent(why) | Failed::NotYet(why)) => reason = why,
            }
            tried = true;
            if world.now().saturating_sub(start) >= RETRY_LIMIT {
                return Err(match sent_and_lost {
                    Some(why) => explain_change(request.command, CliError::Pipe(why)),
                    None => CliError::Undelivered {
                        command: request.command,
                        method: request.method.name().to_owned(),
                        reason,
                        last: last_words(last.as_ref()),
                    },
                });
            }
            world.sleep(RETRY_PAUSE);
        }
    }

    /// One try of `request`; `again` says that an earlier one was lost, and
    /// `lost_from` is the status the request was first sent in when an
    /// earlier try was written and its answer lost.
    fn attempt(
        &mut self,
        world: &mut dyn World,
        request: &Request<'_>,
        again: bool,
        lost_from: Option<OverrideStatus>,
        last: &mut Option<OverrideState>,
    ) -> Result<Delivered, Failed> {
        let source = self.connection(world)?;
        if again && request.method == Method::ReloadDriver {
            let read = source.call_once(Method::GetOverride, json!({ "gpu": request.gpu.id }));
            match read {
                Ok(reply) => {
                    let state = state_of(&reply, &request.gpu.id).map_err(Failed::Stop)?;
                    if state.reload_begun_at_unix_s.is_some() {
                        return Ok(Delivered::UnderWay(state));
                    }
                    if lost_from.is_some_and(|from| reload_ended(from, state.status)) {
                        return Ok(Delivered::Ended(state));
                    }
                    *last = Some(state);
                }
                Err(error) => {
                    let failed = after_read(error);
                    if matches!(failed, Failed::Unsent(_) | Failed::SentAndLost(_)) {
                        self.stale();
                    }
                    return Err(failed);
                }
            }
        }
        let Some(source) = self.current() else {
            return Err(Failed::NotYet("no connection was made".to_owned()));
        };
        match source.call(request.method, request.params.clone()) {
            Ok(answer) => Ok(Delivered::Answer(answer)),
            Err(CliError::Unsent(why)) => {
                self.stale();
                Err(Failed::Unsent(why))
            }
            Err(CliError::Pipe(why)) => {
                self.stale();
                Err(Failed::SentAndLost(why))
            }
            Err(CliError::ServiceNotRunning) => {
                self.stale();
                Err(Failed::Unsent("the service's pipe is not there".to_owned()))
            }
            Err(error) => Err(Failed::Stop(explain_change(request.command, error))),
        }
    }
}

/// Whether a reload asked for in the status `from` has ended, going by the
/// status read afterwards with no reload under way: a reload is asked for
/// in `written` or `removal_pending` only, and every end of one leaves
/// that status. Pure.
pub(crate) fn reload_ended(from: OverrideStatus, now: OverrideStatus) -> bool {
    matches!(from, OverrideStatus::Written | OverrideStatus::RemovalPending) && now != from
}

/// What a failed connection means: not there yet, unreachable, busy or
/// starting are tried again; anything else (a pipe served by somebody
/// else) stops.
fn after_connect(error: CliError) -> Failed {
    match error {
        CliError::ServiceNotRunning => Failed::NotYet("the service's pipe is not there".to_owned()),
        CliError::Pipe(why) | CliError::Unsent(why) => Failed::NotYet(why),
        CliError::ServiceBusy => Failed::NotYet("every client slot of the service is taken".into()),
        CliError::ServiceStarting => Failed::NotYet("the service is still finding the hardware".into()),
        other => Failed::Stop(other),
    }
}

/// What a failed read of the state before a reload is sent again means.
/// A read changes nothing, so a lost one is only tried again.
fn after_read(error: CliError) -> Failed {
    match error {
        CliError::Pipe(why) | CliError::Unsent(why) => Failed::Unsent(why),
        CliError::ServiceNotRunning => Failed::Unsent("the service's pipe is not there".to_owned()),
        CliError::ServiceBusy => Failed::NotYet("every client slot of the service is taken".into()),
        CliError::Service { code, message, .. } if matches!(code.as_str(), "starting" | "unavailable") => {
            Failed::NotYet(format!("the service answered '{code}': {message}"))
        }
        other => Failed::Stop(explain_read(other)),
    }
}

/// The state at the last read, in a sentence, for the message of a request
/// that never got through.
fn last_words(last: Option<&OverrideState>) -> String {
    match last {
        Some(state) => format!(
            "At the last read the override was {}.",
            super::text::status_name(state.status)
        ),
        None => "No state was read before it.".to_owned(),
    }
}
