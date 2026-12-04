//! The cap on the processor's frequency over a real pipe, on a private pipe
//! name per test: each method against its wire example, who may call which,
//! the error codes, the `cpu_cap` event and the log's lines. The power plan
//! is the engine crate's fake, in memory: no real power plan is read or
//! written, and every journal goes to a temporary folder.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gt_core::cpu_cap::{CpuCapRefusal, CpuCapStatus};
use gt_engine::cpu_cap::journal;
use gt_engine::testing::{FakePlanWrite, FakePowerPlan, BALANCED, HIGH_PERFORMANCE};
use gt_engine::tuning::store::TuningStoreError;
use gt_engine::CpuCapError;
use gt_ipc::methods as m;
use gt_ipc::{Access, ErrorCode, Event, Method};
use serde_json::{json, Value};

use super::cpu_cap::{failure_for, CAP_JOURNAL_NEEDS_RIGHTS};
use super::tuning::refused_line;
use super::tuning_tests::schema;
use super::wire_tests::{Client, Server};
use super::Identify;
use crate::access::Refusal;
use crate::log;
use crate::testing::{
    administrator, cap_engine, cap_plan, standard_user, temp_dir, test_trust, unique_plan,
};

/// A server whose engine has no GPU and the power plan `plan`, its folder
/// in a temporary folder.
struct Rig {
    dir: PathBuf,
    plan: FakePowerPlan,
    server: Server,
}

impl Rig {
    fn start(tag: &str, plan: FakePowerPlan, identify: Arc<Identify>) -> Self {
        let dir = temp_dir(tag);
        let engine = cap_engine(&dir, &plan);
        Self { dir, plan, server: Server::start(tag, Some(engine), identify) }
    }

