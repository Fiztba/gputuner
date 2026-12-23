//! The auto-tuner's search over a real pipe, on a private pipe name per
//! test: who may run one, what each method answers, the `search` event, the
//! log's lines, and the look the service gives it. The curve lives in memory
//! and no load runs: the client says what a load would have.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use gt_core::search::{SearchFault, SearchOutcome, SearchStage, SearchStep};
use gt_core::validation::{LoadEnd, TestKind};
use gt_core::TelemetrySample;
use gt_engine::testing::{FakeControls, FakeCurve};
use gt_engine::validation::Moment;
use gt_engine::SampleEvent;
use gt_ipc::methods as m;
use gt_ipc::ErrorCode;
use serde_json::{json, Value};

use super::tuning_power_tests::line_about;
use super::tuning_tests::ADMIN_SID;
use super::wire_tests::{Client, Server};
use super::Identify;
use crate::applied::feed_test;
use crate::testing::{administrator, curve_engine, standard_user, temp_dir, unique_gpu};

struct Rig {
    dir: PathBuf,
    gpu: String,
    curve: FakeCurve,
    seconds: Arc<AtomicU64>,
    server: Server,
}

impl Rig {
    fn new(tag: &str, who: Arc<Identify>) -> Self {
        let (dir, gpu, curve) = (temp_dir(tag), unique_gpu(tag), FakeCurve::laptop());
        let engine = curve_engine(&dir, &gpu, &FakeControls::laptop(), &curve);
        let seconds = Arc::new(AtomicU64::new(0));
        let read = Arc::clone(&seconds);
        engine.use_test_clock(Arc::new(move || Moment {
            awake_ms: read.load(Ordering::SeqCst) * 1000,
            slept_ms: 0,
        }));
        Self { server: Server::start(tag, Some(engine), who), dir, gpu, curve, seconds }
    }

    fn start(&self) -> Value {
        json!({ "gpu": self.gpu, "goal": "faster", "load_version": "0.1.0" })
    }

    fn middle_khz(&self) -> i32 {
        self.curve.offsets().points()[60].offset_khz
    }

    /// `seconds` of a load's work under the test `id`.
    fn works(&self, client: &mut Client, id: u64, seconds: u64) {
        let engine = self.server.ctx.slot.get().unwrap();
        for second in 0..seconds {
            self.seconds.fetch_add(1, Ordering::SeqCst);
            let sample = TelemetrySample {
                gpu_util_percent: Some(100),
                core_clock_khz: Some(1_800_000),
                ..TelemetrySample::empty(0)
            };
            let gpu = gt_core::GpuId::new(self.gpu.as_str());
            engine.test_sample(&SampleEvent::Gpu { gpu, sample });
            if second % 9 == 0 {
                let report = json!({ "id": id, "phase": "heavy", "checks": second, "memory_bytes": 1 });
                assert!(!client.ok::<m::ReportTest>(report).stop);
            }
        }
    }

    fn finish(self) {
        self.server.stop();
        std::fs::remove_dir_all(&self.dir).unwrap();
    }
}

fn end(id: u64, how: LoadEnd) -> Value {
    json!({ "id": id, "end": how, "detail": null, "every_kind_checked": true, "checks": 700 })
}

fn test_of(step: &SearchStep) -> (u64, TestKind) {
    let SearchStep::Test { id, kind, .. } = step else { panic!("a test, not {step:?}") };
    (*id, *kind)
}

