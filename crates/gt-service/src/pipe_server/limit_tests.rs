//! Tests of what the server does at its limits: before an engine exists, at
//! the client limit, with a silent client, when every client leaves at
//! once, when the pipe name is held, and when the engine is replaced.
//! Every test uses a pipe name of its own, never the real one.

use std::fs::OpenOptions;
use std::io::Write;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use gt_ipc::methods as m;
use gt_ipc::{ErrorCode, Method, Request, Response};
use serde_json::json;
use windows::core::HSTRING;
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_NO_DATA, ERROR_PIPE_BUSY};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Pipes::{
    CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};

use super::accept::describe_holder;
use super::security::{pipe_sddl, Descriptor};
use super::wire_tests::{engine, lone_pipe, Client, Server};
use super::*;
use crate::log;
use crate::slot::EngineSlot;
use crate::testing::{elevated_administrator, open_client, test_pipe_name, wait_for};

fn hello_params() -> serde_json::Value {
    json!({ "protocol_version": gt_ipc::PROTOCOL_VERSION })
}

/// Tries to become the first instance of the pipe `name`, as a process
/// that wants to take the name over would.
fn try_first_instance(name: &str) -> windows::core::Result<OwnedHandle> {
    // SAFETY: the name is a NUL-terminated string that outlives the call;
    // no security attributes are passed.
    let handle = unsafe {
        CreateNamedPipeW(
            &HSTRING::from(name),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            4096,
            4096,
            0,
            None,
        )
    };
    if handle.is_invalid() {
        return Err(windows::core::Error::from_thread());
    }
    // SAFETY: a valid handle nothing else owns; closed once, on drop.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle.0) })
}

/// Panics unless the pipe `name` is held by somebody: an attempt to become
/// its first instance must fail, with "access denied" or, while the pipe
/// has as many instances as it allows, with "all pipe instances are busy".
fn assert_name_is_held(name: &str) {
    match try_first_instance(name) {
        Ok(_) => panic!("the pipe name {name} was free for the taking"),
        Err(error) => {
            let held = [ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY];
            assert!(held.iter().any(|code| error.code() == code.to_hresult()), "{error}");
        }
    }
}

/// The contract's limits, with the limit per account and the slots kept
/// for clients that may change the tuning taken away, for tests whose
/// clients are all of this process's account.
fn one_account_may_fill_every_slot() -> Limits {
    Limits { per_account: MAX_CLIENTS, read_clients: MAX_CLIENTS, ..Limits::default() }
}

fn context(limits: Limits) -> Context {
    Context {
        slot: Arc::new(EngineSlot::new()),
        stop: crate::stop::Stop::new(),
        sessions: Arc::new(Sessions::new()),
        identify: live_identify(),
        limits,
        adapters: crate::adapters::Adapters::new(
            crate::testing::HandWatcher::new(Vec::new()),
            crate::adapters::CLOSE_LIMIT,
        ),
        frames: crate::frames::Frames::new(crate::testing::HandFrames::new()),
    }
}

