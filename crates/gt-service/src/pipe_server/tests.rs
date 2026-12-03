//! Tests of the pure parts of the pipe server, and helpers the other test
//! modules share.

use std::fs::File;
use std::thread;
use std::time::Duration;

use gt_core::telemetry::FanReading;
use gt_core::{GpuId, TelemetrySample};
use gt_ipc::methods as m;
use gt_ipc::{Request, Response, ServerMessage};
use gt_platform::token::TokenFacts;

use super::dispatch::reply;
use super::history::{fit_history, MAX_HISTORY_SAMPLES};
use super::security::{descriptor_sddl, is_plain_sid, pipe_sddl, Descriptor};
use super::wire_tests::{engine, Server};
use super::*;
use crate::testing::open_client;

/// A sample about as large as one can get: every fan slot, widest numbers.
fn big_sample(timestamp_ms: u64) -> TelemetrySample {
    let mut sample = TelemetrySample::empty(timestamp_ms);
    sample.gpu_util_percent = Some(u32::MAX);
    sample.memory_util_percent = Some(u32::MAX);
    sample.memory_used_bytes = Some(u64::MAX);
    sample.memory_total_bytes = Some(u64::MAX);
    sample.fans = (0..16)
        .map(|index| FanReading { index, speed_rpm: Some(u32::MAX), duty_percent: Some(u32::MAX) })
        .collect();
    sample
}

fn history(count: u64) -> m::GetHistoryResult {
    m::GetHistoryResult {
        gpu: GpuId::new("g0"),
        interval_ms: 1_000,
        samples: (0..count).map(big_sample).collect(),
        truncated: false,
    }
}

#[test]
fn a_full_history_of_large_samples_is_trimmed_to_one_frame() {
    let full = history(MAX_HISTORY_SAMPLES as u64);
    assert!(serde_json::to_vec(&full).unwrap().len() > gt_ipc::MAX_FRAME_LEN);
    let fitted = fit_history(full);
    assert!(fitted.truncated);
    assert!(!fitted.samples.is_empty());
    // The newest sample survives; the oldest ones were dropped.
    assert_eq!(fitted.samples.last().unwrap().timestamp_ms, MAX_HISTORY_SAMPLES as u64 - 1);
    let value = reply::<m::GetHistory>(fitted).unwrap();
    let response = ServerMessage::Response(Response::ok(7, value));
    let mut frame = Vec::new();
    gt_ipc::write_message(&mut frame, &response).expect("fits one frame");
}

#[test]
fn a_small_history_is_left_alone() {
    let fitted = fit_history(history(10));
    assert!(!fitted.truncated);
    assert_eq!(fitted.samples.len(), 10);
}

#[test]
fn users_cannot_create_pipe_instances() {
    let sddl = pipe_sddl(Some("S-1-5-21-1-2-3-1001"));
    let ace = sddl.split('(').find(|a| a.ends_with(";AU)")).unwrap();
    let mask = ace.split(';').nth(2).unwrap().trim_start_matches("0x");
    let mask = u32::from_str_radix(mask, 16).unwrap();
    assert_eq!(mask & 0x4, 0, "FILE_CREATE_PIPE_INSTANCE must not be granted");
    assert_eq!(mask & 0x3, 0x3, "read and write data are needed to talk");
    assert!(Descriptor::for_pipe().is_ok());
}

const FIXED: &str = "D:(D;;GA;;;NU)(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x12019b;;;AU)";

#[test]
fn sddl_adds_the_owner_between_the_fixed_entries() {
    assert_eq!(pipe_sddl(None), FIXED);
    assert_eq!(pipe_sddl(Some("S-1-5-18")), FIXED, "LocalSystem is already covered");
    assert_eq!(
        pipe_sddl(Some("S-1-5-21-10-20-30-1001")),
        FIXED.replace("(A;;0x", "(A;;GA;;;S-1-5-21-10-20-30-1001)(A;;0x")
    );
    for bad in ["", "WD", "S-1-5-", "S-1-1-0)(A;;GA;;;WD", "S-1-5-21-x"] {
        assert_eq!(pipe_sddl(Some(bad)), FIXED, "{bad:?} must be ignored");
        assert!(!is_plain_sid(bad), "{bad:?}");
    }
}

fn facts(user_sid: &str, administrators_enabled: bool) -> TokenFacts {
    TokenFacts {
        is_system: user_sid == gt_platform::token::LOCAL_SYSTEM_SID,
        user_sid: user_sid.to_owned(),
        in_administrators_group: true,
        administrators_enabled,
        is_elevated: administrators_enabled,
    }
}

