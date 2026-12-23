//! Tests that talk to the server over a real pipe from this process, so the
//! client is the same user as the server, plus the pure helpers they rely on.
//! Nothing here touches hardware; settings go to a temporary directory.

use std::fs::File;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gt_core::{GpuId, MachineSettings, SystemSample, TelemetrySample};
use gt_engine::{settings_store, Engine, SampleEvent};
use gt_ipc::methods as m;
use gt_ipc::{
    Access, ErrorBody, ErrorCode, Event, MethodSpec, Request, Response, ServerMessage,
};
use serde_json::{json, Value};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_NO_TOKEN, HANDLE};
use windows::Win32::Security::TOKEN_QUERY;
use windows::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};

use super::history::event_for;
use super::pipe::{Owned, Pipe};
use super::security::Descriptor;
use super::session::{identify_client, Client as Identified};
use super::*;
use crate::access::{self, Caller, Identification};
use crate::exit::ServiceExit;
use crate::testing::{
    self, open_client, same_user_only, standard_user, temp_dir, test_pipe_name, test_trust,
};

/// An engine with no GPUs (no backend is opened, no baseline written).
/// Settings stay in memory unless a directory is given.
pub(crate) fn engine(settings_dir: Option<&Path>) -> Engine {
    match settings_dir {
        Some(dir) => testing::engine_with_settings(dir, &test_trust()),
        None => testing::engine_without_gpus(),
    }
}

/// What the settings file in `dir` holds.
fn stored(dir: &Path) -> Option<MachineSettings> {
    settings_store::read(dir, &test_trust()).unwrap()
}

/// A pipe instance of its own, outside any server.
pub(crate) fn lone_pipe(name: &str, descriptor: &Descriptor) -> Pipe {
    let stop = Arc::new(AtomicBool::new(false));
    Pipe::create(name, true, descriptor, stop, Arc::new(Sessions::new()), Limits::default())
        .unwrap()
}

/// A pipe server on a private pipe name, run the way the service runs it:
/// the name is claimed, then clients are accepted until it is stopped.
pub(crate) struct Server {
    pub(crate) name: String,
    pub(crate) ctx: Arc<Context>,
    /// The presents `get_frames` measures.
    pub(crate) hand: Arc<crate::testing::HandFrames>,
    thread: JoinHandle<Result<(), ServerError>>,
}

impl Server {
    /// Starts a server with the contract's limits. `engine` is put into the
    /// slot at once; `None` leaves the slot empty, as before the first
    /// discovery has finished.
    pub(crate) fn start(tag: &str, engine: Option<Engine>, identify: Arc<Identify>) -> Self {
        Self::start_with(tag, engine, identify, Limits::default())
    }

    pub(crate) fn start_with(
        tag: &str,
        engine: Option<Engine>,
        identify: Arc<Identify>,
        limits: Limits,
    ) -> Self {
        let watcher = crate::testing::HandWatcher::new(Vec::new());
        let adapters = crate::adapters::Adapters::new(watcher, crate::adapters::CLOSE_LIMIT);
        Self::start_watched(tag, engine, identify, limits, adapters)
    }

    /// As [`Server::start_with`], with the watch over display adapters of
    /// `adapters`, through which `reload_driver` restarts one.
    pub(crate) fn start_watched(
        tag: &str,
        engine: Option<Engine>,
        identify: Arc<Identify>,
        limits: Limits,
        adapters: Arc<crate::adapters::Adapters>,
    ) -> Self {
        let name = test_pipe_name(tag);
        let frames = crate::testing::HandFrames::new();
        let ctx = Arc::new(Context {
            slot: Arc::new(crate::slot::EngineSlot::new()),
            stop: crate::stop::Stop::new(),
            sessions: Arc::new(Sessions::new()),
            identify,
            limits,
            adapters,
            frames: crate::frames::Frames::new(Arc::clone(&frames)),
        });
        if let Some(engine) = engine {
            ctx.slot.install(engine);
        }
        let thread = {
            let (name, ctx) = (name.clone(), Arc::clone(&ctx));
            thread::spawn(move || {
                let listener = match claim(&name, &ctx) {
                    Ok(listener) => listener,
                    Err(error) => panic!("the test server could not claim {name}: {error}"),
                };
                listener.run(&ctx, &mut || {})
            })
        };
        Self { name, ctx, hand: frames, thread }
    }