#[test]
fn every_method_but_hello_answers_starting_until_an_engine_exists() {
    // An elevated administrator, who may call every method, the two of the
    // power-ceiling override included.
    let admin = elevated_administrator("S-1-5-21-10-20-30-500");
    let server = Server::start("starting", None, admin);
    let mut client = server.connect();
    // `hello` never answers `starting`.
    let greeting = client.ok::<m::Hello>(hello_params());
    assert_eq!(greeting.protocol_version, gt_ipc::PROTOCOL_VERSION);
    for method in Method::ALL {
        if method == Method::Hello {
            continue;
        }
        // The params are not even looked at: there is nothing to ask yet.
        for params in [json!({}), json!({ "rating_mw": 330_000 }), json!({ "gpu": "g0" })] {
            let error = client.refused(method.name(), params);
            assert_eq!(error.code, ErrorCode::Starting, "{method:?}");
            assert_eq!(error.message, STARTING_MESSAGE, "{method:?}");
        }
    }
    assert_eq!(serde_json::to_value(ErrorCode::Starting).unwrap(), "starting");

    // The first discovery finishes: the same connection gets real answers.
    server.ctx.slot.install(engine(None));
    assert!(client.ok::<m::GetSystem>(json!({})).gpus.is_empty());
    assert_eq!(client.ok::<m::GetSettings>(json!({})).settings.adapter_rating_mw, None);
    client.ok::<m::GetTelemetry>(json!({}));
    client.ok::<m::Subscribe>(json!({}));
    assert!(client.ok::<m::Unsubscribe>(json!({})).was_subscribed);
    client.ok::<m::Hello>(hello_params());
    // The two methods of the power-ceiling override are in the walk, and
    // now get past `starting`: this engine has no GPU `g0`.
    assert!(Method::ALL.contains(&Method::GetOverride));
    assert!(Method::ALL.contains(&Method::PutFirmwareImage));
    let error = client.refused(m::GetOverride::NAME, json!({ "gpu": "g0" }));
    assert_eq!(error.code, ErrorCode::InvalidParams);
    let piece = json!({
        "gpu": "g0", "total_bytes": 1, "offset": 0, "data_hex": "00",
        "sha256": "6e340b9cffb37a989ca544e6bb780a2c78901d3fb33738768511a30617afa01d"
    });
    assert_eq!(client.refused(m::PutFirmwareImage::NAME, piece).code, ErrorCode::InvalidParams);
    drop(client);
    server.stop();
}

#[test]
fn a_connection_beyond_the_client_limit_is_answered_busy_and_closed() {
    // Every client here is this process's account: the limit per account
    // and the slots kept are the business of `fairness_tests`.
    let limits = one_account_may_fill_every_slot();
    let server = Server::start_with("busy", Some(engine(None)), live_identify(), limits);
    let most = Limits::default().max_clients;
    assert_eq!(most, 16);
    let mut clients: Vec<Client> = (0..most)
        .map(|_| {
            let mut client = server.connect();
            client.ok::<m::Hello>(hello_params());
            client
        })
        .collect();
    assert_eq!(server.ctx.sessions.live(), most);

    // One more: its first request, whatever it is, is answered `busy`.
    let mut extra = server.connect();
    let error = extra.refused(m::GetSystem::NAME, json!({}));
    assert_eq!(error.code, ErrorCode::Busy);
    assert_eq!(error.message, BUSY_MESSAGE);
    assert_eq!(serde_json::to_value(error.code).unwrap(), "busy");
    // And the connection is closed: nothing more is answered on it.
    let again = serde_json::to_string(&Request::new(2, m::Hello::NAME, hello_params())).unwrap();
    let _ = gt_ipc::write_frame(&mut extra.pipe, &again);
    assert!(gt_ipc::read_frame(&mut extra.pipe).is_err());
    drop(extra);
    assert_eq!(server.ctx.sessions.live(), most, "a turned-away client takes no place");

    // The sixteen go on being served, and so does the name.
    for client in &mut clients {
        client.ok::<m::GetSettings>(json!({}));
    }
    assert_name_is_held(&server.name);

    // A place frees up: the next client is served again.
    drop(clients.pop());
    wait_for("a session to leave", || server.ctx.sessions.live() == most - 1);
    let mut next = server.connect();
    next.ok::<m::Hello>(hello_params());
    next.ok::<m::GetSystem>(json!({}));
    drop((clients, next));
    server.stop();
}

