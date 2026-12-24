//! Tests of a tune over a real pipe, on a private pipe name per test: who
//! may run one, what each method answers, what a failure does to the tune,
//! the `test` event and the log's lines. The controls live in memory and no
//! load runs: the client says what a load would have.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use gt_core::validation::{LoadEnd, Side, TestOutcome, COMPARISON_ORDER};
use gt_core::{ControlId, ProfileState, TelemetrySample};
use gt_engine::testing::FakeControls;
use gt_engine::validation::Moment;
use gt_engine::SampleEvent;
use gt_ipc::methods as m;
use gt_ipc::ErrorCode;
use serde_json::{json, Value};

use super::tuning_power_tests::{line_about, Rig};
use super::tuning_tests::ADMIN_SID;
use super::wire_tests::Client;
use crate::applied::feed_test;
use crate::testing::{administrator, standard_user};

const MEM: ControlId = ControlId::MemClockOffset;

/// A server over the development laptop's controls with a memory clock
/// offset, and the seconds its tests are timed by.
fn laptop(tag: &str) -> (Rig, Arc<AtomicU64>) {
    let rig = Rig::over(tag, FakeControls::laptop_with_mem_clock(), administrator(ADMIN_SID));
    let seconds = Arc::new(AtomicU64::new(0));
    let read = Arc::clone(&seconds);
    rig.server.ctx.slot.get().unwrap().use_test_clock(Arc::new(move || Moment {
        awake_ms: read.load(Ordering::SeqCst) * 1000,
        slept_ms: 0,
    }));
    (rig, seconds)
}

fn start(rig: &Rig) -> Value {
    json!({ "gpu": rig.gpu, "kind": "stability", "load_version": "0.1.0" })
}

fn report(id: u64, checks: u64) -> Value {
    json!({ "id": id, "phase": "heavy", "checks": checks, "memory_bytes": 1024 })
}

fn end(id: u64, how: LoadEnd, detail: Option<&str>) -> Value {
    json!({ "id": id, "end": how, "detail": detail, "every_kind_checked": true, "checks": 700 })
}

/// A whole test's samples, all busy, and a report a second.
fn whole_test(rig: &Rig, seconds: &AtomicU64, client: &mut Client, id: u64) {
    let engine = rig.server.ctx.slot.get().unwrap();
    for second in 0..600 {
        seconds.fetch_add(1, Ordering::SeqCst);
        let sample = TelemetrySample { gpu_util_percent: Some(100), ..TelemetrySample::empty(0) };
        engine.test_sample(&SampleEvent::Gpu { gpu: rig.id(), sample });
        if second % 9 == 0 {
            assert!(!client.ok::<m::ReportTest>(report(id, second)).stop);
        }
    }
}

/// A profile that raises the memory clock, applied and kept.
fn fast(rig: &Rig, client: &mut Client) -> String {
    let draft = json!({ "profile": {
        "name": "Fast", "gpu": rig.gpu, "values": { "memory_clock_offset_khz": 150_000 },
        "automatic": { "mains": false, "battery": false },
    } });
    let id = client.ok::<m::PutProfile>(draft).profile.id;
    client.ok::<m::Apply>(json!({ "gpu": rig.gpu, "profile": id }));
    client.ok::<m::Keep>(rig.params());
    id
}