    pub(crate) fn connect(&self) -> Client {
        Client { pipe: open_client(&self.name), next_id: 1 }
    }

    /// Waits for the accept loop to end by itself (something told the
    /// service to stop) and tidies up.
    pub(crate) fn join(self) {
        self.thread.join().unwrap().unwrap();
        assert!(self.ctx.sessions.wait_until_empty(Duration::from_secs(5)), "sessions linger");
        if let Some(engine) = self.ctx.slot.take() {
            assert!(engine.shutdown_within(Duration::from_secs(5)));
        }
    }

    pub(crate) fn stop(self) {
        self.ctx.stop.request();
        self.join();
    }

    /// Whether the accept loop is still running.
    pub(crate) fn is_running(&self) -> bool {
        !self.thread.is_finished()
    }

    /// Waits for the accept loop to end by itself and returns how it ended;
    /// the service is then told to stop, and the rest tidied up.
    pub(crate) fn outcome(self) -> Result<(), ServerError> {
        let ended = self.thread.join().unwrap();
        self.ctx.stop.request();
        assert!(self.ctx.sessions.wait_until_empty(Duration::from_secs(5)), "sessions linger");
        if let Some(engine) = self.ctx.slot.take() {
            assert!(engine.shutdown_within(Duration::from_secs(5)));
        }
        ended
    }
}

pub(crate) struct Client {
    pub(crate) pipe: File,
    pub(crate) next_id: u64,
}

impl Client {
    pub(crate) fn message(&mut self) -> ServerMessage {
        let text = gt_ipc::read_frame(&mut self.pipe).unwrap();
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"))
    }

    /// Sends a request and returns its response, skipping events on the way.
    pub(crate) fn call(&mut self, method: &str, params: Value) -> Response {
        let id = self.next_id;
        self.next_id += 1;
        let request = Request::new(id, method, params);
        gt_ipc::write_frame(&mut self.pipe, &serde_json::to_string(&request).unwrap()).unwrap();
        loop {
            if let ServerMessage::Response(response) = self.message() {
                assert_eq!(response.id, id);
                return response;
            }
        }
    }

    pub(crate) fn ok<S: MethodSpec>(&mut self, params: Value) -> S::Result {
        match self.call(S::NAME, params).outcome {
            Ok(result) => serde_json::from_value(result).unwrap(),
            Err(error) => panic!("{} failed: {error:?}", S::NAME),
        }
    }

    pub(crate) fn refused(&mut self, method: &str, params: Value) -> ErrorBody {
        self.call(method, params).outcome.expect_err("the call should have been refused")
    }

    /// The next message, which must be an event.
    pub(crate) fn event(&mut self) -> Event {
        match self.message() {
            ServerMessage::Event(event) => event,
            other => panic!("expected an event, got {other:?}"),
        }
    }

    fn rating(&mut self) -> Option<u32> {
        self.ok::<m::GetSettings>(json!({})).settings.adapter_rating_mw
    }
}

/// Panics if the calling thread carries an impersonation token.
fn assert_not_impersonating() {
    let mut token = HANDLE::default();
    // SAFETY: the pseudo-handle of the current thread is always valid and
    // `token` is a writable HANDLE.
    let opened = unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut token) };
    match opened {
        Err(error) => assert_eq!(error.code(), ERROR_NO_TOKEN.to_hresult()),
        Ok(()) => {
            drop(Owned(token));
            panic!("the thread still carries a client's token");
        }
    }
}

