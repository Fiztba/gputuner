//! The pace of fresh hardware reads for clients that hold only `read`: the
//! decision, the accounts it counts, and what a client sees of it. Every
//! test uses a pipe name of its own, never the real one; the accounts are
//! made up by the test's own identification.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use gt_ipc::methods as m;
use gt_ipc::{ErrorCode, Method, Request};
use serde_json::json;

use super::pace::{decide, log_line, reads_afresh, refusal, Turn};
use super::wire_tests::{engine, Server};
use super::*;
use crate::testing::{administrator, standard_user};

const ONE: &str = "S-1-5-21-10-20-30-1201";
const OTHER: &str = "S-1-5-21-10-20-30-1202";

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn limits(at_once: u32, every: Duration, wait: Duration) -> Limits {
    Limits {
        fresh_reads_at_once: at_once,
        fresh_read_every: every,
        fresh_read_wait: wait,
        ..Limits::default()
    }
}

#[test]
fn the_contracts_numbers_are_the_defaults() {
    let limits = Limits::default();
    assert_eq!(limits.fresh_reads_at_once, 30);
    assert_eq!(limits.fresh_read_every, ms(100));
    assert_eq!(limits.fresh_read_wait, Duration::from_secs(2));
    // A read that waits its longest is still answered well inside the five
    // seconds both clients give a call.
    assert!(limits.fresh_read_wait + Duration::from_secs(1) < Duration::from_secs(5));
}

#[test]
fn thirty_reads_pass_at_once_and_each_one_after_waits_its_turn() {
    let limits = Limits::default();
    let now = Instant::now();
    let mut busy_until = None;
    for read in 1..=30 {
        let (turn, next) = decide(busy_until, now, &limits);
        assert_eq!(turn, Turn::Now, "read {read}");
        busy_until = next;
    }
    // The clients of the account ask on at the same instant (four sessions
    // can): each waits one step longer than the one before.
    for step in 1..=4u64 {
        let (turn, next) = decide(busy_until, now, &limits);
        assert_eq!(turn, Turn::After(ms(100 * step)));
        busy_until = next;
    }
    // One step later one more read is due at once... and only one.
    let later = now + ms(500);
    let (turn, next) = decide(busy_until, later, &limits);
    assert_eq!(turn, Turn::Now);
    assert_eq!(decide(next, later, &limits).0, Turn::After(ms(100)));
    // After a pause as long as everything that was asked, the account
    // starts afresh: thirty at once again.
    let rested = now + ms(100 * 40);
    let mut busy_until = next;
    for read in 1..=30 {
        let (turn, next) = decide(busy_until, rested, &limits);
        assert_eq!(turn, Turn::Now, "read {read} after the pause");
        busy_until = next;
    }
    assert_eq!(decide(busy_until, rested, &limits).0, Turn::After(ms(100)));
}

#[test]
fn a_steady_reader_at_the_pace_never_waits_and_one_twice_as_fast_is_slowed_to_it() {
    let limits = limits(3, ms(100), Duration::from_secs(2));
    let start = Instant::now();
    // One read every 100 ms, for ever: always at once.
    let mut busy_until = None;
    for n in 0..200u32 {
        let (turn, next) = decide(busy_until, start + ms(100) * n, &limits);
        assert_eq!(turn, Turn::Now, "read {n}");
        busy_until = next;
    }
    // A client that asks again the moment it is answered is answered once
    // every 100 ms once its three are spent, however long it goes on.
    let (mut now, mut busy_until, mut waited) = (start, None, Duration::ZERO);
    for _ in 0..103 {
        let (turn, next) = decide(busy_until, now, &limits);
        busy_until = next;
        if let Turn::After(wait) = turn {
            assert_eq!(wait, ms(100));
            now += wait;
            waited += wait;
        } else {
            assert_eq!(turn, Turn::Now);
        }
    }
    assert_eq!(waited, ms(100) * 100);
}