#[test]
fn a_tune_that_passes_may_be_marked_and_one_that_fails_is_put_back() {
    let (rig, seconds) = laptop("test-wire");
    let mut client = rig.server.connect();
    let profile = fast(&rig, &mut client);
    let begun = client.ok::<m::StartTest>(start(&rig));
    assert_eq!((begun.seconds, begun.pci.is_some()), (1200, true));
    assert_eq!(begun.state.run.as_ref().and_then(|run| run.profile.clone()), Some(profile.clone()));
    whole_test(&rig, &seconds, &mut client, begun.id);
    let ended = client.ok::<m::EndTest>(end(begun.id, LoadEnd::Clean, None));
    assert_eq!((ended.result.outcome, ended.result.figures.checks), (TestOutcome::Passed, 700));
    let mark = json!({ "profile": {
        "id": profile, "name": "Fast", "values": { "memory_clock_offset_khz": 150_000 },
        "automatic": { "mains": true, "battery": true },
    } });
    assert!(client.ok::<m::PutProfile>(mark).profile.automatic.any());

    // The same tune gives a wrong answer another time.
    rig.controls.forget_writes();
    let begun = client.ok::<m::StartTest>(start(&rig));
    client.ok::<m::ReportTest>(report(begun.id, 12));
    let ended = client.ok::<m::EndTest>(end(begun.id, LoadEnd::Wrong, Some("1 of 32 answers")));
    assert_eq!(ended.result.outcome, TestOutcome::Failed);
    assert_eq!(rig.controls.writes(), [(MEM, 0)]);
    let listed = client.ok::<m::ListProfiles>(json!({})).profiles;
    assert_eq!((listed[0].state, listed[0].automatic.any()), (ProfileState::Failed, false));
    let line = line_about(&profile, "FAILED");
    assert!(line.contains("1 of 32 answers") && line.contains("put back"), "{line}");
    drop(client);
    rig.finish();
}

#[test]
fn a_client_that_may_only_read_sees_a_test_and_runs_none() {
    let reader = standard_user("S-1-5-21-8-8-8-6601");
    let rig = Rig::over("test-reader", FakeControls::laptop_with_mem_clock(), reader);
    let mut client = rig.server.connect();
    for (method, params) in [
        (m::StartTest::NAME, start(&rig)),
        (m::ReportTest::NAME, report(1, 1)),
        (m::EndTest::NAME, end(1, LoadEnd::Clean, None)),
        (m::CancelTest::NAME, json!({})),
    ] {
        assert_eq!(client.refused(method, params).code, ErrorCode::AccessDenied, "{method}");
    }
    let state = client.ok::<m::GetTest>(json!({})).state;
    assert!(state.run.is_none() && state.results.is_empty());
    drop(client);
    rig.finish();
}

#[test]
fn a_test_is_cancelled_by_another_client_and_its_own_is_told() {
    let (rig, _) = laptop("test-cancel");
    let mut listener = rig.server.connect();
    listener.ok::<m::Subscribe>(json!({ "gpus": [] }));
    let mut client = rig.server.connect();
    let begun = client.ok::<m::StartTest>(start(&rig));
    let again = client.refused(m::StartTest::NAME, start(&rig));
    assert_eq!(again.code, ErrorCode::NotAvailable);
    let stranger = client.refused(m::ReportTest::NAME, report(begun.id + 7, 1));
    assert_eq!(stranger.code, ErrorCode::NotFound);
    let mut other = rig.server.connect();
    assert!(other.ok::<m::CancelTest>(json!({})).state.run.is_some_and(|run| run.stopping));
    assert!(client.ok::<m::ReportTest>(report(begun.id, 1)).stop);
    let ended = client.ok::<m::EndTest>(end(begun.id, LoadEnd::Stopped, None));
    assert_eq!(ended.result.outcome, TestOutcome::NotFinished);
    let none = other.refused(m::CancelTest::NAME, json!({}));
    assert_eq!((none.code, none.message.as_str()), (ErrorCode::NotAvailable, "no test is under way"));

    // The listener hears of each step, whatever GPUs it follows.
    let mut heard = Vec::new();
    while heard.last() != Some(&(false, false)) {
        let event = listener.event();
        if event.event == m::TEST_EVENT {
            let run = serde_json::from_value::<m::TestEvent>(event.data).unwrap().state.run;
            heard.push((run.is_some(), run.is_some_and(|run| run.stopping)));
        }
    }
    assert_eq!(heard, [(true, false), (true, true), (true, true), (false, false)]);
    drop((client, other, listener));
    rig.finish();
}