#[test]
fn a_same_user_client_is_identified_and_the_thread_reverts() {
    let name = test_pipe_name("identify");
    let descriptor = Descriptor::for_pipe().unwrap();
    let pipe = lone_pipe(&name, &descriptor);
    let own = gt_platform::token::current_process_token_facts().unwrap();
    // Nobody has connected yet: nobody is identified.
    let nobody = access::identify_pipe_client(pipe.raw_handle(), Some(&own.user_sid));
    assert!(matches!(nobody, Identification::Unknown(_)), "{nobody:?}");
    assert_not_impersonating();

    let mut client = open_client(&name);
    assert!(pipe.connect(&mut || {}).unwrap());
    // Windows identifies the sender of the last data read, so a request has
    // to arrive first; the session identifies its client at the same point.
    gt_ipc::write_frame(&mut client, "{}").unwrap();
    assert_eq!(gt_ipc::read_frame(&mut &pipe).unwrap(), "{}");
    let expected = Caller {
        is_system: own.is_system,
        is_service_user: true,
        in_administrators_group: own.in_administrators_group,
        administrators_enabled: own.administrators_enabled,
        is_elevated: own.is_elevated,
    };
    let known = |identification| match identification {
        // The account is read with the facts, for the log.
        Identification::Known { caller, user_sid } => {
            assert_eq!(user_sid, own.user_sid);
            caller
        }
        other => panic!("the client was not identified: {other:?}"),
    };
    let identified = access::identify_pipe_client(pipe.raw_handle(), Some(&own.user_sid));
    assert_eq!(known(identified), expected);
    assert_not_impersonating();
    assert_eq!(known(live_identify()(&pipe)), expected);
    assert_not_impersonating();
    assert_eq!(access::decide(Some(expected), Access::Configure), Ok(()));
    // The same account as the service: it may tune as well.
    assert_eq!(access::decide(Some(expected), Access::Tune), Ok(()));
    // With the service's own account unknown the same client is not taken for it.
    let stranger = known(access::identify_pipe_client(pipe.raw_handle(), None));
    assert_eq!(stranger, Caller { is_service_user: false, ..expected });
    let client = Identified { caller: Some(expected), user_sid: Some(own.user_sid.clone()) };
    assert_eq!(identify_client(&pipe, &*live_identify()), Ok(client));
}

/// `SECURITY_IDENTIFICATION` for `CreateFileW`: the server may learn who the
/// client is but not act as it. (Microsoft Learn, CreateFileW, security
/// quality of service flags; std adds `SECURITY_SQOS_PRESENT` itself.)
const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;

/// Opens the client end of `name` offering its token at `qos_flags`.
fn open_client_at(name: &str, qos_flags: u32) -> File {
    use std::os::windows::fs::OpenOptionsExt;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let opened = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(qos_flags)
            .open(name);
        match opened {
            Ok(file) => return file,
            Err(error) if Instant::now() >= deadline => panic!("cannot connect: {error}"),
            Err(_) => thread::sleep(Duration::from_millis(20)),
        }
    }
}

#[test]
fn a_token_offered_for_identification_only_identifies_nobody() {
    let name = test_pipe_name("sqos");
    let descriptor = Descriptor::for_pipe().unwrap();
    let pipe = lone_pipe(&name, &descriptor);
    let own = gt_platform::token::current_process_token_facts().unwrap();
    // The very account the service runs as, which would hold `configure`.
    let mut client = open_client_at(&name, SECURITY_IDENTIFICATION);
    assert!(pipe.connect(&mut || {}).unwrap());
    gt_ipc::write_frame(&mut client, "{}").unwrap();
    assert_eq!(gt_ipc::read_frame(&mut &pipe).unwrap(), "{}");
    match access::identify_pipe_client(pipe.raw_handle(), Some(&own.user_sid)) {
        // Not a failure: the client chose to offer no more, as the command
        // line does for everything that only reads.
        Identification::Withheld => {}
        other => panic!("an identification-level token was classified: {other:?}"),
    }
    assert_not_impersonating();
    // Neither a level nor an account is taken from such a token.
    assert_eq!(identify_client(&pipe, &*live_identify()), Ok(Identified::default()));
    assert_eq!(Identified::default(), Identified { caller: None, user_sid: None });
    assert_eq!(access::level_of(None), Access::Read);
}

