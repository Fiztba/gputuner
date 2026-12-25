//! How the client slots are shared: the limit per account, the slots kept
//! for clients that may change the tuning, the idle limit that counts whole
//! requests only, and turning a client away without holding up the accept
//! loop. Every test uses a pipe name of its own, never the real one; the
//! accounts are made up by the test's own identification.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use gt_ipc::methods as m;
use gt_ipc::{ErrorCode, Request};
use serde_json::json;

use super::fairness::{decide, Admitted, Refusal};
use super::pipe::Pipe;
use super::wire_tests::{engine, Client, Server};
use super::*;
use crate::testing::{administrator, open_client, standard_user, wait_for};

fn hello_params() -> serde_json::Value {
    json!({ "protocol_version": gt_ipc::PROTOCOL_VERSION })
}

/// An identification that says, connection after connection, who each
/// client is: the first identified client is `clients[0]`, and so on.
fn in_turn(clients: Vec<Arc<Identify>>) -> Arc<Identify> {
    let queue = Mutex::new(VecDeque::from(clients));
    Arc::new(move |pipe: &Pipe| {
        let next = queue.lock().unwrap().pop_front().expect("a client the test did not expect");
        next(pipe)
    })
}

/// A client that connects and is served `hello`.
fn greeted(server: &Server) -> Client {
    let mut client = server.connect();
    client.ok::<m::Hello>(hello_params());
    client
}

/// Panics unless `client` is closed: nothing more is answered on it.
fn assert_closed(client: &mut Client) {
    let again = serde_json::to_string(&Request::new(99, m::Hello::NAME, hello_params())).unwrap();
    let _ = gt_ipc::write_frame(&mut client.pipe, &again);
    assert!(gt_ipc::read_frame(&mut client.pipe).is_err(), "the connection stayed open");
}

#[test]
fn the_contracts_numbers_are_the_defaults() {
    let limits = Limits::default();
    assert_eq!((limits.max_clients, limits.per_account, limits.read_clients), (16, 6, 12));
    assert_eq!((MAX_CLIENTS, PER_ACCOUNT, READ_CLIENTS), (16, 6, 12));
    assert_eq!(limits.turn_away, Duration::from_millis(500));
    assert!(limits.turn_away < limits.first_request && limits.turn_away < limits.linger);
}

#[test]
fn the_decision_counts_each_account_and_the_clients_that_only_read() {
    let limits = Limits { per_account: 2, read_clients: 3, max_clients: 5, ..Limits::default() };
    let sessions = Arc::new(Sessions::new());
    let a1 = sessions.admit(Some("S-1-5-21-1"), true, &limits).unwrap();
    let _a2 = sessions.admit(Some("S-1-5-21-1"), true, &limits).unwrap();
    // A third of the same account, whatever its level.
    for read_only in [true, false] {
        let refused = sessions.admit(Some("S-1-5-21-1"), read_only, &limits).unwrap_err();
        assert_eq!(refused, Refusal::Account { known: true, most: 2 });
    }
    // Clients whose account is not known count as one account.
    let _u1 = sessions.admit(None, true, &limits).unwrap();
    let refused = sessions.admit(Some("S-1-5-21-2"), true, &limits).unwrap_err();
    assert_eq!(refused, Refusal::ReadSlots { read: 3, total: 5 });
    // A client that may change the tuning still gets in.
    let _admin = sessions.admit(Some("S-1-5-21-3"), false, &limits).unwrap();
    let _u2 = sessions.admit(None, false, &limits).unwrap();
    assert_eq!(
        sessions.admit(None, false, &limits).unwrap_err(),
        Refusal::Account { known: false, most: 2 }
    );
    assert_eq!(sessions.admitted(), (5, 3));
    // A session that leaves gives its place back at once.
    drop(a1);
    assert_eq!(sessions.admitted(), (4, 2));
    assert!(sessions.admit(Some("S-1-5-21-2"), true, &limits).is_ok());
    assert!(decide(&Admitted::default(), None, true, &limits).is_ok());
}

#[test]
fn the_refusals_say_why_in_a_sentence() {
    assert_eq!(
        Refusal::Account { known: true, most: 4 }.message(),
        "this account already has 4 connections open to the service, the most one account may \
         have at a time; close one of them and try again"
    );
    assert_eq!(
        Refusal::Account { known: false, most: 4 }.message(),
        "clients whose account the service cannot read already have 4 connections open to it, \
         the most they may have together; try again shortly"
    );
    assert_eq!(
        Refusal::ReadSlots { read: 12, total: 16 }.message(),
        "12 of the service's 16 client slots are taken by clients that may only read, and the \
         rest are kept for clients that may change the tuning; try again shortly"
    );
}

#[test]
fn a_seventh_session_of_one_account_is_refused_while_another_account_still_connects() {
    const ONE: &str = "S-1-5-21-10-20-30-1101";
    const OTHER: &str = "S-1-5-21-10-20-30-1102";
    let mut turns: Vec<Arc<Identify>> = (0..7).map(|_| standard_user(ONE)).collect();
    turns.push(standard_user(OTHER));
    let server = Server::start("fair-account", Some(engine(None)), in_turn(turns));
    let mut six: Vec<Client> = (0..6).map(|_| greeted(&server)).collect();

    let mut seventh = server.connect();
    let error = seventh.refused(m::GetSystem::NAME, json!({}));
    assert_eq!(error.code, ErrorCode::Busy);
    assert_eq!(error.message, Refusal::Account { known: true, most: 6 }.message());
    assert!(error.message.contains("already has 6 connections open"), "{}", error.message);
    assert_closed(&mut seventh);
    drop(seventh);
    // It gave its slot back.
    wait_for("the refused session to end", || server.ctx.sessions.live() == 6);
    let logged = crate::log::capture::containing(&format!("a connection of {ONE} was answered `busy`"));
    assert_eq!(logged.len(), 1, "{logged:?}");

    // Another account is served, and so are the six.
    let mut other = greeted(&server);
    other.ok::<m::GetSystem>(json!({}));
    for client in &mut six {
        client.ok::<m::GetSettings>(json!({}));
    }
    assert_eq!(server.ctx.sessions.admitted(), (7, 7));
    drop((six, other));
    wait_for("every session to end", || server.ctx.sessions.admitted() == (0, 0));
    server.stop();
}