#[test]
fn a_client_that_sends_no_request_in_time_is_dropped() {
    let first_request = Duration::from_millis(400);
    let limits = Limits { first_request, ..Limits::default() };
    let server = Server::start_with("deadline", Some(engine(None)), live_identify(), limits);
    let begun = Instant::now();
    let mut silent = server.connect();
    // Half a request is no request: the length of a frame and nothing else.
    let mut half = server.connect();
    half.pipe.write_all(&200u32.to_le_bytes()).unwrap();
    let mut talker = server.connect();
    talker.ok::<m::Hello>(hello_params());

    assert!(gt_ipc::read_frame(&mut silent.pipe).is_err(), "the silent client was kept");
    assert!(gt_ipc::read_frame(&mut half.pipe).is_err(), "the half-sent request was awaited");
    let waited = begun.elapsed();
    assert!(waited >= first_request, "dropped after {waited:?}, before the limit");
    assert!(waited < Limits::default().idle / 4, "dropped by the idle limit, not this one");

    // A client whose first request came in time stays, long past the limit.
    thread::sleep(first_request * 2);
    talker.ok::<m::GetSettings>(json!({}));
    wait_for("the dropped sessions to end", || server.ctx.sessions.live() == 1);
    drop((silent, half, talker));
    server.stop();
}

#[test]
fn the_server_still_holds_an_instance_when_every_client_leaves_at_once() {
    let limits = one_account_may_fill_every_slot();
    let server = Server::start_with("held", Some(engine(None)), live_identify(), limits);
    let most = Limits::default().max_clients;
    // Wait for the server to own the name.
    drop(server.connect());
    assert_name_is_held(&server.name);
    for round in 0..3 {
        let mut clients: Vec<Client> = (0..most).map(|_| server.connect()).collect();
        for client in &mut clients {
            client.ok::<m::Hello>(hello_params());
        }
        // In the last round a seventeenth client sits on the listening
        // instance itself, waiting to be told `busy`.
        let extra = (round == 2).then(|| open_client(&server.name));
        assert_name_is_held(&server.name);
        // Everybody hangs up together, and somebody tries to take the name
        // at that very moment and for a while after.
        drop(clients);
        drop(extra);
        for _ in 0..200 {
            assert_name_is_held(&server.name);
        }
        wait_for("every session to end", || server.ctx.sessions.live() == 0);
        assert_name_is_held(&server.name);
        // And the server goes on serving.
        let mut next = server.connect();
        next.ok::<m::Hello>(hello_params());
    }
    let name = server.name.clone();
    server.stop();
    // Only once the server has stopped is the name free again.
    assert!(try_first_instance(&name).is_ok());
}

/// The path clients take in the installed service: through the entry for
/// authenticated users, with no entry for their own account. The tests
/// otherwise never use it, because an unelevated server adds an entry for
/// the account it runs as, which is also the account of the test client.
#[test]
fn a_pipe_with_only_the_fixed_entries_admits_a_read_and_write_client() {
    let name = test_pipe_name("fixed-entries");
    let descriptor = Descriptor::from_sddl(&pipe_sddl(None)).unwrap();
    let pipe = lone_pipe(&name, &descriptor);
    let mut client = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&name)
        .expect("a local user must be able to connect for reading and writing");
    assert!(pipe.connect(&mut || {}).unwrap());
    gt_ipc::write_frame(&mut client, "{\"to\":\"server\"}").unwrap();
    assert_eq!(gt_ipc::read_frame(&mut &pipe).unwrap(), "{\"to\":\"server\"}");
    pipe.write_frame_bytes(&frame("{\"to\":\"client\"}"), None).unwrap();
    assert_eq!(gt_ipc::read_frame(&mut client).unwrap(), "{\"to\":\"client\"}");

    // What that entry does not give: serving the pipe. Without
    // administrator rights this process is just such a user, and it cannot
    // add an instance to the pipe it created itself.
    let own = gt_platform::token::current_process_token_facts().unwrap();
    if !own.is_system && !own.administrators_enabled {
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let sessions = Arc::new(Sessions::new());
        let second = Pipe::create(&name, false, &descriptor, stop, sessions, Limits::default());
        match second {
            Ok(_) => panic!("a plain user could create an instance of the pipe"),
            Err(error) => assert!(error.is_name_held(), "{error}"),
        }
    }
}

use super::pipe::Pipe;

fn frame(text: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    gt_ipc::write_frame(&mut bytes, text).unwrap();
    bytes
}