#[test]
fn as_system_the_pipe_names_system_as_its_owner() {
    const USER: &str = "S-1-5-21-10-20-30-1001";
    // LocalSystem: the owner is spelled out, the entries are the fixed ones.
    let system = descriptor_sddl(&facts("S-1-5-18", true));
    assert_eq!(system, format!("O:SY{FIXED}"));
    // An elevated administrator: covered by the fixed entries, and the
    // owner is left to Windows (Administrators).
    assert_eq!(descriptor_sddl(&facts(USER, true)), FIXED);
    // Unelevated: the account gets its own entry, or it could not create
    // the second instance of its own pipe.
    let unelevated = descriptor_sddl(&facts(USER, false));
    assert_eq!(unelevated, pipe_sddl(Some(USER)));
    assert!(!unelevated.starts_with("O:") && unelevated.contains(USER));
    // Every one of them is a descriptor Windows accepts.
    for sddl in [system, unelevated, FIXED.to_string()] {
        assert!(Descriptor::from_sddl(&sddl).is_ok(), "{sddl}");
    }
    assert!(Descriptor::from_sddl("not a descriptor").is_err());
}

#[test]
fn the_limits_are_the_contracts() {
    let limits = Limits::default();
    assert_eq!(limits.max_clients, 16);
    assert_eq!(limits.first_request, Duration::from_secs(5));
    assert_eq!(limits.claim_wait, Duration::from_secs(10));
    assert_eq!(limits.sessions_leave, Duration::from_secs(2));
    assert_eq!(limits.write, Duration::from_secs(5));
    // The texts of the two schema examples.
    let schema = |file: &str| -> serde_json::Value {
        let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
        serde_json::from_str(&std::fs::read_to_string(schemas.join(file)).unwrap()).unwrap()
    };
    let starting = schema("error.starting.response.json");
    assert_eq!(starting["error"]["code"], "starting");
    assert_eq!(starting["error"]["message"], STARTING_MESSAGE);
    let busy = schema("error.busy.response.json");
    assert_eq!(busy["error"]["code"], "busy");
    assert_eq!(busy["error"]["message"], BUSY_MESSAGE);
}

#[test]
fn sessions_are_counted_and_told_to_leave_by_epoch() {
    let sessions = Arc::new(Sessions::new());
    assert!(sessions.wait_until_empty(Duration::ZERO));
    let place = LiveSlot::take(&sessions);
    let other = LiveSlot::take(&sessions);
    assert_eq!(sessions.live(), 2);
    assert!(!sessions.wait_until_empty(Duration::from_millis(30)));
    drop(place);
    let releasing = thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        drop(other);
    });
    assert!(sessions.wait_until_empty(Duration::from_secs(5)));
    releasing.join().unwrap();
    let before = sessions.epoch();
    sessions.disconnect_all();
    assert_eq!(sessions.epoch(), before + 1);
}

pub(crate) fn hello(client: &mut File, id: u64) {
    let params = serde_json::json!({ "protocol_version": gt_ipc::PROTOCOL_VERSION });
    let request = Request::new(id, m::Hello::NAME, params);
    gt_ipc::write_frame(client, &serde_json::to_string(&request).unwrap()).unwrap();
    let text = gt_ipc::read_frame(client).unwrap();
    let response: Response = serde_json::from_str(&text).unwrap();
    assert_eq!(response.id, id);
    assert!(response.is_ok(), "{text}");
}

/// Regression: an unelevated server could not create a second instance of
/// its own pipe, so it died after the first client.
#[test]
fn serves_clients_one_after_another_and_side_by_side() {
    let server = Server::start("accept", Some(engine(None)), live_identify());
    let mut one = open_client(&server.name);
    hello(&mut one, 1);
    drop(one);
    let mut two = open_client(&server.name);
    hello(&mut two, 2);
    let mut three = open_client(&server.name);
    hello(&mut three, 3);
    hello(&mut two, 4);
    drop((two, three));
    server.stop();
}

/// Sends `hello` and returns the answer, whatever it is.
fn hello_answer(client: &mut File, id: u64) -> Response {
    let params = serde_json::json!({ "protocol_version": gt_ipc::PROTOCOL_VERSION });
    let request = Request::new(id, m::Hello::NAME, params);
    gt_ipc::write_frame(client, &serde_json::to_string(&request).unwrap()).unwrap();
    let text = gt_ipc::read_frame(client).unwrap();
    serde_json::from_str(&text).unwrap()
}

/// One more server instance of `name`, made by the test and not by the
/// server: it takes one of the instances `nMaxInstances` allows.
fn extra_instance(server: &Server) -> Pipe {
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let descriptor = Descriptor::for_pipe().unwrap();
    Pipe::create(&server.name, false, &descriptor, stop, Arc::new(Sessions::new()), server.ctx.limits)
        .expect("the test's own instance of the pipe")
}

/// A server with one client place: two instances of its pipe at most, the
/// one that listens and the one of the client. After one client has come
/// and gone, so that the server is known to own the name and holds only its
/// listening instance, the test takes the other instance itself.
fn server_with_no_instance_left(tag: &str) -> (Server, Pipe) {
    let instance_retry = Duration::from_millis(10);
    let limits = Limits { max_clients: 1, instance_retry, ..Limits::default() };
    let server = Server::start_with(tag, Some(engine(None)), live_identify(), limits);
    let mut first = open_client(&server.name);
    hello(&mut first, 1);
    drop(first);
    assert!(server.ctx.sessions.wait_until_empty(Duration::from_secs(10)));
    let blocker = extra_instance(&server);
    (server, blocker)
}