#[test]
fn a_thirteenth_read_session_is_refused_while_a_tune_client_still_gets_in() {
    let accounts: Vec<String> = (0..13).map(|i| format!("S-1-5-21-10-20-30-12{i:02}")).collect();
    let mut turns: Vec<Arc<Identify>> = accounts.iter().map(|sid| standard_user(sid)).collect();
    turns.push(administrator("S-1-5-21-10-20-30-500"));
    let server = Server::start("fair-read", Some(engine(None)), in_turn(turns));
    let mut twelve: Vec<Client> = (0..12).map(|_| greeted(&server)).collect();

    let mut thirteenth = server.connect();
    let error = thirteenth.refused(m::Hello::NAME, hello_params());
    assert_eq!(error.code, ErrorCode::Busy);
    assert_eq!(error.message, Refusal::ReadSlots { read: 12, total: 16 }.message());
    assert_closed(&mut thirteenth);
    drop(thirteenth);
    wait_for("the refused session to end", || server.ctx.sessions.live() == 12);

    // An administrator, who holds `tune`, gets one of the slots kept.
    let mut admin = greeted(&server);
    admin.ok::<m::GetSystem>(json!({}));
    assert_eq!(server.ctx.sessions.admitted(), (13, 12));
    for client in &mut twelve {
        client.ok::<m::GetSettings>(json!({}));
    }
    drop((twelve, admin));
    server.stop();
}

#[test]
fn a_session_that_sends_one_byte_at_a_time_and_never_a_whole_request_is_dropped_at_the_idle_limit() {
    let idle = Duration::from_millis(600);
    let limits = Limits { idle, ..Limits::default() };
    let server = Server::start_with("fair-dribble", Some(engine(None)), live_identify(), limits);
    let mut dribbler = greeted(&server);
    let begun = Instant::now();
    // A frame of 200 bytes, sent a byte at a time, far more slowly than the
    // idle limit allows for the whole of it.
    let mut bytes = 200u32.to_le_bytes().to_vec();
    bytes.extend(std::iter::repeat_n(b' ', 200));
    let mut dropped_after = None;
    for byte in bytes {
        if dribbler.pipe.write_all(&[byte]).is_err() {
            dropped_after = Some(begun.elapsed());
            break;
        }
        assert!(begun.elapsed() < Duration::from_secs(5), "the dribbling client was kept");
        thread::sleep(Duration::from_millis(50));
    }
    let dropped_after = dropped_after.expect("the dribbling client was kept");
    assert!(dropped_after >= idle, "dropped after {dropped_after:?}, before the idle limit");
    assert!(dropped_after < idle * 3, "dropped only after {dropped_after:?}");
    wait_for("the session to end", || server.ctx.sessions.live() == 0);
    drop(dribbler);
    server.stop();
}

#[test]
fn a_session_that_keeps_sending_whole_requests_or_holds_a_subscription_stays() {
    let idle = Duration::from_millis(400);
    let limits = Limits { idle, ..Limits::default() };
    let server = Server::start_with("fair-stays", Some(engine(None)), live_identify(), limits);
    let mut subscribed = server.connect();
    subscribed.ok::<m::Subscribe>(json!({}));
    let mut talker = greeted(&server);
    let begun = Instant::now();
    while begun.elapsed() < idle * 3 {
        thread::sleep(idle / 4);
        talker.ok::<m::Hello>(hello_params());
    }
    // Silent for three idle limits, and still served.
    subscribed.ok::<m::Hello>(hello_params());
    assert_eq!(server.ctx.sessions.live(), 2);
    drop((subscribed, talker));
    server.stop();
}

#[test]
fn with_every_slot_taken_the_accept_loop_turns_the_next_client_away_promptly() {
    let limits = Limits { max_clients: 2, ..Limits::default() };
    let server = Server::start_with("fair-turn-away", Some(engine(None)), live_identify(), limits);
    let both = (greeted(&server), greeted(&server));
    assert_eq!(server.ctx.sessions.live(), 2);

    // Two clients that would each have held the loop for seconds: one that
    // never sends anything, and one that sends its request and then never
    // reads its answer nor hangs up.
    let begun = Instant::now();
    let silent = open_client(&server.name);
    let mut sender = server.connect();
    let request = serde_json::to_string(&Request::new(1, m::Hello::NAME, hello_params())).unwrap();
    gt_ipc::write_frame(&mut sender.pipe, &request).unwrap();
    // A client that behaves is told `busy` soon after.
    let mut polite = server.connect();
    let error = polite.refused(m::GetSystem::NAME, json!({}));
    assert_eq!((error.code, error.message.as_str()), (ErrorCode::Busy, BUSY_MESSAGE));
    let took = begun.elapsed();
    let most = limits.turn_away * 4;
    assert!(took < most, "turning three clients away took {took:?}");
    assert!(took < limits.first_request, "a turn-away waited as long as a session would");

    // The two sessions were not disturbed, and nobody else took a place.
    let (mut first, mut second) = both;
    first.ok::<m::GetSettings>(json!({}));
    second.ok::<m::GetSettings>(json!({}));
    assert_eq!(server.ctx.sessions.live(), 2);
    drop((silent, sender, polite, first, second));
    server.stop();
}