#[test]
fn a_read_that_would_wait_too_long_is_refused_and_counts_for_nothing() {
    // Connections that ask and leave without waiting run the account ahead.
    let limits = limits(1, ms(500), ms(1_000));
    let now = Instant::now();
    let (first, busy_until) = decide(None, now, &limits);
    let (second, busy_until) = decide(busy_until, now, &limits);
    let (third, busy_until) = decide(busy_until, now, &limits);
    assert_eq!((first, second, third), (Turn::Now, Turn::After(ms(500)), Turn::After(ms(1_000))));
    // The fourth would wait 1.5 s, more than a session may: refused, and
    // the account is no further ahead for it, however often it is tried.
    for _ in 0..100 {
        assert_eq!(decide(busy_until, now, &limits), (Turn::Refused, busy_until));
    }
    // Half a second on, there is room for one more wait of a second.
    assert_eq!(decide(busy_until, now + ms(500), &limits).0, Turn::After(ms(1_000)));
}

#[test]
fn each_account_has_its_own_pace_and_unknown_accounts_share_one() {
    let limits = limits(2, ms(100), Duration::from_secs(2));
    let sessions = Sessions::new();
    let now = Instant::now();
    assert_eq!(sessions.fresh_read(Some(ONE), now, &limits), Turn::Now);
    assert_eq!(sessions.fresh_read(Some(ONE), now, &limits), Turn::Now);
    assert_eq!(sessions.fresh_read(Some(ONE), now, &limits), Turn::After(ms(100)));
    // Another account is not held up by it.
    assert_eq!(sessions.fresh_read(Some(OTHER), now, &limits), Turn::Now);
    // Clients whose account is not known are one account together.
    assert_eq!(sessions.fresh_read(None, now, &limits), Turn::Now);
    assert_eq!(sessions.fresh_read(None, now, &limits), Turn::Now);
    assert_eq!(sessions.fresh_read(None, now, &limits), Turn::After(ms(100)));
    assert_eq!(sessions.paced_accounts(), 3);
    // An account that is no longer ahead of the clock is forgotten: the
    // list cannot grow with accounts that asked once.
    assert_eq!(sessions.fresh_read(Some(OTHER), now + ms(150), &limits), Turn::Now);
    assert_eq!(sessions.paced_accounts(), 3, "the other two are still ahead");
    assert_eq!(sessions.fresh_read(Some(OTHER), now + ms(10_000), &limits), Turn::Now);
    assert_eq!(sessions.paced_accounts(), 1);
}

#[test]
fn only_the_methods_that_ask_the_hardware_afresh_are_paced() {
    let afresh: Vec<&str> =
        Method::ALL.iter().filter(|method| reads_afresh(**method)).map(|m| m.name()).collect();
    assert_eq!(
        afresh,
        [
            "get_system",
            "get_report",
            "get_controls",
            "get_cpu_cap",
            "get_power_policies",
            "get_override",
            "plan_override",
        ]
    );
    // `get_budget` answers from memory, and is not paced. None of them
    // changes anything: each is open to a client that holds only `read`,
    // which is the only kind that is paced.
    assert!(!reads_afresh(Method::GetBudget));
    for method in Method::ALL.iter().filter(|method| reads_afresh(**method)) {
        assert_eq!(method.access(), gt_ipc::Access::Read, "{}", method.name());
    }
}

#[test]
fn the_sentences_say_the_pace() {
    let limits = Limits::default();
    assert_eq!(
        refusal(&limits),
        "clients of this account that may only read have asked the service for fresh readings of \
         the hardware faster than it gives them (one every 100 ms after the first 30); try again \
         in a few seconds"
    );
    assert_eq!(
        log_line(Method::GetOverride, ONE, Turn::After(ms(300)), &limits),
        format!(
            "a fresh read of the hardware (get_override) asked by {ONE} was answered 300 ms late: \
             the clients of one account that may only read get 30 such reads at once and one \
             every 100 ms after that"
        )
    );
    assert!(log_line(Method::GetSystem, ONE, Turn::Refused, &limits).contains("was answered `busy`:"));
}