    fn finish(self) {
        self.server.stop();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// The log lines that contain both `who` and `part`.
fn lines(who: &str, part: &str) -> Vec<String> {
    log::capture::containing(who).into_iter().filter(|line| line.contains(part)).collect()
}

/// The next `cpu_cap` event `client` is sent; samples on the way are skipped.
fn next_cap_event(client: &mut Client) -> Event {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let event = client.event();
        if event.event == m::CPU_CAP_EVENT {
            return event;
        }
        assert!(Instant::now() < deadline, "no cpu_cap event arrived");
    }
}

#[test]
fn get_cpu_cap_answers_as_its_wire_example_for_every_client() {
    let rig = Rig::start("cap-get", FakePowerPlan::laptop(), standard_user("S-1-5-21-7-7-7-1001"));
    let mut client = rig.server.connect();
    let raw = client.call(m::GetCpuCap::NAME, json!({})).outcome.unwrap();
    assert_eq!(raw, schema("get_cpu_cap.response.json")["result"]);
    // A missing `params` is no params.
    let raw = client.call(m::GetCpuCap::NAME, Value::Null).outcome.unwrap();
    assert_eq!(raw["state"]["plan"], BALANCED);
    assert!(rig.plan.writes().is_empty());
    rig.finish();
}

#[test]
fn set_and_clear_answer_as_their_wire_examples_and_log_every_write() {
    const WHO: &str = "S-1-5-21-7-7-7-2001";
    let (plan, other) = (unique_plan(), unique_plan());
    let rig = Rig::start("cap-set-clear", cap_plan(&plan, &other), administrator(WHO));
    let mut client = rig.server.connect();

    let raw = client.call(m::SetCpuCap::NAME, schema("set_cpu_cap.request.json")["params"].clone());
    let raw = raw.outcome.unwrap();
    let mut example = schema("set_cpu_cap.response.json")["result"].clone();
    example["state"]["plan"] = json!(plan);
    example["state"]["applied_at_unix_s"] = raw["state"]["applied_at_unix_s"].clone();
    assert!(raw["state"]["applied_at_unix_s"].as_u64().is_some());
    assert_eq!(raw, example);
    assert_eq!(rig.plan.caps(&plan), Some([3_000; 3]));
    assert_eq!(rig.plan.caps(&other), Some([0; 3]), "no other plan is touched");

    // The log: the request, and the write with the plan, the values before
    // and after and the client's account.
    let asked = lines(WHO, "cap: set_cpu_cap by S-1-5-21-7-7-7-2001 to 3000 MHz: applied");
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(asked[0].contains(&plan), "{asked:?}");
    let written = lines(WHO, "no cap -> 3000 MHz");
    assert_eq!(written.len(), 1, "{written:?}");
    assert!(written[0].contains(&plan) && written[0].contains("what a put-back writes: no cap"));

    let raw = client.call(m::ClearCpuCap::NAME, schema("clear_cpu_cap.request.json")["params"].clone());
    let mut example = schema("clear_cpu_cap.response.json")["result"].clone();
    example["state"]["plan"] = json!(plan);
    assert_eq!(raw.outcome.unwrap(), example);
    assert_eq!(rig.plan.caps(&plan), Some([0; 3]));
    let put_back = lines(WHO, "3000 MHz -> no cap");
    assert_eq!(put_back.len(), 1, "{put_back:?}");
    assert!(put_back[0].contains(&plan), "{put_back:?}");
    assert_eq!(lines(WHO, "cap: clear_cpu_cap by S-1-5-21-7-7-7-2001: put back").len(), 1);

    // Again: nothing was applied, nothing is written, and the log says so.
    let writes = rig.plan.writes().len();
    let state = client.ok::<m::ClearCpuCap>(json!({})).state;
    assert_eq!(state.status, CpuCapStatus::None);
    assert_eq!(rig.plan.writes().len(), writes);
    assert_eq!(lines(WHO, "no cap of this app's was applied, so nothing was written").len(), 1);
    rig.finish();
}

/// A limit for each group (since 2026-12-03): the answer is the example's,
/// only the classes named with a limit are written, and the log says so.
#[test]
fn limits_by_group_answer_as_their_wire_example_and_write_only_their_classes() {
    const WHO: &str = "S-1-5-21-7-7-7-2101";
    let (plan, other) = (unique_plan(), unique_plan());
    let rig = Rig::start("cap-limits", cap_plan(&plan, &other), administrator(WHO));
    let mut client = rig.server.connect();
    let raw = client.call(m::SetCpuCap::NAME, schema("set_cpu_limits.request.json")["params"].clone());
    let raw = raw.outcome.unwrap();
    let mut example = schema("set_cpu_limits.response.json")["result"].clone();
    example["state"]["plan"] = json!(plan);
    example["state"]["applied_at_unix_s"] = raw["state"]["applied_at_unix_s"].clone();
    assert_eq!(raw, example);
    assert_eq!(rig.plan.caps(&plan), Some([3_000, 0, 4_500]));
    assert_eq!(rig.plan.writes_of(1), 0, "{:?}", rig.plan.class_writes());
    // Class 0, 1 and 2 in turn.
    let written = lines(WHO, "cap: 3000 MHz / nothing / 4500 MHz written by class to the power plan");
    assert_eq!(written.len(), 1, "{written:?}");
    assert!(written[0].contains(&plan), "{written:?}");
    let asked = lines(WHO, "cap: set_cpu_cap by S-1-5-21-7-7-7-2101 to class 2: 4500 MHz");
    assert_eq!(asked.len(), 1, "{asked:?}");
    rig.finish();
}

#[test]
fn a_standard_user_reads_the_cap_and_may_not_change_it() {
    const WHO: &str = "S-1-5-21-7-7-7-3001";
    let rig = Rig::start("cap-access", FakePowerPlan::laptop(), standard_user(WHO));
    let mut client = rig.server.connect();
    assert_eq!(client.ok::<m::GetCpuCap>(json!({})).state.status, CpuCapStatus::None);
    for (method, params) in
        [(m::SetCpuCap::NAME, json!({ "mhz": 3_000 })), (m::ClearCpuCap::NAME, json!({}))]
    {
        let error = client.refused(method, params);
        assert_eq!(error.code, ErrorCode::AccessDenied, "{method}");
    }
    assert!(rig.plan.writes().is_empty());
    rig.finish();

    // The attempt leaves a trace (at most once a minute for the whole
    // service, so the line itself is looked at here), which says what was
    // asked for.
    let refusal = Refusal::NeedsLevel { required: Access::Tune, held: Access::Read };
    let line = refused_line(WHO, Method::SetCpuCap, &json!({ "mhz": 3_000 }), &refusal);
    assert_eq!(
        line,
        format!(
            "tuning: set_cpu_cap by {WHO} on a cap of 3000 MHz on the processor's frequency: \
             refused: {refusal}"
        )
    );
    let line = refused_line(WHO, Method::ClearCpuCap, &json!({}), &refusal);
    assert!(line.contains("on the cap on the processor's frequency: refused"), "{line}");
    let line = refused_line(WHO, Method::SetCpuCap, &json!({ "mhz": "x" }), &refusal);
    assert!(line.contains("a cap on the processor's frequency that cannot be read"), "{line}");
}

#[test]
fn every_error_has_its_code_and_a_refusal_its_own_sentence() {
    const WHO: &str = "S-1-5-21-7-7-7-4001";
    let rig = Rig::start("cap-errors", FakePowerPlan::laptop(), administrator(WHO));
    let mut client = rig.server.connect();
    let refused = |client: &mut Client, mhz: u32| client.refused(m::SetCpuCap::NAME, json!({ "mhz": mhz }));

    let error = refused(&mut client, 900);
    let sentence = CpuCapRefusal::BelowFloor { asked: 900, floor: 1_000 }.to_string();
    assert_eq!((error.code, error.message), (ErrorCode::OutOfRange, sentence));
    assert_eq!(refused(&mut client, 3_050).code, ErrorCode::OutOfRange);
    assert_eq!(refused(&mut client, 50_000).code, ErrorCode::OutOfRange);
    rig.plan.set_caps(BALANCED, [0, 2_500, 0]);
    let error = refused(&mut client, 2_600);
    assert_eq!(error.code, ErrorCode::OutOfRange);
    assert!(error.message.contains("only lowers"), "{}", error.message);
    assert!(rig.plan.writes().is_empty());
    // No number of megahertz at all: a mistake in the request.
    assert_eq!(client.refused(m::SetCpuCap::NAME, json!({ "mhz": "fast" })).code, ErrorCode::InvalidParams);

    // A value that does not read back: put back, and said so.
    rig.plan.script_writes(vec![FakePlanWrite::Ignored]);
    let error = refused(&mut client, 2_000);
    assert_eq!(error.code, ErrorCode::ReadbackMismatch);
    assert!(error.message.contains("put back"), "{}", error.message);
    // A write Windows refuses: not the client's lack of access.
    rig.plan.script_writes(vec![FakePlanWrite::Refused("access is denied".into())]);
    let error = refused(&mut client, 2_000);
    assert_eq!(error.code, ErrorCode::Internal);
    assert!(error.message.contains("access is denied"), "{}", error.message);
    // A processor whose nominal frequency is at the floor has no cap.
    rig.plan.set_nominal(Some(1_000));
    assert_eq!(refused(&mut client, 1_000).code, ErrorCode::NotAvailable);
    assert_eq!(lines(WHO, "not applied").len(), 7, "every failed request is logged");
    rig.finish();

    // A journal that cannot be used: as for the tuning journal.
    let unusable = TuningStoreError::Unusable { path: "x".into(), reason: "bad".into() };
    assert_eq!(failure_for(&CpuCapError::Store(unusable), None).0, ErrorCode::Internal);
    let denied = std::io::Error::from_raw_os_error(5);
    let source = gt_platform::secure_dir::SecureDirError::Open(denied);
    let io = TuningStoreError::Io { path: "x".into(), source };
    let unelevated = gt_platform::token::TokenFacts {
        is_system: false,
        user_sid: "S-1-5-21-7-7-7-1001".into(),
        in_administrators_group: false,
        administrators_enabled: false,
        is_elevated: false,
    };
    let (code, message) = failure_for(&CpuCapError::Store(io), Some(&unelevated));
    assert_eq!((code, message.as_str()), (ErrorCode::ServiceNotElevated, CAP_JOURNAL_NEEDS_RIGHTS));
}

#[test]
fn every_subscriber_is_sent_the_cpu_cap_event_whatever_gpus_it_follows() {
    const WHO: &str = "S-1-5-21-7-7-7-5001";
    let rig = Rig::start("cap-event", FakePowerPlan::laptop(), administrator(WHO));
    let mut listener = rig.server.connect();
    listener.ok::<m::Subscribe>(json!({}));
    let mut changer = rig.server.connect();
    let state = changer.ok::<m::SetCpuCap>(json!({ "mhz": 3_000 })).state;

    let event = next_cap_event(&mut listener);
    let told: m::CpuCapEvent = serde_json::from_value(event.data.clone()).unwrap();
    assert_eq!(told.state, state);
    // The form of the wire example, field for field.
    let example = schema("cpu_cap.event.json");
    assert_eq!(event.event, example["event"]);
    let keys = |value: &Value| {
        let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        keys
    };
    assert_eq!(keys(&event.data["state"]), keys(&example["data"]["state"]));

    // Somebody else changes the value: the watch drops the cap, and the
    // event carries the incident.
    rig.plan.set_caps(BALANCED, [2_600; 3]);
    let engine = rig.server.ctx.slot.get().unwrap();
    assert_eq!(engine.check_cpu_cap().len(), 1);
    let event = next_cap_event(&mut listener);
    let mut expected = example["data"].clone();
    expected["state"]["last_incident"]["at_unix_s"] =
        event.data["state"]["last_incident"]["at_unix_s"].clone();
    assert_eq!(event.data, expected);
    drop(engine);
    rig.finish();
}

#[test]
fn the_cap_journal_is_in_the_data_folder() {
    let rig = Rig::start("cap-journal", cap_plan(BALANCED, HIGH_PERFORMANCE), administrator("S-1-5-21-7-7-7-6001"));
    let mut client = rig.server.connect();
    client.ok::<m::SetCpuCap>(json!({ "mhz": 2_500 }));
    let entry = journal::load(&rig.dir, &test_trust()).unwrap().entry.unwrap();
    assert_eq!((entry.plan.as_str(), entry.applied_mhz, entry.who.as_str()), (BALANCED, 2_500, "S-1-5-21-7-7-7-6001"));
    rig.finish();
}
