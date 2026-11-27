//! A run that could not claim its pipe name at start. Owning the name is
//! needed to serve clients and for nothing else: the hardware is found, what
//! is applied is watched (the hold of a raised ceiling, the safeguard, the
//! settling of a start-up apply), and the watchdog ticks, all as with the
//! name. Meanwhile the name is tried again at a pace of its own
//! ([`Timing::pipe_claim_every`]) until the service has it or stops.
//!
//! Otherwise any local user who creates the name while the service is down
//! would keep all of that off for as long as their process lives.

use std::thread;
use std::time::{Duration, Instant};

use crate::log;
use crate::pipe_server::{self, ClaimError, Context, Listener, POLL_MS};
use crate::supervisor::Timing;

/// What a run does when the pipe name cannot be claimed at start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WithoutPipe {
    /// It runs on without serving clients, and keeps trying to claim the
    /// name: the installed service.
    CarryOn,
    /// It stops with exit code 2 before it reports itself ready and before
    /// anything else starts: a console run, for development, which must not
    /// run beside the installed service that most likely holds the name.
    Stop,
}

/// The line logged once when the service runs on without its pipe. Pure.
pub fn carry_on_line(error: &ClaimError, every: Duration) -> String {
    format!(
        "{error}; the service runs on without it: clients are not served until it owns the \
         name, and everything else it does goes on as usual; it tries to claim the name again \
         every {} s",
        every.as_secs_f64()
    )
}

/// The line logged, at most once in [`Timing::pipe_held_note_every`], while
/// the name is still not the service's own. `failure` is `None` when another
/// process holds it, else what went wrong. Pure.
pub fn still_line(name: &str, failure: Option<&str>, every: Duration) -> String {
    let what = match failure {
        None => format!("the pipe name {name} is still held by another process"),
        Some(error) => format!("the pipe name {name} still cannot be claimed ({error})"),
    };
    format!(
        "{what}; clients are not served until the service owns it; trying again every {} s",
        every.as_secs_f64()
    )
}

/// The line logged when the service gets the name after all. Pure.
pub fn owned_line(name: &str) -> String {
    format!("owns the pipe {name} after all; clients are accepted from now on")
}

/// Tries to claim the pipe `name` every [`Timing::pipe_claim_every`] until
/// it is claimed (`Some`) or the service is told to stop (`None`). `tick`
/// runs about every [`POLL_MS`] milliseconds meanwhile, as it does on the
/// accept loop.
pub fn wait_for_name(
    name: &str,
    ctx: &Context,
    timing: Timing,
    tick: &mut dyn FnMut(),
) -> Option<Listener> {
    let slice = Duration::from_millis(u64::from(POLL_MS));
    // The line logged at the start counts as the first.
    let mut noted = Instant::now();
    loop {
        let next = Instant::now() + timing.pipe_claim_every;
        loop {
            if ctx.stop.is_set() {
                return None;
            }
            tick();
            let left = next.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            thread::sleep(left.min(slice));
        }
        if ctx.stop.is_set() {
            return None;
        }
        match pipe_server::claim_once(name, ctx) {
            Ok(listener) => {
                log::line(&owned_line(name));
                return Some(listener);
            }
            Err(error) => {
                if noted.elapsed() >= timing.pipe_held_note_every {
                    let failure = (!error.is_name_held()).then(|| error.to_string());
                    log::line(&still_line(name, failure.as_deref(), timing.pipe_claim_every));
                    noted = Instant::now();
                }
            }
        }
    }
}