#[test]
fn a_read_only_client_that_asks_too_fast_is_answered_late_and_never_refused() {
    let limits = limits(2, ms(150), Duration::from_secs(2));
    let server = Server::start_with("pace-late", Some(engine(None)), standard_user(ONE), limits);
    let mut client = server.connect();
    client.ok::<m::Hello>(json!({ "protocol_version": gt_ipc::PROTOCOL_VERSION }));
    // What is answered from memory is never paced, however often it is asked.
    for _ in 0..20 {
        client.ok::<m::GetSettings>(json!({}));
        client.ok::<m::GetTelemetry>(json!({}));
    }
    assert_eq!(server.ctx.sessions.paced_accounts(), 0);
    // Two fresh reads at once; the next three are each answered a step
    // later, and every one of them is answered.
    let started = Instant::now();
    for _ in 0..5 {
        client.ok::<m::GetSystem>(json!({}));
    }
    let took = started.elapsed();
    assert!(took >= ms(3 * 150 - 20), "five reads took only {took:?}");
    // A second connection of the same account shares the pace: its first
    // read waits too.
    let mut second = server.connect();
    let started = Instant::now();
    second.ok::<m::GetSystem>(json!({}));
    assert!(started.elapsed() >= ms(100), "took only {:?}", started.elapsed());
    drop((client, second));
    server.stop();
}

#[test]
fn a_client_that_may_change_the_tuning_is_not_paced() {
    let limits = limits(1, Duration::from_secs(30), ms(100));
    let server = Server::start_with("pace-admin", Some(engine(None)), administrator(ONE), limits);
    let mut client = server.connect();
    // With these limits a paced client's second read would be refused.
    for _ in 0..10 {
        client.ok::<m::GetSystem>(json!({}));
    }
    assert_eq!(server.ctx.sessions.paced_accounts(), 0);
    drop(client);
    server.stop();
}

#[test]
fn a_read_that_would_wait_too_long_is_answered_busy_and_the_session_goes_on() {
    let limits = limits(1, Duration::from_secs(30), ms(100));
    let server =
        Server::start_with("pace-busy", Some(engine(None)), standard_user(ONE), limits.clone());
    let mut client = server.connect();
    client.ok::<m::GetSystem>(json!({}));
    let error = client.refused(m::GetSystem::NAME, json!({}));
    assert_eq!(error.code, ErrorCode::Busy);
    assert_eq!(error.message, refusal(&limits));
    // An unknown GPU is not even looked up: the refusal comes first.
    let error = client.refused(m::GetControls::NAME, json!({ "gpu": "no-such-gpu" }));
    assert_eq!(error.code, ErrorCode::Busy);
    // The connection stays, and what is answered from memory is answered.
    client.ok::<m::GetSettings>(json!({}));
    // A method the client may not call is refused for that, not for the pace.
    let error = client.refused(m::SetAdapterRating::NAME, json!({ "rating_mw": 300_000 }));
    assert_eq!(error.code, ErrorCode::AccessDenied);
    drop(client);
    server.stop();
}

#[test]
fn a_session_that_waits_for_its_turn_does_not_hold_up_a_stop() {
    let limits = limits(1, Duration::from_secs(20), Duration::from_secs(60));
    let server = Server::start_with("pace-stop", Some(engine(None)), standard_user(ONE), limits);
    let mut client = server.connect();
    client.ok::<m::GetSystem>(json!({}));
    // The second read would be answered twenty seconds late.
    let request = Request::new(7, m::GetSystem::NAME, json!({}));
    gt_ipc::write_frame(&mut client.pipe, &serde_json::to_string(&request).unwrap()).unwrap();
    thread::sleep(ms(150));
    let stop = Arc::clone(&server.ctx.stop);
    let started = Instant::now();
    stop.request();
    // `join` asserts that the sessions have left within its own limit.
    server.join();
    assert!(started.elapsed() < Duration::from_secs(8), "the stop took {:?}", started.elapsed());
    drop(client);
}
