//! One connected client: who it is, its requests and its event stream
//! (telemetry, changes of a GPU's tuning state, and changes of the stored
//! profiles).

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, OnceLock, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gt_engine::Engine;
use gt_ipc::{ErrorCode, FrameError, Method, Request, Response, ServerMessage};
use serde_json::Value;

use super::fairness::{Admission, Refusal};
use super::history::message_for;
use super::image::ImageInMaking;
use super::pace::{self, Turn};
use super::pipe::Pipe;
use super::{tuning, Context, POLL_MS};
use crate::access::{self, Caller, Identification};
use crate::exit::ServiceExit;
use crate::log::Throttle;

/// Says who the client of a pipe is, once a request from it has been read.
/// A seam so tests can stand in for clients this machine cannot produce
/// (another user, a failed revert); the service always uses [`live_identify`].
pub type Identify = dyn Fn(&Pipe) -> Identification + Send + Sync;

/// Reads each client's token from the pipe. The account the service itself
/// runs as is read once, here.
pub fn live_identify() -> Arc<Identify> {
    let service_user = access::service_user_sid();
    Arc::new(move |pipe: &Pipe| {
        access::identify_pipe_client(pipe.raw_handle(), service_user.as_deref())
    })
}

/// Who a connected client is, as far as it could be found out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Client {
    /// What the access decision uses; `None` when the token was withheld or
    /// could not be read: read access only.
    pub caller: Option<Caller>,
    /// The string SID of the client's account, for the log; `None` when it
    /// is not known. A token offered below the impersonation level names an
    /// account without proving it, so no account is taken from it.
    pub user_sid: Option<String>,
}

/// Works out who the client is, on the thread that serves this client only.
/// `Err` means the thread is still acting as the client: it must do nothing
/// more for anybody, and the process has to end.
pub fn identify_client(pipe: &Pipe, identify: &Identify) -> Result<Client, String> {
    // A client can connect as often as it likes with a token that cannot be
    // read: that must not fill the log.
    static UNREADABLE: Throttle = Throttle::new();
    match identify(pipe) {
        Identification::Known { caller, user_sid } => {
            Ok(Client { caller: Some(caller), user_sid: Some(user_sid) })
        }
        // The client chose to be served at the lowest level; nothing to log.
        Identification::Withheld => Ok(Client::default()),
        // Fail closed: the client is served, at the lowest level.
        Identification::Unknown(why) => {
            UNREADABLE.line(|| {
                format!("a client's token could not be read ({why}); it gets read access only")
            });
            Ok(Client::default())
        }
        Identification::Unsafe(error) => Err(error.to_string()),
    }
}

/// Sessions turned away for their share of the slots: any client can make
/// that happen as often as it likes, so it is logged sparingly.
static TURNED_AWAY: Throttle = Throttle::new();

/// Fresh reads that were answered late or refused for their account's
/// pace (`pace`): logged as sparingly, for the same reason.
static PACED: Throttle = Throttle::new();

/// How long a session that waits for its turn at a fresh read sleeps
/// between two looks at whether it is still wanted.
const TURN_POLL: Duration = Duration::from_millis(25);

/// Event streams that ended by themselves: logged sparingly, since a client
/// that cannot keep up can make it happen again and again.
static STREAM_ENDED: Throttle = Throttle::new();