#[test]
fn a_held_name_is_tried_for_the_limit_and_its_holder_is_named_once() {
    let name = test_pipe_name("claim-held");
    let holder = try_first_instance(&name).unwrap();
    let claim_wait = Duration::from_millis(700);
    let ctx = context(Limits { claim_wait, ..Limits::default() });
    let own_process = format!("process {}", std::process::id());

    let begun = Instant::now();
    let error = match claim(&name, &ctx) {
        Ok(_) => panic!("a name that is held was claimed"),
        Err(error) => error,
    };
    assert!(begun.elapsed() >= claim_wait, "gave up after {:?}", begun.elapsed());
    match &error {
        ClaimError::Held { holder, waited, .. } => {
            // The server's process and program, and the pipe's owner.
            assert!(holder.contains(&own_process), "{holder}");
            assert!(holder.contains("pipe owner S-1-"), "{holder}");
            let program = std::env::current_exe().unwrap();
            let program = program.file_name().unwrap().to_string_lossy().into_owned();
            assert!(holder.contains(&program), "{holder}");
            assert_eq!(*waited, claim_wait);
        }
        other => panic!("expected a held name, got {other}"),
    }
    let text = error.to_string();
    assert!(text.contains(&name) && text.contains("held by another process"), "{text}");
    // Who holds it went to the log once, not at every attempt.
    let logged = log::capture::containing(&name);
    let about_holder = logged.iter().filter(|line| line.contains("is held by another process"));
    assert_eq!(about_holder.count(), 1, "{logged:?}");

    // The other process lets go: the name is claimed at the next attempt.
    let releasing = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        drop(holder);
    });
    let ctx = context(Limits::default());
    let begun = Instant::now();
    assert!(claim(&name, &ctx).is_ok());
    assert!(begun.elapsed() < Limits::default().claim_wait);
    releasing.join().unwrap();
}

#[test]
fn a_claim_ends_at_once_when_the_service_is_told_to_stop() {
    let name = test_pipe_name("claim-stop");
    let _holder = try_first_instance(&name).unwrap();
    let ctx = context(Limits::default());
    ctx.stop.request();
    let begun = Instant::now();
    assert!(matches!(claim(&name, &ctx), Err(ClaimError::Stopped)));
    assert!(begun.elapsed() < Duration::from_secs(5));
    // A holder whose one instance is taken, and a name nobody holds: both
    // are said plainly, and neither makes the lookup wait.
    let busy = describe_holder(&name);
    assert!(busy.contains("could not be asked"), "{busy}");
    let free = describe_holder(&test_pipe_name("claim-nobody"));
    assert!(free.contains("could not be asked"), "{free}");
}

/// A client can connect to an instance from the moment it exists, and be
/// gone again before the server waits for a client on it. Windows then
/// refuses the wait with "the pipe is being closed"; the instance has to be
/// disconnected before it can take the next client.
#[test]
fn a_client_that_came_and_went_leaves_the_instance_fit_for_the_next_one() {
    let name = test_pipe_name("came-and-went-pipe");
    let pipe = lone_pipe(&name, &Descriptor::for_pipe().unwrap());
    drop(open_client(&name));
    let refused = pipe.connect(&mut || {}).expect_err("nobody is connected any more");
    assert_eq!(refused.code(), ERROR_NO_DATA.to_hresult(), "{refused}");

    pipe.recycle();
    let next = {
        let name = name.clone();
        thread::spawn(move || {
            let mut client = open_client(&name);
            gt_ipc::write_frame(&mut client, "{\"from\":\"the next client\"}").unwrap();
            client
        })
    };
    assert!(pipe.connect(&mut || {}).unwrap());
    assert_eq!(gt_ipc::read_frame(&mut &pipe).unwrap(), "{\"from\":\"the next client\"}");
    drop(next.join().unwrap());
}

