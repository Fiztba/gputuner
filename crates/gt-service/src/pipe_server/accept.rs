//! Claiming the pipe name and accepting clients.
//!
//! The name is claimed with the first instance, created with
//! `FILE_FLAG_FIRST_PIPE_INSTANCE` so that it fails when another process
//! already serves that name. From then on the server holds at least one
//! instance for as long as it runs: the accept loop never closes the
//! listening instance before another one exists, so the flag is needed for
//! the first instance only. There is one instance per client plus the one
//! that listens (`nMaxInstances`).

use std::fs::OpenOptions;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsHandle;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use gt_ipc::{ErrorCode, Response, ServerMessage};
use gt_platform::pipe_peer::pipe_peer;
use gt_platform::process::ProcessWatch;
use windows::Win32::Foundation::ERROR_NO_DATA;
use windows::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;

use super::pipe::Pipe;
use super::security::Descriptor;
use super::session::{request_id, send, Session};
use super::{Context, LiveSlot, ServerError, BUSY_MESSAGE, POLL_MS};
use crate::log::{self, Throttle};

/// How long to wait between two attempts to claim a name that is held.
const CLAIM_RETRY: Duration = Duration::from_millis(250);
/// How many failed waits for a client in a row end the server, and how many
/// failed creations of the next instance in a row.
pub(super) const ACCEPT_FAILURE_LIMIT: u32 = 25;

/// Why the pipe name could not be claimed.
#[derive(Debug, thiserror::Error)]
pub enum ClaimError {
    /// Another process holds the name and kept it for the whole wait.
    #[error(
        "the pipe name {name} is still held by another process after {} s: {holder}",
        .waited.as_secs()
    )]
    Held {
        /// The pipe name.
        name: String,
        /// Who holds it, as far as it could be found out.
        holder: String,
        /// How long the name was tried for.
        waited: Duration,
    },
    /// The first instance could not be created for another reason.
    #[error(transparent)]
    Failed(#[from] ServerError),
    /// The service was told to stop while it waited for the name.
    #[error("the service was told to stop before it owned the pipe name")]
    Stopped,
}

/// Says who serves the pipe `name`, for the log: the server's process id
/// and program, and the pipe's owner. Connects as a client at the
/// identification level, so the other process learns who asks but cannot
/// act as this service, and writes nothing to the pipe.
pub fn describe_holder(name: &str) -> String {
    let opened = OpenOptions::new()
        .read(true)
        .security_qos_flags(SECURITY_IDENTIFICATION.0)
        .open(name);
    let client = match opened {
        Ok(client) => client,
        Err(error) => return format!("it could not be asked who it is ({error})"),
    };
    match pipe_peer(client.as_handle()) {
        Ok(peer) => {
            let server = match peer.server_pid {
                Some(pid) => {
                    let image = ProcessWatch::open(pid).ok().and_then(|p| p.image_path());
                    match image {
                        Some(path) => format!("process {pid} ({})", path.display()),
                        None => format!("process {pid}"),
                    }
                }
                None => "a process Windows does not name".to_string(),
            };
            format!("served by {server}, pipe owner {}", peer.owner_sid)
        }
        Err(error) => format!("its owner could not be read ({error})"),
    }
}

/// The server once it owns the pipe name: the listening instance and what
/// is needed to create the next one.
pub struct Listener {
    name: String,
    descriptor: Descriptor,
    listening: Pipe,
}

/// Claims the pipe `name` by creating its first instance. A name that
/// another process holds is tried again for the claim limit; who holds it
/// is looked up and logged once. Returns as soon as the service is told to
/// stop.
pub fn claim(name: &str, ctx: &Context) -> Result<Listener, ClaimError> {
    claim_with(name, ctx, Descriptor::for_pipe()?)
}