#[test]
fn only_a_token_that_cannot_be_read_is_logged_and_then_sparingly() {
    let marker = format!("identify-test-{}", gt_platform::secure_dir::random_suffix());
    let pipe = lone_pipe(&test_pipe_name("identify-log"), &Descriptor::for_pipe().unwrap());
    // A client that offers its token for identification only is served at
    // the lowest level, however often it comes; that is not a failure.
    let withheld: Arc<Identify> = Arc::new(|_: &Pipe| Identification::Withheld);
    for _ in 0..3 {
        assert_eq!(identify_client(&pipe, &*withheld), Ok(Identified::default()));
    }
    // A token that could not be read is served the same way and logged,
    // but a client that keeps coming cannot fill the log with it.
    let unreadable: Arc<Identify> = Arc::new({
        let marker = marker.clone();
        move |_: &Pipe| Identification::Unknown(marker.clone())
    });
    for _ in 0..200 {
        assert_eq!(identify_client(&pipe, &*unreadable), Ok(Identified::default()));
    }
    let logged = crate::log::capture::containing(&marker);
    assert!(logged.len() <= 1, "{logged:?}");
    for line in &logged {
        assert!(line.contains("could not be read") && line.contains("read access only"), "{line}");
    }
}

#[test]
fn a_long_request_from_a_client_below_override_is_not_read_and_the_session_goes_on() {
    let dir = temp_dir("long-request");
    let server = Server::start("long-request", Some(engine(Some(&dir))), live_identify());
    // A client that may only read: the token offered for identification.
    let pipe = open_client_at(&server.name, SECURITY_IDENTIFICATION);
    let mut limited = Client { pipe, next_id: 1 };
    limited.ok::<m::GetSystem>(json!({}));
    // 100,000 nested arrays' worth of bytes: well under a frame's megabyte,
    // over the 64 KiB read from such a client.
    let nested = json!({ "pad": vec![[0u8; 1]; 30_000] });
    // Sent by hand: the answer cannot carry the request's id.
    let request = Request::new(77, m::GetSystem::NAME, nested);
    gt_ipc::write_frame(&mut limited.pipe, &serde_json::to_string(&request).unwrap()).unwrap();
    let ServerMessage::Response(long) = limited.message() else { panic!("a response") };
    let error = long.outcome.expect_err("a long request is refused");
    assert_eq!(error.code, ErrorCode::TooLarge);
    assert_eq!(long.id, 0, "it was not read as JSON, so its id is not known");
    assert!(error.message.contains("is longer than the 65536 bytes"), "{}", error.message);
    assert!(error.message.contains("it was not read"), "{}", error.message);
    // The frame was read whole: the session is still in step.
    limited.ok::<m::GetSystem>(json!({}));
    // A request just under the limit is read as before.
    let under = limited.call(m::GetSystem::NAME, json!({ "pad": "x".repeat(60_000) }));
    assert_ne!(under.id, 0);
    drop(limited);
    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_identification_level_client_reads_but_cannot_configure() {
    let dir = temp_dir("sqos-session");
    let server = Server::start("sqos-session", Some(engine(Some(&dir))), live_identify());
    let pipe = open_client_at(&server.name, SECURITY_IDENTIFICATION);
    let mut limited = Client { pipe, next_id: 1 };
    let error = limited.refused(m::SetAdapterRating::NAME, json!({ "rating_mw": 330_000 }));
    assert_eq!(error.code, ErrorCode::AccessDenied);
    assert!(error.message.contains("holds `read`"), "{}", error.message);
    assert_eq!(limited.rating(), None);
    limited.ok::<m::GetSystem>(json!({}));
    assert!(!dir.join(settings_store::SETTINGS_FILE).exists());
    // The same account connecting the ordinary way is the service's own
    // account and may configure: only the offered level made the difference.
    let mut full = server.connect();
    let set = full.ok::<m::SetAdapterRating>(json!({ "rating_mw": 330_000 }));
    assert_eq!(stored(&dir), Some(set.settings));
    assert_eq!(limited.rating(), Some(330_000));
    drop((limited, full));
    server.stop();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_same_user_sets_reads_back_and_clears_the_rating() {
    let dir = temp_dir("rating");
    let server = Server::start("rating", Some(engine(Some(&dir))), same_user_only());
    let mut client = server.connect();
    assert_eq!(client.rating(), None);
    assert!(!dir.join(settings_store::SETTINGS_FILE).exists());

    let set = client.ok::<m::SetAdapterRating>(json!({ "rating_mw": 330_000 }));
    assert_eq!(set.settings.adapter_rating_mw, Some(330_000));
    assert_eq!(client.rating(), Some(330_000));
    assert_eq!(stored(&dir), Some(set.settings));
    // Another connection reads the same stored value.
    let mut other = server.connect();
    assert_eq!(other.rating(), Some(330_000));

    // Out of range (330 is the rating typed in watts): refused, nothing changes.
    for bad in [0u32, 330, 19_999, 1_000_001, u32::MAX] {
        let error = client.refused(m::SetAdapterRating::NAME, json!({ "rating_mw": bad }));
        assert_eq!(error.code, ErrorCode::InvalidParams, "{bad}");
        assert!(error.message.contains("outside the accepted range"), "{}", error.message);
        assert_eq!(client.rating(), Some(330_000));
    }
    // Not a rating at all; a missing field is not read as "clear".
    let not_ratings =
        [json!({}), Value::Null, json!({ "rating_mw": -1 }), json!({ "rating_mw": "330000" })];
    for bad in not_ratings {
        let error = client.refused(m::SetAdapterRating::NAME, bad.clone());
        assert_eq!(error.code, ErrorCode::InvalidParams, "{bad}");
    }
    assert_eq!(stored(&dir), Some(set.settings));
    // The bounds themselves are accepted.
    for edge in [20_000u32, 1_000_000] {
        let set = client.ok::<m::SetAdapterRating>(json!({ "rating_mw": edge }));
        assert_eq!(set.settings.adapter_rating_mw, Some(edge));
    }

    let cleared = client.ok::<m::SetAdapterRating>(json!({ "rating_mw": null }));
    assert_eq!(cleared.settings, MachineSettings::default());
    assert_eq!(client.rating(), None);
    assert_eq!(other.rating(), None);
    assert_eq!(stored(&dir), Some(MachineSettings::default()));

    drop((client, other));
    server.stop();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The service's real rule ([`settings_store::Trust::machine`]) on a
/// directory that does not exist yet: exactly what `gputuner-service
/// --console` meets on a machine where the data directory was never made.
#[test]
fn an_unelevated_service_says_it_needs_administrator_rights() {
    let dir = temp_dir("needs-admin");
    let machine = settings_store::Trust::machine();
    let engine = testing::engine_with_settings(&dir, &machine);
    let server = Server::start("needs-admin", Some(engine), same_user_only());
    let mut client = server.connect();
    let own = gt_platform::token::current_process_token_facts().unwrap();
    let response = client.call(m::SetAdapterRating::NAME, json!({ "rating_mw": 330_000 }));
    if access::has_administrator_rights(&own) {
        // Run from an administrator terminal the directory can be made.
        assert!(response.is_ok(), "{response:?}");
        assert_eq!(client.rating(), Some(330_000));
    } else {
        let error = response.outcome.expect_err("an unelevated service cannot store the rating");
        assert_eq!(error.code, ErrorCode::ServiceNotElevated);
        assert_eq!(serde_json::to_value(error.code).unwrap(), "service_not_elevated");
        assert_eq!(error.message, access::ServiceNotElevated.to_string());
        // The technical cause stays in the service log.
        for detail in ["CreateDirectoryW", "0x", "gt-service-"] {
            assert!(!error.message.contains(detail), "{}", error.message);
        }
        // Nothing was stored, taken into use or left behind.
        assert_eq!(client.rating(), None);
        assert!(!dir.exists());
        // The connection goes on serving.
        client.ok::<m::Hello>(json!({ "protocol_version": gt_ipc::PROTOCOL_VERSION }));
    }
    drop(client);
    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_client_without_configure_is_refused_and_stays_connected() {
    let cases: [(&str, Arc<Identify>); 2] = [
        ("refused-user", standard_user("S-1-5-21-10-20-30-1001")),
        ("refused-unknown", Arc::new(|_: &Pipe| Identification::Unknown("test".into()))),
    ];
    for (tag, identify) in cases {
        let dir = temp_dir(tag);
        let server = Server::start(tag, Some(engine(Some(&dir))), identify);
        let mut client = server.connect();
        // Refused whatever the params hold: they are not even looked at.
        for params in [json!({ "rating_mw": 330_000 }), json!({ "rating_mw": null }), json!({})] {
            let error = client.refused(m::SetAdapterRating::NAME, params);
            assert_eq!(error.code, ErrorCode::AccessDenied, "{tag}");
            assert_eq!(serde_json::to_value(error.code).unwrap(), "access_denied");
            assert!(error.message.starts_with("not permitted"), "{}", error.message);
        }
        // The same connection goes on answering everything that only reads.
        client.ok::<m::Hello>(json!({ "protocol_version": gt_ipc::PROTOCOL_VERSION }));
        assert_eq!(client.rating(), None);
        client.ok::<m::GetSystem>(json!({}));
        client.ok::<m::GetTelemetry>(json!({}));
        client.ok::<m::GetSystemHistory>(json!({}));
        client.ok::<m::GetReport>(json!({}));
        client.ok::<m::Subscribe>(json!({}));
        assert!(client.ok::<m::Unsubscribe>(json!({})).was_subscribed);
        // Nothing was stored.
        assert!(!dir.join(settings_store::SETTINGS_FILE).exists(), "{tag}");
        drop(client);
        server.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A thread that cannot stop acting as a client must not go on, and the
/// service ends its process with exit code 6. Here the service's stop state
/// records that; `serve` and its caller do the ending.
#[test]
fn a_client_the_thread_cannot_revert_from_is_not_answered_and_the_service_ends() {
    let identify: Arc<Identify> = Arc::new(|_: &Pipe| {
        Identification::Unsafe(windows::core::Error::from(ERROR_ACCESS_DENIED))
    });
    let server = Server::start("revert", Some(engine(None)), identify);
    let mut dropped = server.connect();
    let params = json!({ "protocol_version": gt_ipc::PROTOCOL_VERSION });
    let request = serde_json::to_string(&Request::new(1, m::Hello::NAME, params)).unwrap();
    // The request may or may not still be accepted; it is never answered.
    let _ = gt_ipc::write_frame(&mut dropped.pipe, &request);
    assert!(gt_ipc::read_frame(&mut dropped.pipe).is_err());
    let stop = Arc::clone(&server.ctx.stop);
    // The accept loop ends by itself: nobody asked for this stop.
    server.join();
    assert!(stop.is_set() && !stop.was_requested());
    let failures = stop.failures();
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert_eq!(failures[0].exit, ServiceExit::StillActingAsClient);
    assert_eq!(failures[0].exit.code(), 6);
    assert!(failures[0].abandon, "the process is ended, not wound down");
    assert!(failures[0].reason.contains("own identity"), "{}", failures[0].reason);
}

#[test]
fn the_gpu_filter_never_holds_back_the_system_event() {
    let (g0, g1) = (GpuId::new("g0"), GpuId::new("g1"));
    let gpu = |id: &GpuId| SampleEvent::Gpu { gpu: id.clone(), sample: TelemetrySample::empty(5) };
    let (only_g0, no_gpu): ([GpuId; 1], [GpuId; 0]) = ([g0.clone()], []);
    assert_eq!(event_for(gpu(&g0), None).unwrap().event, "telemetry");
    assert_eq!(event_for(gpu(&g0), Some(&only_g0)).unwrap().event, "telemetry");
    assert!(event_for(gpu(&g1), Some(&only_g0)).is_none());
    assert!(event_for(gpu(&g0), Some(&no_gpu)).is_none());
    for filter in [None, Some(&only_g0[..]), Some(&no_gpu[..])] {
        let system = SampleEvent::System { sample: SystemSample::empty(5) };
        let event = event_for(system, filter).unwrap();
        assert_eq!(event.event, "system_telemetry");
        // Readings the machine did not give are null, never 0 or false.
        let sample = &event.data["sample"];
        assert_eq!(sample["timestamp_ms"], 5);
        for field in ["on_ac", "battery_present", "charging", "discharging", "battery_rate_mw"] {
            assert!(sample[field].is_null(), "{field}");
        }
        assert!(sample["battery_percent"].is_null() && sample["battery_assist"].is_null());
    }
}
