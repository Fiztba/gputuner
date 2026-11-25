//! The wait for what came of a reload of the graphics driver.
//!
//! The service answers `reload_driver` as soon as Windows has answered the
//! restart of the display adapter. When the adapter is back, a new engine
//! replaces the closed one and every client is disconnected. So the command
//! reads `get_override` about once a second, on the connection it has while
//! that lasts and on a new one after, until the state no longer carries
//! `reload_begun_at_unix_s`, for at most [`WAIT_LIMIT`]. A pipe that is not
//! there yet, a connection that is lost, `starting`, `unavailable` and
//! `busy` all mean "not yet". Only reads: nothing here asks the service to
//! change anything.

use std::time::{Duration, Instant};

use gt_core::OverrideState;
use gt_ipc::Method;
use serde_json::json;

use crate::ceiling::{explain_read, state_of};

use super::link::Link;
use crate::source::{CliError, Source};
use crate::tune::{when, Gpu};

/// How long the wait lasts at most, from the service's answer.
pub const WAIT_LIMIT: Duration = Duration::from_secs(90);

/// How often the state is read while the reload is under way.
pub const POLL: Duration = Duration::from_secs(1);

/// What the wait needs from the world: a new connection to the service, a
/// clock and a pause, and a place to say that it is waiting. Tests give
/// their own, with a clock they control.
pub(crate) trait World {
    /// Connects to the service again, as the command did at first.
    fn connect(&mut self) -> Result<Box<dyn Source>, CliError>;
    /// The time on the world's clock.
    fn now(&self) -> Duration;
    /// Pauses for `pause`.
    fn sleep(&mut self, pause: Duration);
    /// Says `line` at once, on standard error, while the command waits.
    fn note(&mut self, line: &str);
}

/// The real world: the service's pipe at the impersonation level (every
/// command that reloads needs the `override` level), the system's clock and
/// standard error.
pub(crate) struct Service {
    /// When this world was made; its clock counts from here.
    start: Instant,
}

impl Service {
    /// A world whose clock starts now.
    pub(crate) fn new() -> Self {
        Self { start: Instant::now() }
    }
}

impl World for Service {
    fn connect(&mut self) -> Result<Box<dyn Source>, CliError> {
        // No test may reach the real service: the installed service owns
        // the pipe name on a development machine.
        #[cfg(test)]
        panic!("a test reached the real service's pipe");
        #[cfg(not(test))]
        Ok(Box::new(crate::pipe::Service::connect(crate::pipe::Level::Impersonation)?))
    }

    fn now(&self) -> Duration {
        self.start.elapsed()
    }

    fn sleep(&mut self, pause: Duration) {
        #[cfg(test)]
        panic!("a test waited on the real clock ({pause:?})");
        #[cfg(not(test))]
        std::thread::sleep(pause);
    }

    fn note(&mut self, line: &str) {
        eprintln!("gputuner: {line}");
    }
}

/// How the wait ended.
#[derive(Debug)]
pub(crate) enum Waited {
    /// The state no longer carries `reload_begun_at_unix_s`: this is what
    /// came of the reload.
    Ended(OverrideState),
    /// [`WAIT_LIMIT`] passed without an end. `last` is the last state that
    /// was read, if any was, and `why` says what was seen last.
    TimedOut {
        /// The last state read.
        last: Option<OverrideState>,
        /// What was seen last, in a sentence's words.
        why: String,
    },
}

/// What a failure seen while waiting means.
enum Seen {
    /// The service is not back yet; the connection holds.
    NotYet(String),
    /// The connection is gone; a new one is made at the next look.
    Lost(String),
    /// Something the wait does not get past.
    Stop(CliError),
}