/// As [`claim`], with the pipe's security descriptor given by the caller.
/// The service always uses the descriptor of [`Descriptor::for_pipe`].
pub fn claim_with(
    name: &str,
    ctx: &Context,
    descriptor: Descriptor,
) -> Result<Listener, ClaimError> {
    // Counted in waits, not read from a clock, so that time the machine
    // spent asleep is not taken for time the name was held.
    let mut waited = Duration::ZERO;
    let mut holder: Option<String> = None;
    loop {
        let stop = ctx.stop.flag();
        let created =
            Pipe::create(name, true, &descriptor, stop, Arc::clone(&ctx.sessions), ctx.limits);
        let error = match created {
            Ok(listening) => {
                return Ok(Listener { name: name.to_owned(), descriptor, listening });
            }
            Err(error) => error,
        };
        if !error.is_name_held() {
            return Err(error.into());
        }
        if holder.is_none() {
            let who = describe_holder(name);
            log::line(&format!(
                "the pipe name {name} is held by another process: {who}; trying again for {} s",
                ctx.limits.claim_wait.as_secs()
            ));
            holder = Some(who);
        }
        if ctx.stop.is_set() {
            return Err(ClaimError::Stopped);
        }
        if waited >= ctx.limits.claim_wait {
            return Err(ClaimError::Held {
                name: name.to_owned(),
                holder: holder.unwrap_or_default(),
                waited: ctx.limits.claim_wait,
            });
        }
        thread::sleep(CLAIM_RETRY);
        waited = waited.saturating_add(CLAIM_RETRY);
    }
}

/// One attempt to claim the pipe `name`, with no wait and nothing logged:
/// for a service that runs without its pipe and tries again at a pace of
/// its own. [`ServerError::is_name_held`] tells a name another process
/// holds from another failure.
pub fn claim_once(name: &str, ctx: &Context) -> Result<Listener, ServerError> {
    let descriptor = Descriptor::for_pipe()?;
    let stop = ctx.stop.flag();
    let listening =
        Pipe::create(name, true, &descriptor, stop, Arc::clone(&ctx.sessions), ctx.limits)?;
    Ok(Listener { name: name.to_owned(), descriptor, listening })
}

/// Answers the one request of a client that connected while every client
/// place was taken with `busy`, on the listening instance itself, and makes
/// that instance listen again. No further instance is created for such a
/// client, and the instance is never closed.
///
/// This runs on the accept loop, so every wait in it has the turn-away
/// limit ([`super::Limits::turn_away`], half a second each) instead of a
/// session's: a client that sends nothing costs the loop that limit once,
/// one that sends its request and never hangs up costs it twice, and a
/// client that behaves, which sends its request at once and reads the
/// answer, is not held up by it.
fn turn_away(pipe: &Pipe) {
    pipe.begin_turn_away();
    if let Ok(text) = gt_ipc::read_frame(&mut &*pipe) {
        pipe.note_request();
        let busy = Response::error(request_id(&text), ErrorCode::Busy, BUSY_MESSAGE);
        let _ = send(pipe, &ServerMessage::Response(busy), None);
    }
    pipe.recycle();
}

impl Listener {
    /// Creates the next listening instance, for the client now connected
    /// to the listening one. A passing failure (a quota, the instance count
    /// at its maximum for a moment) must not end the service (brief P47-P,
    /// finding 5): the failure is logged (sparingly), the client waits on
    /// the listening instance, the sessions already running go on, `tick`
    /// keeps running, and the creation is tried again after
    /// [`super::Limits::instance_retry`]. Only [`ACCEPT_FAILURE_LIMIT`]
    /// failures in a row end the loop, with [`ServerError::NextInstance`].
    /// `Ok(None)` when the service is told to stop meanwhile.
    fn create_next(
        &self,
        ctx: &Arc<Context>,
        tick: &mut dyn FnMut(),
        no_instance: &Throttle,
    ) -> Result<Option<Pipe>, ServerError> {
        let mut failures = 0u32;
        loop {
            let created = Pipe::create(
                &self.name,
                false,
                &self.descriptor,
                ctx.stop.flag(),
                Arc::clone(&ctx.sessions),
                ctx.limits,
            );
            let source = match created {
                Ok(next) => return Ok(Some(next)),
                Err(ServerError::CreatePipe { source, .. }) => source,
                Err(other) => return Err(other),
            };
            failures += 1;
            if failures >= ACCEPT_FAILURE_LIMIT {
                return Err(ServerError::NextInstance { name: self.name.clone(), failures, source });
            }
            no_instance.line(|| {
                format!(
                    "could not create the next instance of pipe {}: {source}; the client that \
                     connected waits, the clients already connected are served on, and the \
                     creation is tried again every {} ms, up to {ACCEPT_FAILURE_LIMIT} times",
                    self.name,
                    ctx.limits.instance_retry.as_millis()
                )
            });
            thread::sleep(ctx.limits.instance_retry);
            tick();
            if ctx.stop.is_set() {
                return Ok(None);
            }
        }
    }