#[test]
fn the_watch_ends_a_test_nobody_reports_on() {
    let (rig, seconds) = laptop("test-silent");
    let mut client = rig.server.connect();
    let begun = client.ok::<m::StartTest>(start(&rig));
    let (engine, slot) = (rig.server.ctx.slot.get().unwrap(), &rig.server.ctx.slot);
    let (_send, samples) = std::sync::mpsc::channel();
    for second in 1..=9 {
        seconds.store(second, Ordering::SeqCst);
        feed_test(&engine, slot, &samples);
    }
    assert!(engine.test_under_way());
    seconds.store(10, Ordering::SeqCst);
    feed_test(&engine, slot, &samples);
    assert!(!engine.test_under_way());
    let late = client.ok::<m::ReportTest>(report(begun.id, 5));
    assert!(late.stop, "its client learns that it has ended");
    let line = rig.line("not finished");
    assert!(line.contains("was not heard of any more after 10 s"), "{line}");
    drop(client);
    rig.finish();
}

#[test]
fn a_comparison_switches_the_tune_off_and_on_and_keeps_what_it_measured() {
    let (rig, seconds) = laptop("test-compare");
    let mut client = rig.server.connect();
    let compare = |rig: &Rig| json!({ "gpu": rig.gpu, "kind": "comparison", "load_version": "0.1.0" });
    let nothing = client.refused(m::StartTest::NAME, compare(&rig));
    assert_eq!(nothing.code, ErrorCode::NotAvailable);
    assert!(nothing.message.contains("nothing is applied"), "{}", nothing.message);

    let profile = fast(&rig, &mut client);
    let test = client.ok::<m::StartTest>(compare(&rig));
    let engine = rig.server.ctx.slot.get().unwrap();
    seconds.fetch_add(60, Ordering::SeqCst);
    let offset = |rig: &Rig| rig.controls.get(MEM).unwrap().current();
    let mut pieces = Vec::new();
    for (piece, side) in (1..).zip(COMPARISON_ORDER) {
        let asked = json!({ "id": test.id, "piece": piece, "side": side });
        assert!(!client.ok::<m::SwitchTest>(asked).stop);
        assert_eq!(offset(&rig), Some(if side == Side::Own { 0 } else { 150_000 }));
        for second in 0..18 {
            seconds.fetch_add(1, Ordering::SeqCst);
            if second % 9 == 0 {
                let report = json!({ "id": test.id, "phase": "full", "checks": 1, "memory_bytes": null });
                assert!(!client.ok::<m::ReportTest>(report).stop);
            }
            let sample = TelemetrySample { gpu_util_percent: Some(100), ..TelemetrySample::empty(0) };
            engine.test_sample(&SampleEvent::Gpu { gpu: rig.id(), sample });
        }
        let memory = if side == Side::Own { 1_000 } else { 1_030 };
        pieces.push(json!({ "side": side, "full": 700, "narrow": 170, "memory": memory }));
    }
    let mut ended = end(test.id, LoadEnd::Clean, None);
    ended["measured"] = json!({ "warm_up_ms": 60_000, "settled": true, "pieces": pieces });
    let result = client.ok::<m::EndTest>(ended).result;
    assert_eq!(result.outcome, TestOutcome::Measured, "{}", result.detail);
    let found = result.comparison.clone().unwrap();
    assert_eq!(found.memory.in_words().as_deref(), Some("3.0 % faster"));
    assert_eq!((found.full.in_words(), offset(&rig)), (None, Some(150_000)));
    let kept = client.ok::<m::ListProfiles>(json!({})).profiles;
    let of = kept.iter().find(|kept| kept.id == profile).unwrap();
    assert_eq!((of.state, &of.tests.comparison), (ProfileState::Kept, &Some(result)));
    let line = rig.line("compared on GPU");
    assert!(line.contains("no difference to the GPU's own settings"), "{line}");
    drop(client);
    rig.finish();
}