/// What a failed connection means while waiting: a pipe that is not there
/// yet, cannot be opened or is busy, and a service that is still starting,
/// are "not yet". A pipe served by somebody else, and any other refusal,
/// stop the wait.
fn after_connect(error: CliError) -> Seen {
    match error {
        CliError::ServiceNotRunning => {
            Seen::NotYet("the service's pipe is not there yet".to_owned())
        }
        CliError::Pipe(reason) | CliError::Unsent(reason) => {
            Seen::NotYet(format!("the service could not be reached ({reason})"))
        }
        CliError::ServiceBusy => Seen::NotYet("every client slot of the service is taken".to_owned()),
        CliError::ServiceStarting => Seen::NotYet("the service is still finding the hardware".to_owned()),
        CliError::Service { code, message, .. } if not_yet(&code) => {
            Seen::NotYet(format!("the service answered '{code}': {message}"))
        }
        other => Seen::Stop(other),
    }
}

/// Whether the service's refusal `code` means "not yet": it is still
/// finding the hardware, or the adapter is restarting.
fn not_yet(code: &str) -> bool {
    matches!(code, "starting" | "unavailable")
}

/// What a failed `get_override` means while waiting.
fn after_call(error: CliError) -> Seen {
    match error {
        CliError::Pipe(reason) | CliError::Unsent(reason) => Seen::Lost(format!(
            "the service closed the connection ({reason}), as it does once the adapter is back"
        )),
        CliError::ServiceNotRunning => {
            Seen::Lost("the service's pipe is not there yet".to_owned())
        }
        CliError::ServiceBusy => Seen::NotYet("every client slot of the service is taken".to_owned()),
        CliError::ServiceStarting => Seen::NotYet("the service is still finding the hardware".to_owned()),
        CliError::Service { code, message, .. } if not_yet(&code) => {
            Seen::NotYet(format!("the service answered '{code}': {message}"))
        }
        other => Seen::Stop(explain_read(other)),
    }
}

/// Waits for what came of the reload on `gpu`: reads `get_override` every
/// [`POLL`] through `link` (the command's connection while it holds, then
/// connections `world` makes), until the state no longer carries
/// `reload_begun_at_unix_s` or [`WAIT_LIMIT`] has passed on `world`'s clock.
/// When it has ended, `link` is made stale: the service drops every
/// connection from before the new engine, so no later step may use one.
/// Only reads.
pub(crate) fn wait(link: &mut Link<'_>, gpu: &Gpu, world: &mut dyn World) -> Result<Waited, CliError> {
    let start = world.now();
    let mut last: Option<OverrideState> = None;
    let mut why = "the service has not answered since the reload began".to_owned();
    world.note(&format!(
        "waiting for the graphics driver to load again on {}, for at most {} s...",
        gpu.id,
        WAIT_LIMIT.as_secs()
    ));
    loop {
        if world.now().saturating_sub(start) >= WAIT_LIMIT {
            return Ok(Waited::TimedOut { last, why });
        }
        world.sleep(POLL);
        if link.current().is_none() {
            match world.connect() {
                Ok(source) => link.take(source),
                Err(error) => match after_connect(error) {
                    Seen::NotYet(seen) | Seen::Lost(seen) => {
                        why = seen;
                        continue;
                    }
                    Seen::Stop(error) => return Err(error),
                },
            }
        }
        let Some(source) = link.current() else { continue };
        match source.call_once(Method::GetOverride, json!({ "gpu": gpu.id })) {
            Ok(reply) => {
                let state = state_of(&reply, &gpu.id)?;
                let Some(begun) = state.reload_begun_at_unix_s else {
                    link.stale();
                    return Ok(Waited::Ended(state));
                };
                why = format!(
                    "the state still says that the reload begun at {} is under way",
                    when::utc(begun)
                );
                last = Some(state);
            }
            Err(error) => match after_call(error) {
                Seen::NotYet(seen) => why = seen,
                Seen::Lost(seen) => {
                    why = seen;
                    link.stale();
                }
                Seen::Stop(error) => return Err(error),
            },
        }
    }
}