    /// Accepts clients until the service is told to stop. `tick` runs about
    /// every [`POLL_MS`] milliseconds while the loop waits for a client, and
    /// once for every client, so that clients that keep the loop busy cannot
    /// keep it from running. Each client gets its own thread; a failing
    /// client never affects the others or the loop.
    ///
    /// An error means the server can no longer be sure of holding a usable
    /// instance of its pipe, or could not create the next instance
    /// [`ACCEPT_FAILURE_LIMIT`] times in a row ([`Listener::create_next`]);
    /// the service then stops (exit code 7).
    pub fn run(mut self, ctx: &Arc<Context>, tick: &mut dyn FnMut()) -> Result<(), ServerError> {
        let poll = Duration::from_millis(u64::from(POLL_MS));
        let mut accept_failures = 0u32;
        // What clients can make happen as often as they like is logged
        // sparingly.
        let (busy, failing, no_thread) = (Throttle::new(), Throttle::new(), Throttle::new());
        let no_instance = Throttle::new();
        while !ctx.stop.is_set() {
            tick();
            match self.listening.connect(tick) {
                Ok(true) => accept_failures = 0,
                Ok(false) => break,
                // A client connected and hung up again before the server
                // looked. Nothing failed and nobody is there to be served:
                // the same instance listens again.
                Err(gone) if gone.code() == ERROR_NO_DATA.to_hresult() => {
                    self.listening.recycle();
                    continue;
                }
                Err(source) => {
                    accept_failures += 1;
                    failing.line(|| {
                        format!(
                            "waiting for a client on {} failed: {source}; trying again",
                            self.name
                        )
                    });
                    if accept_failures >= ACCEPT_FAILURE_LIMIT {
                        return Err(ServerError::Accept { name: self.name.clone(), source });
                    }
                    // The same instance listens again; it is never closed
                    // while it is the only one.
                    self.listening.recycle();
                    thread::sleep(poll);
                    continue;
                }
            }
            if ctx.sessions.live() >= ctx.limits.max_clients {
                busy.line(|| {
                    format!(
                        "all {} client places are taken; a connection on {} was answered `busy`",
                        ctx.limits.max_clients, self.name
                    )
                });
                turn_away(&self.listening);
                continue;
            }
            // The next listening instance exists before the connected one is
            // handed over, so the server is never without an instance and
            // this one does not need the first-instance flag.
            let Some(next) = self.create_next(ctx, tick, &no_instance)? else { break };
            let connected = std::mem::replace(&mut self.listening, next);
            // Counted from here until the session and its pipe handle are
            // gone, also when the thread cannot be started or panics.
            let place = LiveSlot::take(&ctx.sessions);
            let session_ctx = Arc::clone(ctx);
            let spawned = thread::Builder::new().name("gt-pipe-client".into()).spawn(move || {
                let _place = place;
                Session::new(Arc::new(connected), session_ctx).serve();
            });
            if let Err(error) = spawned {
                // The pipe was moved into the closure and is closed with it.
                no_thread.line(|| format!("could not start a thread for a client: {error}"));
            }
        }
        Ok(())
    }
}