#[test]
fn a_search_goes_up_step_by_step_and_a_failure_does_not_put_back() {
    let rig = Rig::new("search-wire", administrator(ADMIN_SID));
    let mut listener = rig.server.connect();
    listener.ok::<m::Subscribe>(json!({ "gpus": [] }));
    let mut client = rig.server.connect();
    let begun = client.ok::<m::StartSearch>(rig.start());
    assert!(begun.pci.is_some());
    let next = json!({ "id": begun.id });
    // At its own curve, and then the first value up.
    let first = client.ok::<m::NextSearchStep>(next.clone());
    let (test, kind) = test_of(&first.step);
    assert_eq!((kind, rig.middle_khz()), (TestKind::Check, 0));
    let early = client.refused(m::NextSearchStep::NAME, next.clone());
    assert_eq!(early.code, ErrorCode::NotAvailable);
    rig.works(&mut client, test, 540);
    client.ok::<m::EndTest>(end(test, LoadEnd::Clean));
    let second = client.ok::<m::NextSearchStep>(next.clone());
    assert_eq!(rig.middle_khz(), 30_000);
    let refused = client.refused(m::Apply::NAME, json!({ "gpu": rig.gpu, "values": {} }));
    assert_eq!(refused.code, ErrorCode::NotAvailable, "{}", refused.message);
    // A wrong answer: nothing is left to try below +30 MHz.
    let (test, _) = test_of(&second.step);
    client.ok::<m::ReportTest>(json!({ "id": test, "phase": "bursts", "checks": 5, "memory_bytes": 1 }));
    client.ok::<m::EndTest>(end(test, LoadEnd::Wrong));
    let last = client.ok::<m::NextSearchStep>(next);
    let SearchStep::Done { result } = last.step else { panic!("it is over") };
    assert_eq!((result.outcome, result.failures.len()), (SearchOutcome::Nothing, 1));
    assert_eq!(result.failures[0].fault, SearchFault::Wrong);
    assert_eq!(last.state.last, Some(result));
    assert_eq!(rig.middle_khz(), 0);
    let line = line_about(&rig.gpu, "search: nothing found");
    assert!(line.contains("+30 MHz failed"), "{line}");
    // Who follows hears of every stage.
    let mut heard = Vec::new();
    while heard.last() != Some(&None) {
        let event = listener.event();
        if event.event == m::SEARCH_EVENT {
            let run = serde_json::from_value::<m::SearchEvent>(event.data).unwrap().state.run;
            let stage = run.map(|run| run.stage);
            if heard.last() != Some(&stage) {
                heard.push(stage);
            }
        }
    }
    let stages = [Some(SearchStage::Settling), Some(SearchStage::Climbing)];
    assert_eq!(heard[..2], stages, "{heard:?}");
    // Read once, it is put away.
    assert_eq!(client.ok::<m::DiscardSearch>(json!({})).state.last, None);
    drop((client, listener));
    rig.finish();
}

#[test]
fn a_client_that_may_only_read_sees_a_search_and_runs_none() {
    let rig = Rig::new("search-reader", standard_user("S-1-5-21-8-8-8-6611"));
    let mut client = rig.server.connect();
    for (method, params) in [
        (m::StartSearch::NAME, rig.start()),
        (m::NextSearchStep::NAME, json!({ "id": 1 })),
        (m::CancelSearch::NAME, json!({})),
        (m::DiscardSearch::NAME, json!({})),
    ] {
        assert_eq!(client.refused(method, params).code, ErrorCode::AccessDenied, "{method}");
    }
    assert_eq!(client.ok::<m::GetSearch>(json!({})).state, Default::default());
    drop(client);
    rig.finish();
}

#[test]
fn the_service_looks_after_a_search_between_its_steps_too() {
    let rig = Rig::new("search-watch", administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    let unknown = client.refused(m::NextSearchStep::NAME, json!({ "id": 5 }));
    assert_eq!(unknown.code, ErrorCode::NotFound);
    let nobody = json!({ "gpu": "nobody", "goal": "faster", "load_version": "1" });
    assert_eq!(client.refused(m::StartSearch::NAME, nobody).code, ErrorCode::InvalidParams);
    let idle = client.refused(m::CancelSearch::NAME, json!({}));
    assert_eq!((idle.code, idle.message.as_str()), (ErrorCode::NotAvailable, "no search is under way"));
    let (engine, slot) = (rig.server.ctx.slot.get().unwrap(), &rig.server.ctx.slot);
    let (_send, samples) = std::sync::mpsc::channel();
    // Its client is gone before the first step.
    let begun = client.ok::<m::StartSearch>(rig.start());
    for _ in 0..14 {
        rig.seconds.fetch_add(1, Ordering::SeqCst);
        feed_test(&engine, slot, &samples);
    }
    assert!(engine.search_under_way());
    rig.seconds.fetch_add(1, Ordering::SeqCst);
    feed_test(&engine, slot, &samples);
    assert!(!engine.search_under_way());
    let line = line_about(&rig.gpu, "search: ended");
    assert!(line.contains("was not heard of any more"), "{line}");
    let late = client.ok::<m::NextSearchStep>(json!({ "id": begun.id }));
    assert!(matches!(late.step, SearchStep::Done { .. }));

    // A put-back by anybody ends one, and the log hears of it.
    client.ok::<m::StartSearch>(rig.start());
    client.ok::<m::Revert>(json!({ "gpu": rig.gpu }));
    assert!(!engine.search_under_way() && engine.wants_test_tick());
    feed_test(&engine, slot, &samples);
    assert!(line_about(&rig.gpu, "search: stopped").contains("was put back"));
    assert!(!engine.wants_test_tick());

    // Another client stops one.
    client.ok::<m::StartSearch>(rig.start());
    let mut other = rig.server.connect();
    assert_eq!(other.ok::<m::CancelSearch>(json!({})).state.run, None);
    drop((client, other));
    rig.finish();
}