#[test]
fn a_client_that_hangs_up_before_the_server_looks_is_not_a_failure() {
    let name = test_pipe_name("came-and-went");
    let ctx = Arc::new(context(Limits::default()));
    ctx.slot.install(engine(None));
    let ticks = Arc::new(AtomicU32::new(0));
    let came_and_went = Arc::new(AtomicBool::new(false));
    let server = {
        let (name, ctx) = (name.clone(), Arc::clone(&ctx));
        let (ticks, came_and_went) = (Arc::clone(&ticks), Arc::clone(&came_and_went));
        thread::spawn(move || {
            let listener = match claim(&name, &ctx) {
                Ok(listener) => listener,
                Err(error) => panic!("could not claim {name}: {error}"),
            };
            // The first instance listens from the moment it exists. A
            // client connects to it and is gone again before the accept
            // loop has begun.
            drop(open_client(&name));
            came_and_went.store(true, Ordering::SeqCst);
            listener.run(&ctx, &mut || {
                ticks.fetch_add(1, Ordering::SeqCst);
            })
        })
    };
    wait_for("a client to have come and gone", || came_and_went.load(Ordering::SeqCst));
    // The same instance listens again, and the next client is served.
    let mut client = Client { pipe: open_client(&name), next_id: 1 };
    client.ok::<m::Hello>(hello_params());
    assert_name_is_held(&name);
    // The loop's tick ran for the client that left and for the one that
    // stayed, not only while the loop waited.
    assert!(ticks.load(Ordering::SeqCst) >= 2);
    drop(client);
    ctx.stop.request();
    server.join().unwrap().unwrap();
    assert!(ctx.sessions.wait_until_empty(Duration::from_secs(5)));
    if let Some(engine) = ctx.slot.take() {
        assert!(engine.shutdown_within(Duration::from_secs(5)));
    }
    // Nothing failed, so nothing was logged as a failure.
    let failures = log::capture::containing(&format!("waiting for a client on {name} failed"));
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn every_session_leaves_when_told_to_and_new_clients_are_served() {
    let server = Server::start("leave", Some(engine(None)), live_identify());
    let mut idle = server.connect();
    idle.ok::<m::Hello>(hello_params());
    let mut subscribed = server.connect();
    subscribed.ok::<m::Subscribe>(json!({}));
    assert_eq!(server.ctx.sessions.live(), 2);

    // What the supervisor does when a better discovery replaced the engine.
    server.ctx.sessions.disconnect_all();
    wait_for("both sessions to leave", || server.ctx.sessions.live() == 0);
    assert!(gt_ipc::read_frame(&mut idle.pipe).is_err());
    // Events that were already on their way may still arrive; then the end.
    let deadline = Instant::now() + Duration::from_secs(5);
    while gt_ipc::read_frame(&mut subscribed.pipe).is_ok() {
        assert!(Instant::now() < deadline, "the subscribed client was not disconnected");
    }

    // Clients that connect afterwards belong to the new epoch and stay.
    let mut next = server.connect();
    next.ok::<m::Hello>(hello_params());
    thread::sleep(Duration::from_millis(u64::from(POLL_MS) * 2));
    next.ok::<m::GetSystem>(json!({}));
    drop((idle, subscribed, next));
    server.stop();
}

#[test]
fn a_request_answered_with_an_error_is_still_delivered_before_the_connection_closes() {
    // An oversize frame cannot be recovered from: the server answers and
    // closes. The answer must reach a client that reads it straight away.
    let server = Server::start("linger", Some(engine(None)), live_identify());
    let mut client = server.connect();
    let too_long = u32::try_from(gt_ipc::MAX_FRAME_LEN + 1).unwrap();
    client.pipe.write_all(&too_long.to_le_bytes()).unwrap();
    let text = gt_ipc::read_frame(&mut client.pipe).expect("the error response");
    let response: Response = serde_json::from_str(&text).unwrap();
    assert_eq!(response.outcome.unwrap_err().code, ErrorCode::TooLarge);
    assert!(gt_ipc::read_frame(&mut client.pipe).is_err());
    drop(client);
    server.stop();
}