/// Brief P47-P, finding 5: one failed creation of the next instance of the
/// pipe ended the accept loop, and with it the whole service (exit code 7,
/// and the user's tuning put back). Now the failure is logged, the client
/// that connected waits while the creation is tried again after a pause,
/// and it is served once an instance can be created again.
#[test]
fn a_failed_creation_of_the_next_instance_is_tried_again_and_the_client_served() {
    let (server, blocker) = server_with_no_instance_left("next-instance");
    let mut waiting = open_client(&server.name);
    // Windows lets the server create an instance again after a moment,
    // fewer failures than the limit at the pause of 10 ms.
    let freeing = thread::spawn(move || {
        thread::sleep(Duration::from_millis(80));
        drop(blocker);
    });
    hello(&mut waiting, 2);
    freeing.join().unwrap();
    assert!(server.is_running(), "the accept loop ended");
    assert!(!server.ctx.stop.is_set());
    let logged = crate::log::capture::containing("could not create the next instance of pipe");
    assert!(logged.iter().any(|line| line.contains(&server.name)), "{logged:?}");
    drop(waiting);
    // And the clients after it as before.
    let mut next = open_client(&server.name);
    let _ = hello_answer(&mut next, 3);
    drop(next);
    server.stop();
}

/// Only failures in a row up to the limit the accept loop has for its
/// other failures are borne; past it the loop ends with the error that
/// stops the service.
#[test]
fn creations_of_the_next_instance_that_keep_failing_end_the_server() {
    let (server, blocker) = server_with_no_instance_left("next-instance-limit");
    let waiting = open_client(&server.name);
    let error = server.outcome().expect_err("the loop ends with an error");
    let limit = super::accept::ACCEPT_FAILURE_LIMIT;
    assert!(error.to_string().contains(&format!("{limit} times in a row")), "{error}");
    drop((waiting, blocker));
}

/// Whether the server closes the connection `client` has within `limit`.
/// Everything it is sent until then is read and thrown away, on a thread of
/// its own, which a connection that stays open leaves behind.
fn closed_within(client: &File, limit: Duration) -> bool {
    let mut reader = client.try_clone().unwrap();
    let (closed, done) = std::sync::mpsc::channel();
    thread::spawn(move || {
        while gt_ipc::read_frame(&mut reader).is_ok() {}
        let _ = closed.send(());
    });
    done.recv_timeout(limit).is_ok()
}

/// Brief P47-P, finding 8: a panic in a session's thread outside the
/// `catch_unwind` around `dispatch` left the event stream running with no
/// session behind it: the client kept getting events, was never answered,
/// and its place was given back while its pipe instance stayed open. Now
/// what the end of `serve` does happens on every way out. The panic is made
/// here by a pace no clock can count (`fresh_read_every` of
/// `Duration::MAX`): working out the next turn overflows the clock, in the
/// session's own thread before the request reaches `dispatch`.
#[test]
fn a_panic_in_a_session_outside_dispatch_still_ends_its_stream_and_its_connection() {
    let limits = Limits { fresh_read_every: Duration::MAX, ..Limits::default() };
    let withheld: Arc<Identify> = Arc::new(|_: &Pipe| crate::access::Identification::Withheld);
    let server = Server::start_with("panic-outside", Some(engine(None)), withheld, limits);
    let mut client = server.connect();
    client.ok::<m::Subscribe>(serde_json::json!({}));
    // A fresh read by a client that holds only `read`: its pace panics.
    let request = Request::new(99, m::GetSystem::NAME, serde_json::json!({}));
    gt_ipc::write_frame(&mut client.pipe, &serde_json::to_string(&request).unwrap()).unwrap();
    assert!(closed_within(&client.pipe, Duration::from_secs(10)), "the connection stayed open");
    assert!(server.ctx.sessions.wait_until_empty(Duration::from_secs(5)));
    drop(client);
    server.stop();
}

/// Brief P47-P, finding 9: a stream that ended by itself (here because the
/// engine that fed it is gone) left its session marked subscribed: the
/// client got no more events, was never told, and, exempt from the idle
/// limit, kept its place for good. Now the client is dropped, so that it
/// connects again, and that is logged.
#[test]
fn a_stream_that_ends_by_itself_drops_its_client() {
    let server = Server::start("stream-ends", Some(engine(None)), live_identify());
    let mut client = server.connect();
    client.ok::<m::Subscribe>(serde_json::json!({}));
    let engine = server.ctx.slot.take().expect("the engine in use");
    assert!(engine.shutdown_within(Duration::from_secs(5)));
    drop(engine);
    assert!(closed_within(&client.pipe, Duration::from_secs(10)), "the connection stayed open");
    assert!(server.ctx.sessions.wait_until_empty(Duration::from_secs(5)));
    let logged = crate::log::capture::containing("ended by itself");
    assert!(logged.iter().any(|line| line.contains("connects again")), "{logged:?}");
    drop(client);
    server.stop();
}
