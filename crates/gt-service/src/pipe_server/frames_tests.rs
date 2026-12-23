//! `get_frames` over a real pipe, on a private pipe name per test. The
//! presents are made by hand; nothing is traced.

use std::sync::atomic::Ordering;
use std::time::Duration;

use gt_ipc::methods as m;
use gt_ipc::ErrorCode;
use serde_json::json;

use super::wire_tests::{engine, Server};
use crate::testing::{standard_user, wait_for};

/// Somebody who holds `read` and nothing more.
const READER: &str = "S-1-5-21-1-2-3-1004";

#[test]
fn a_client_that_may_only_read_gets_the_frames_of_a_program_of_its_session() {
    let server = Server::start("frames", Some(engine(None)), standard_user(READER));
    let mut client = server.connect();
    // This test's own process stands in for a game: it runs in the
    // client's session, whichever that is.
    let me = std::process::id();
    let nothing = client.ok::<m::GetFrames>(json!({ "pid": me }));
    assert_eq!(nothing, m::GetFramesResult::default());
    wait_for("the trace", || server.hand.runs());
    server.hand.present(me, 0, 7_000, 5);
    let first = client.ok::<m::GetFrames>(json!({ "pid": me }));
    assert_eq!((first.next, first.frames_us.as_slice()), (5, &[7_000; 4][..]));
    server.hand.present(me, 35_000, 7_000, 2);
    let more = client.ok::<m::GetFrames>(json!({ "pid": me, "series": first.series, "after": 5 }));
    assert_eq!((more.next, more.frames_us.as_slice()), (7, &[7_000; 2][..]));

    // The trace ends when the client has gone, and with the service.
    drop(client);
    wait_for("the trace to end", || !server.hand.runs());
    let ctx = std::sync::Arc::clone(&server.ctx);
    server.stop();
    ctx.frames.stop(Duration::from_secs(5));
}

#[test]
fn a_program_of_another_session_is_nobodys_business() {
    let server = Server::start("frames-other", Some(engine(None)), standard_user(READER));
    let mut client = server.connect();
    // Windows' own System process runs in session 0, never in a user's; and
    // no process has an id that is not a multiple of four. Both are answered
    // alike, so that the answer says nothing about other sessions.
    let mut refusals = Vec::new();
    for pid in [4u32, 0xffff_fff3] {
        if gt_platform::process::session_of(pid).is_some()
            && gt_platform::process::session_of(pid)
                == gt_platform::process::session_of(std::process::id())
        {
            continue; // The tests themselves run in session 0.
        }
        let error = client.refused("get_frames", json!({ "pid": pid }));
        assert_eq!(error.code, ErrorCode::NotFound, "{}", error.message);
        refusals.push(error.message.replace(&pid.to_string(), "N"));
    }
    assert!(refusals.windows(2).all(|pair| pair[0] == pair[1]), "{refusals:?}");
    assert_eq!(client.refused("get_frames", json!({})).code, ErrorCode::InvalidParams);
    assert_eq!(server.hand.started.load(Ordering::SeqCst), 0, "nothing was measured for them");
    server.stop();
}

#[test]
fn a_trace_windows_refuses_is_answered_with_the_reason() {
    let server = Server::start("frames-refused", Some(engine(None)), standard_user(READER));
    *server.hand.refuse.lock().unwrap() = Some("no trace today".into());
    let mut client = server.connect();
    let me = std::process::id();
    let _ = client.ok::<m::GetFrames>(json!({ "pid": me }));
    wait_for("the reason", || {
        *server.hand.refuse.lock().unwrap() = Some("no trace today".into());
        server.ctx.frames.ask(0, me, 0, 0).is_err()
    });
    let error = client.refused("get_frames", json!({ "pid": me }));
    assert_eq!((error.code, error.message.as_str()), (ErrorCode::NotAvailable, "no trace today"));
    server.stop();
}