/// A running event stream for one client. It ends, and its thread is waited
/// for, when it is dropped, also while a panic unwinds the session's thread
/// (brief P47-P, finding 8).
struct Subscription {
    cancel: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Subscription {
    fn end(self) {
        drop(self);
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The number the next session gets.
static NUMBERS: AtomicU64 = AtomicU64::new(1);

/// One connected client.
pub struct Session {
    pub(super) pipe: Arc<Pipe>,
    pub(super) ctx: Arc<Context>,
    /// Tells this connection from every other of this run.
    pub(super) number: u64,
    /// Who the client is, read from its token and never taken from what a
    /// request says. Nobody until [`Session::identify`] has run, and after
    /// it when the token could not be read: read access only either way.
    client: Client,
    /// Whether [`Session::identify`] has run.
    identified: bool,
    /// This session's place among those of its account and its level
    /// (`fairness`), from the moment its client was identified.
    admission: Option<Admission>,
    subscription: Option<Subscription>,
    /// The firmware image this client is sending with `put_firmware_image`,
    /// if any: at most one, in memory, dropped when the connection ends.
    pub(super) image: Option<ImageInMaking>,
    /// Set when this session was told to leave by the time it looked up the
    /// engine for a request ([`Session::engine`]): the request is not
    /// handled and not answered, and the connection is dropped.
    left: AtomicBool,
    /// The engine this session first found. It answers from that one and
    /// no other for as long as it lives ([`Session::engine`]). Held weakly:
    /// a session must not keep a retired engine alive, and the weak
    /// reference keeps its address from being given to another engine.
    first_engine: OnceLock<Weak<Engine>>,
}

/// A failed request: the error code and a message for the client.
pub type Failure = (ErrorCode, String);

/// Writes one message to the client as one frame.
pub fn send(
    pipe: &Pipe,
    message: &ServerMessage,
    cancel: Option<&AtomicBool>,
) -> Result<(), FrameError> {
    let mut bytes = Vec::new();
    gt_ipc::write_message(&mut bytes, message)?;
    Ok(pipe.write_frame_bytes(&bytes, cancel)?)
}

/// The refusal of a request of `bytes` bytes from a client below `override`.
pub fn long_request(bytes: usize) -> String {
    format!(
        "a request of {bytes} bytes is longer than the {} bytes the service reads from a client \
         that does not hold the `override` level; it was not read",
        super::REQUEST_BYTES_BELOW_OVERRIDE
    )
}

/// The `id` of a request when the frame is JSON that carries a readable
/// one, else 0, so that an error can be answered to the right call.
pub fn request_id(text: &str) -> u64 {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|value| value.get("id").and_then(Value::as_u64))
        .unwrap_or(0)
}

impl Session {
    /// A session for the client connected to `pipe`.
    pub fn new(pipe: Arc<Pipe>, ctx: Arc<Context>) -> Self {
        Self {
            pipe,
            ctx,
            number: NUMBERS.fetch_add(1, Ordering::Relaxed),
            client: Client::default(),
            identified: false,
            admission: None,
            subscription: None,
            image: None,
            left: AtomicBool::new(false),
            first_engine: OnceLock::new(),
        }
    }

    /// The client as the log names it: its account's SID, or that the
    /// account is not known.
    pub(super) fn who(&self) -> &str {
        self.client.user_sid.as_deref().unwrap_or("a client whose account is not known")
    }

    /// The highest access level the client holds, from its token
    /// ([`access::level_of`]): `read` until it has been identified.
    pub(super) fn level(&self) -> gt_ipc::Access {
        access::level_of(self.client.caller)
    }

    /// Reads who the client is, once per connection; `false` means the
    /// connection must be dropped.
    ///
    /// This runs when the first request has been read and before it is
    /// answered, not straight after the client connected: Windows refuses to
    /// impersonate a pipe client until data from it has been read
    /// (`ERROR_CANNOT_IMPERSONATE`). It runs on this thread, which serves
    /// this client only, never on the accept loop.
    ///
    /// If the thread could not stop acting as the client, it answers
    /// nothing, writes no file and no log line (it would do so as the
    /// client), and only tells the service to end its process: the thread
    /// that runs the service logs the reason and ends the process with exit
    /// code 6.
    fn identify(&mut self) -> bool {
        match identify_client(&self.pipe, &*self.ctx.identify) {
            Ok(client) => {
                self.client = client;
                self.identified = true;
                true
            }
            Err(error) => {
                self.ctx.stop.fail_and_abandon(
                    ServiceExit::StillActingAsClient,
                    format!(
                        "a thread that serves a client could not return to the service's own \
                         identity ({error})"
                    ),
                );
                self.pipe.drop_client();
                false
            }
        }
    }

    /// Takes this session's place among those of its account and its level
    /// ([`super::fairness`]).
    fn admit(&self) -> Result<Admission, Refusal> {
        let read_only = self.level() == gt_ipc::Access::Read;
        let account = self.client.user_sid.as_deref();
        self.ctx.sessions.admit(account, read_only, &self.ctx.limits)
    }

    /// Serves requests until the client leaves, is dropped, or the server
    /// stops or tells every session to leave.
    pub fn serve(mut self) {
        loop {
            let text = match gt_ipc::read_frame(&mut &*self.pipe) {
                Ok(text) => text,
                Err(error @ FrameError::Oversize { .. }) => {
                    // The stream cannot be resynchronised after this.
                    self.respond(Response::error(0, ErrorCode::TooLarge, error.to_string()));
                    break;
                }
                Err(FrameError::Closed | FrameError::Io(_)) => break,
                Err(error) => {
                    self.respond(Response::error(0, ErrorCode::InvalidRequest, error.to_string()));
                    break;
                }
            };
            self.pipe.note_request();
            // A session told to leave (the engine is being replaced) handles
            // no further request: the connection is dropped without an
            // answer, and the client connects again and reads the new
            // engine.
            if self.pipe.gone() {
                break;
            }
            if !self.identified && !self.identify() {
                break;
            }
            // Once it is known who the client is: one account, or the
            // clients that only read, may not take more than their share of
            // the slots. A session beyond it answers `busy` and ends, which
            // gives its slot back.
            if self.admission.is_none() {
                match self.admit() {
                    Ok(admission) => self.admission = Some(admission),
                    Err(refusal) => {
                        let message = refusal.message();
                        TURNED_AWAY.line(|| {
                            format!("a connection of {} was answered `busy`: {message}", self.who())
                        });
                        // A long frame is not read as JSON for its id either.
                        let id = if text.len() > super::REQUEST_BYTES_BELOW_OVERRIDE { 0 } else { request_id(&text) };
                        self.respond(Response::error(id, ErrorCode::Busy, message));
                        break;
                    }
                }
            }
            let response = self.answer(&text);
            // It was told to leave before it found the engine: whatever it
            // found is not answered from.
            if self.left.load(Ordering::SeqCst) {
                break;
            }
            if !self.respond(response) {
                break;
            }
            // The idle limit counts from the last complete request, or from
            // its answer when that took long: a client that sends a byte
            // now and then without ever finishing a request keeps no slot.
            self.pipe.note_request();
        }
        // The session is dropped here: see `Drop for Session`.
    }
}

/// The end of [`Session::serve`], on every way out of it, a panic included
/// (brief P47-P, finding 8): the place is given back, the event stream ended
/// and the connection dropped. Before this, a panic outside the
/// `catch_unwind` around `dispatch` left the stream thread sending events
/// to a client whose requests nobody read, on a pipe instance that stayed
/// open after its place was given back.
impl Drop for Session {
    fn drop(&mut self) {
        // After a panic there is no last answer to let the client take.
        if thread::panicking() {
            self.pipe.drop_client();
        }
        // Its place is given back before the connection lingers.
        self.admission = None;
        self.ctx.frames.leave(self.number);
        if let Some(subscription) = self.subscription.take() {
            subscription.end();
        }
        self.pipe.set_subscribed(false);
        self.pipe.disconnect();
    }
}

impl Session {

    /// Sends a response; `false` means the client is gone.
    ///
    /// A response too large for one frame is replaced by a `TooLarge` error
    /// with the same id, and the session carries on: nothing was written, so
    /// the stream is still in step.
    fn respond(&self, response: Response) -> bool {
        let id = response.id;
        match send(&self.pipe, &ServerMessage::Response(response), None) {
            Ok(()) => true,
            Err(error @ FrameError::Oversize { .. }) => {
                let message = format!("the response does not fit one frame: {error}");
                let error = Response::error(id, ErrorCode::TooLarge, message);
                send(&self.pipe, &ServerMessage::Response(error), None).is_ok()
            }
            Err(_) => false,
        }
    }

    /// Turns one frame into exactly one response, whatever the frame holds.
    ///
    /// A frame longer than [`super::REQUEST_BYTES_BELOW_OVERRIDE`] from a
    /// client that does not hold `override` is answered `too_large` without
    /// being read as JSON (so with the id 0), and the session carries on: the
    /// frame was read whole, so the stream is still in step.
    fn answer(&mut self, text: &str) -> Response {
        if text.len() > super::REQUEST_BYTES_BELOW_OVERRIDE && self.level() != gt_ipc::Access::Override {
            return Response::error(0, ErrorCode::TooLarge, long_request(text.len()));
        }
        let value: Value = match serde_json::from_str(text) {
            Ok(value) => value,
            Err(error) => {
                return Response::error(0, ErrorCode::InvalidRequest, format!("not JSON: {error}"))
            }
        };
        // Echo the id when it is readable even if the rest is not.
        let id = value.get("id").and_then(Value::as_u64).unwrap_or(0);
        let request: Request = match serde_json::from_value(value) {
            Ok(request) => request,
            Err(error) => {
                return Response::error(id, ErrorCode::InvalidRequest, error.to_string());
            }
        };
        let Some(method) = Method::from_name(&request.method) else {
            let message = format!("unknown method `{}`", request.method);
            return Response::error(id, ErrorCode::UnknownMethod, message);
        };
        // Decided before the params are even looked at. A refusal is an
        // ordinary response: the connection stays up for what is allowed.
        if let Err(refusal) = access::decide(self.client.caller, method.access()) {
            // An attempt to change hardware or the stored profiles, or to
            // send a firmware image, leaves a trace, also when it is
            // refused. Any client can make one, so the trace is sparing.
            let changes = [
                Method::Apply,
                Method::Revert,
                Method::PutProfile,
                Method::DeleteProfile,
                Method::Keep,
                Method::PutFirmwareImage,
                Method::ReadFirmwareImage,
                Method::ApplyOverride,
                Method::RemoveOverride,
                Method::SetCpuCap,
                Method::ClearCpuCap,
                Method::StartCalibration,
                Method::CancelCalibration,
                Method::SetBudgetEnabled,
                Method::StartTest,
                Method::CancelTest,
                Method::StartSearch,
                Method::CancelSearch,
                Method::DiscardSearch,
            ];
            if changes.contains(&method) {
                tuning::note_refused(self.who(), method, &request.params, &refusal);
            }
            return Response::error(id, ErrorCode::AccessDenied, refusal.to_string());
        }
        // A fresh read of the hardware by a client that holds only `read`
        // waits for its account's turn, before anything is asked.
        if let Err((code, message)) = self.take_turn(method) {
            return Response::error(id, code, message);
        }
        // A panic while answering must cost this request only.
        let outcome = catch_unwind(AssertUnwindSafe(|| self.dispatch(method, request.params)));
        match outcome {
            Ok(Ok(result)) => Response::ok(id, result),
            Ok(Err((code, message))) => Response::error(id, code, message),
            Err(_) => Response::error(id, ErrorCode::Internal, "internal error in the service"),
        }
    }

    /// Keeps the pace of fresh reads (`pace`) for a client that holds only
    /// `read`: returns at once for any other client or method, waits on
    /// this session's own thread when the account's reads came too fast,
    /// and refuses with `busy` when the wait would be too long. The wait
    /// ends early when the connection is told to leave or the service
    /// stops; the request is then handled as any other at that moment.
    fn take_turn(&self, method: Method) -> Result<(), Failure> {
        if !pace::reads_afresh(method) || self.level() != gt_ipc::Access::Read {
            return Ok(());
        }
        let limits = &self.ctx.limits;
        let account = self.client.user_sid.as_deref();
        let said = |turn: Turn| pace::log_line(method, self.who(), turn, limits);
        match self.ctx.sessions.fresh_read(account, Instant::now(), limits) {
            Turn::Now => Ok(()),
            turn @ Turn::After(wait) => {
                PACED.line(|| said(turn));
                let until = Instant::now() + wait;
                while !self.pipe.gone() && !self.ctx.stop.is_set() {
                    let left = until.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        break;
                    }
                    std::thread::sleep(left.min(TURN_POLL));
                }
                Ok(())
            }
            Turn::Refused => {
                PACED.line(|| said(Turn::Refused));
                Err((ErrorCode::Busy, pace::refusal(limits)))
            }
        }
    }

    /// The engine in use, for one request; `None` before the first
    /// discovery, and when this session has been told to leave by the time
    /// the engine is looked up, or finds another engine in the slot than
    /// the one it first answered from. In those two cases the request is
    /// not answered and the connection is dropped ([`Session::serve`]), so
    /// that no client reads a new engine through a connection that has
    /// read an older one: it connects again and reads the system afresh.
    ///
    /// Being told to leave is not enough by itself. The supervisor tells
    /// the sessions to leave and then puts the new engine into the slot; a
    /// client that connects between those two steps was not told, reads
    /// the old engine first and would read the new one next (seen as a
    /// test that failed on a loaded machine, 2026-11-27). So every session
    /// remembers the engine it first found.
    pub(super) fn engine(&self) -> Option<Arc<Engine>> {
        let engine = self.ctx.slot.get()?;
        if self.pipe.gone() || !self.is_its_engine(&engine) {
            self.left.store(true, Ordering::SeqCst);
            return None;
        }
        Some(engine)
    }

    /// Whether `engine` is the one this session first found; the first one
    /// asked about becomes it.
    fn is_its_engine(&self, engine: &Arc<Engine>) -> bool {
        let first = self.first_engine.get_or_init(|| Arc::downgrade(engine));
        std::ptr::eq(first.as_ptr(), Arc::as_ptr(engine))
    }

    /// [`crate::slot::EngineSlot::change_settings`] for this session, with
    /// the same rule as [`Session::engine`].
    pub(super) fn change_settings<R>(&self, change: impl FnOnce(&Engine) -> R) -> Option<R> {
        // This session's engine, found (and remembered) as for any request.
        let mine = self.engine()?;
        self.ctx.slot.change_settings(|engine| {
            // No engine can be replaced while this runs: the one in the
            // slot now is the one the change is made on, and it must be
            // this session's.
            if self.pipe.gone() || !std::ptr::eq(engine, Arc::as_ptr(&mine)) {
                self.left.store(true, Ordering::SeqCst);
                return None;
            }
            Some(change(engine))
        })?
    }

    /// Ends this client's event stream, if it has one. Returns whether it
    /// had one.
    pub(super) fn end_stream(&mut self) -> bool {
        let Some(subscription) = self.subscription.take() else { return false };
        subscription.end();
        self.pipe.set_subscribed(false);
        true
    }

    /// Starts (or replaces) this client's event stream from `engine`: the
    /// samples, every change of a GPU's tuning state as a `tuning` event,
    /// every change of the stored profiles as a `profiles` event, every
    /// change of a GPU's power-ceiling override as an `override` event, and
    /// every change of the cap on the processor's frequency as a `cpu_cap`
    /// event, and every change of the adapter power budget's numbers or of a
    /// calibration as a `budget` event.
    /// `filter` limits the GPU events (samples, tuning changes and override
    /// changes) to the listed GPUs; `None` means all of them. The system event of every
    /// sampling pass, the `profiles` event, the `cpu_cap` event and the
    /// `budget` event are sent
    /// whatever the filter.
    pub(super) fn start_stream(
        &mut self,
        engine: &Engine,
        filter: Option<Vec<gt_core::GpuId>>,
    ) -> Result<(), Failure> {
        self.end_stream();
        let cancel = Arc::new(AtomicBool::new(false));
        let events = engine.subscribe_events();
        let pipe = Arc::clone(&self.pipe);
        let cancelled = Arc::clone(&cancel);
        let poll = Duration::from_millis(u64::from(POLL_MS));
        let who = self.who().to_owned();
        let stream = move || {
            // Why the stream ended without being cancelled, when it did.
            let ended: Option<String> = loop {
                if cancelled.load(Ordering::Relaxed) || pipe.gone() {
                    break None;
                }
                // The engine's queue for this subscriber is bounded: a
                // client that reads too slowly misses events, samples,
                // tuning changes and profile lists alike, and asks for the
                // tuning state and the profiles to catch up.
                let published = match events.recv_timeout(poll) {
                    Ok(published) => published,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => {
                        break Some("the engine that fed it is gone".to_owned());
                    }
                };
                // Per-GPU `telemetry` events, then the pass's
                // `system_telemetry`; a `tuning` or `profiles` event wherever
                // the change happened between them (`profiles` before the
                // `tuning` of one change).
                let Some(event) = message_for(published, filter.as_deref()) else { continue };
                // A write the client does not take within the deadline, or
                // one still pending when the stream is cancelled, drops the
                // client; its session thread notices through `Pipe::gone`.
                match send(&pipe, &ServerMessage::Event(event), Some(&cancelled)) {
                    Ok(()) => {}
                    Err(error @ FrameError::Oversize { .. }) => {
                        break Some(format!("an event did not fit one frame: {error}"));
                    }
                    Err(_) => break None,
                }
            };
            // A stream that ended by itself must not leave the client
            // waiting for events that never come, exempt from the idle
            // limit and holding its place for good: the client is dropped,
            // so that it connects again and subscribes afresh (brief P47-P,
            // finding 9). A stream that was cancelled, or a client already
            // being dropped, needs nothing more.
            if cancelled.load(Ordering::Relaxed) {
                return;
            }
            pipe.set_subscribed(false);
            pipe.drop_client();
            if let Some(why) = ended {
                STREAM_ENDED.line(|| {
                    format!(
                        "the event stream of {who} ended by itself ({why}); the client is dropped \
                         so that it connects again"
                    )
                });
            }
        };
        let thread = thread::Builder::new()
            .name("gt-pipe-stream".into())
            .spawn(stream)
            .map_err(|e| (ErrorCode::Internal, format!("could not start the stream: {e}")))?;
        self.subscription = Some(Subscription { cancel, thread: Some(thread) });
        self.pipe.set_subscribed(true);
        Ok(())
    }
}
