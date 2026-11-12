//! One connected client: who it is, its requests and its telemetry stream.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use gt_engine::Engine;
use gt_ipc::{ErrorCode, FrameError, Method, Request, Response, ServerMessage};
use serde_json::Value;

use super::history::event_for;
use super::pipe::Pipe;
use super::{Context, POLL_MS};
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

/// Works out who the client is, on the thread that serves this client only.
/// `Err` means the thread is still acting as the client: it must do nothing
/// more for anybody, and the process has to end.
pub fn identify_client(pipe: &Pipe, identify: &Identify) -> Result<Option<Caller>, String> {
    // A client can connect as often as it likes with a token that cannot be
    // read: that must not fill the log.
    static UNREADABLE: Throttle = Throttle::new();
    match identify(pipe) {
        Identification::Known(caller) => Ok(Some(caller)),
        // The client chose to be served at the lowest level; nothing to log.
        Identification::Withheld => Ok(None),
        // Fail closed: the client is served, at the lowest level.
        Identification::Unknown(why) => {
            UNREADABLE.line(|| {
                format!("a client's token could not be read ({why}); it gets read access only")
            });
            Ok(None)
        }
        Identification::Unsafe(error) => Err(error.to_string()),
    }
}

/// A running telemetry stream for one client.
struct Subscription {
    cancel: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Subscription {
    fn end(self) {
        self.cancel.store(true, Ordering::Relaxed);
        let _ = self.thread.join();
    }
}

/// One connected client.
pub struct Session {
    pub(super) pipe: Arc<Pipe>,
    pub(super) ctx: Arc<Context>,
    /// Who the client is, read from its token and never taken from what a
    /// request says. `None` until [`Session::identify`] has run, and after
    /// it when the token could not be read: read access only either way.
    caller: Option<Caller>,
    /// Whether [`Session::identify`] has run.
    identified: bool,
    subscription: Option<Subscription>,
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
        Self { pipe, ctx, caller: None, identified: false, subscription: None }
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
            Ok(caller) => {
                self.caller = caller;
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
            if !self.identified && !self.identify() {
                break;
            }
            let response = self.answer(&text);
            if !self.respond(response) {
                break;
            }
        }
        if let Some(subscription) = self.subscription.take() {
            subscription.end();
        }
        self.pipe.disconnect();
    }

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
    fn answer(&mut self, text: &str) -> Response {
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
        if let Err(refusal) = access::decide(self.caller, method.access()) {
            return Response::error(id, ErrorCode::AccessDenied, refusal.to_string());
        }
        // A panic while answering must cost this request only.
        let outcome = catch_unwind(AssertUnwindSafe(|| self.dispatch(method, request.params)));
        match outcome {
            Ok(Ok(result)) => Response::ok(id, result),
            Ok(Err((code, message))) => Response::error(id, code, message),
            Err(_) => Response::error(id, ErrorCode::Internal, "internal error in the service"),
        }
    }

    /// Ends this client's telemetry stream, if it has one. Returns whether
    /// it had one.
    pub(super) fn end_stream(&mut self) -> bool {
        let Some(subscription) = self.subscription.take() else { return false };
        subscription.end();
        self.pipe.set_subscribed(false);
        true
    }

    /// Starts (or replaces) this client's telemetry stream from `engine`.
    /// `filter` limits the GPU events to the listed GPUs; `None` means all
    /// of them. The system event of every sampling pass is sent whatever
    /// the filter.
    pub(super) fn start_stream(
        &mut self,
        engine: &Engine,
        filter: Option<Vec<gt_core::GpuId>>,
    ) -> Result<(), Failure> {
        self.end_stream();
        let cancel = Arc::new(AtomicBool::new(false));
        let samples = engine.subscribe();
        let pipe = Arc::clone(&self.pipe);
        let cancelled = Arc::clone(&cancel);
        let poll = Duration::from_millis(u64::from(POLL_MS));
        let stream = move || loop {
            if cancelled.load(Ordering::Relaxed) || pipe.gone() {
                break;
            }
            // The engine's queue for this subscriber is bounded: a client
            // that reads too slowly misses samples, GPU and system alike.
            let sample = match samples.recv_timeout(poll) {
                Ok(sample) => sample,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            // Per-GPU `telemetry` events, then the pass's `system_telemetry`.
            let Some(event) = event_for(sample, filter.as_deref()) else { continue };
            // A write the client does not take within the deadline, or one
            // still pending when the stream is cancelled, drops the client;
            // its session thread notices through `Pipe::gone`.
            if send(&pipe, &ServerMessage::Event(event), Some(&cancelled)).is_err() {
                break;
            }
        };
        let thread = thread::Builder::new()
            .name("gt-pipe-stream".into())
            .spawn(stream)
            .map_err(|e| (ErrorCode::Internal, format!("could not start the stream: {e}")))?;
        self.subscription = Some(Subscription { cancel, thread });
        self.pipe.set_subscribed(true);
        Ok(())
    }
}
