//! The tuning methods over a real pipe, on a private pipe name per test:
//! who may call them, what they answer and what they leave in the log. What
//! happens when a write goes wrong is in `tuning_fault_tests`.
//!
//! The engines have one GPU whose only control is the engine crate's fake
//! temperature limit, which lives in memory: nothing here touches hardware,
//! and every journal goes to a temporary folder.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gt_core::{
    CapabilityState, ControlId, GpuId, IncidentKind, TuningSource, TuningState, TuningStatus,
};
use gt_engine::testing::FakeLimit;
use gt_engine::tuning::store::{load_journal, Phase};
use gt_engine::tuning::JOURNAL_FILE;
use gt_engine::Engine;
use gt_ipc::methods as m;
use gt_ipc::{ErrorCode, Event};
use serde_json::{json, Value};

use super::pipe::Pipe;
use super::tuning::STOPPING_MESSAGE;
use super::wire_tests::{Client, Server};
use super::Identify;
use crate::access::Identification;
use crate::log;
use crate::testing::{
    administrator, limit_mc, same_user_only, standard_user, temp_dir, test_trust, tuning_engine,
    unique_gpu,
};

const USER_SID: &str = "S-1-5-21-10-20-30-1001";
pub(super) const ADMIN_SID: &str = "S-1-5-21-10-20-30-500";

/// The example of a message in `schemas/`.
pub(super) fn schema(file: &str) -> Value {
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    serde_json::from_str(&fs::read_to_string(schemas.join(file)).unwrap()).unwrap()
}

/// A server whose engine has one GPU with a fake temperature limit, the
/// laptop's: 75 to 87 C, at 87 C.
pub(super) struct Rig {
    pub(super) dir: PathBuf,
    pub(super) gpu: String,
    pub(super) limit: FakeLimit,
    pub(super) server: Server,
}

impl Rig {
    pub(super) fn start(tag: &str, identify: Arc<Identify>) -> Self {
        let dir = temp_dir(tag);
        let (gpu, limit) = (unique_gpu(tag), FakeLimit::laptop());
        let engine = tuning_engine(&dir, &gpu, &limit);
        Self::over(tag, dir, gpu, limit, engine, identify)
    }

    /// As [`Rig::start`], over an engine the test has prepared.
    pub(super) fn over(
        tag: &str,
        dir: PathBuf,
        gpu: String,
        limit: FakeLimit,
        engine: Engine,
        identify: Arc<Identify>,
    ) -> Self {
        Self { dir, gpu, limit, server: Server::start(tag, Some(engine), identify) }
    }

    pub(super) fn id(&self) -> GpuId {
        GpuId::new(self.gpu.as_str())
    }

    pub(super) fn params(&self) -> Value {
        json!({ "gpu": self.gpu })
    }

    pub(super) fn apply_params(&self, mc: i32) -> Value {
        json!({ "gpu": self.gpu, "values": { "gpu_temp_limit_mc": mc } })
    }

    fn engine(&self) -> Arc<Engine> {
        self.server.ctx.slot.get().unwrap()
    }

    /// The log lines about this rig's GPU that contain `part`.
    pub(super) fn lines(&self, part: &str) -> Vec<String> {
        log::capture::containing(&self.gpu).into_iter().filter(|l| l.contains(part)).collect()
    }

    pub(super) fn finish(self) {
        self.server.stop();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// The next `tuning` event `client` is sent; samples on the way are skipped.
fn next_tuning_event(client: &mut Client) -> Event {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let event = client.event();
        if event.event == gt_ipc::TUNING_EVENT {
            return event;
        }
        assert!(Instant::now() < deadline, "no tuning event arrived");
    }
}

#[test]
fn any_client_reads_the_controls_and_the_tuning_state() {
    // A standard user: read access and nothing more.
    let rig = Rig::start("tune-read", standard_user(USER_SID));
    let mut client = rig.server.connect();

    let controls = client.ok::<m::GetControls>(rig.params());
    assert_eq!(controls.gpu, rig.id());
    let [control] = &controls.controls[..] else { panic!("one control: {controls:?}") };
    assert_eq!(control.id, ControlId::GpuTempLimit);
    assert_eq!(control.state, CapabilityState::Unverified);
    assert_eq!((control.min, control.max, control.step), (Some(75_000), Some(87_000), Some(1_000)));
    assert_eq!((control.current, control.applied), (Some(87_000), None));
    // On the wire it is the first control of the schema example, field for
    // field.
    let raw = client.call(m::GetControls::NAME, rig.params()).outcome.unwrap();
    let example = schema("get_controls.response.json");
    assert_eq!(raw["gpu"], rig.gpu.as_str());
    assert_eq!(raw["controls"].as_array().map(Vec::len), Some(1));
    assert_eq!(raw["controls"][0], example["result"]["controls"][0]);

    let state = client.ok::<m::GetTuningState>(rig.params()).state;
    assert_eq!(state, TuningState::none(rig.id()));
    let raw = client.call(m::GetTuningState::NAME, rig.params()).outcome.unwrap();
    let mut example = schema("get_tuning_state.response.json")["result"].clone();
    example["state"]["gpu"] = json!(rig.gpu);
    example["state"]["last_incident"] = Value::Null;
    assert_eq!(raw, example);

    // A GPU that is not there is a mistake in the request, for both.
    for method in [m::GetControls::NAME, m::GetTuningState::NAME] {
        let error = client.refused(method, json!({ "gpu": "nope" }));
        assert_eq!(error.code, ErrorCode::InvalidParams, "{method}");
        assert_eq!(serde_json::to_value(error.code).unwrap(), "invalid_params");
        assert_eq!(error.message, "there is no GPU with the id `nope`", "{method}");
        for bad in [json!({}), Value::Null, json!({ "gpu": 7 })] {
            let error = client.refused(method, bad.clone());
            assert_eq!(error.code, ErrorCode::InvalidParams, "{method} {bad}");
        }
    }
    // Reading wrote nothing: not to the hardware, not to the folder.
    assert!(rig.limit.writes().is_empty());
    assert!(!rig.dir.join(JOURNAL_FILE).exists());
    drop(client);
    rig.finish();
}

#[test]
fn a_client_without_tune_cannot_apply_or_revert() {
    let cases: [(&str, Arc<Identify>); 3] = [
        ("tune-refused-user", standard_user(USER_SID)),
        ("tune-refused-unknown", Arc::new(|_: &Pipe| Identification::Unknown("test".into()))),
        // An administrator's program that offered its token for
        // identification only: it holds read, like everybody else.
        ("tune-refused-withheld", Arc::new(|_: &Pipe| Identification::Withheld)),
    ];
    for (tag, identify) in cases {
        let rig = Rig::start(tag, identify);
        let mut client = rig.server.connect();
        let reads = rig.limit.reads();
        // Refused whatever the params hold: they are not even looked at.
        let requests = [
            (m::Apply::NAME, rig.apply_params(80_000)),
            (m::Apply::NAME, rig.apply_params(99_000)),
            (m::Apply::NAME, json!({})),
            (m::Revert::NAME, rig.params()),
            (m::Revert::NAME, Value::Null),
        ];
        for (method, params) in requests {
            let error = client.refused(method, params);
            assert_eq!(error.code, ErrorCode::AccessDenied, "{tag} {method}");
            assert_eq!(serde_json::to_value(error.code).unwrap(), "access_denied");
            assert!(error.message.starts_with("not permitted: "), "{}", error.message);
            assert!(error.message.contains("needs the `tune` access level"), "{}", error.message);
            assert!(error.message.contains("holds `read`"), "{}", error.message);
        }
        // Nothing was asked of the hardware, written to it, or journaled.
        assert_eq!(rig.limit.reads(), reads, "{tag}");
        assert!(rig.limit.writes().is_empty(), "{tag}");
        assert_eq!(rig.limit.current(), Some(87_000), "{tag}");
        assert!(!rig.dir.join(JOURNAL_FILE).exists(), "{tag}");
        // The same connection goes on answering everything that only reads.
        assert_eq!(client.ok::<m::GetControls>(rig.params()).controls.len(), 1, "{tag}");
        assert_eq!(client.ok::<m::GetTuningState>(rig.params()).state, TuningState::none(rig.id()));
        // Five refusals, at most one line: any client can cause them.
        let logged = rig.lines("refused");
        assert!(logged.len() <= 1, "{logged:?}");
        drop(client);
        rig.finish();
    }
}

#[test]
fn a_client_that_holds_tune_applies_and_reverts() {
    // The account the service itself runs as, with everything else taken
    // away: it holds tune for that reason alone, elevated or not.
    let rig = Rig::start("tune-apply", same_user_only());
    let own = gt_platform::token::current_process_token_facts().unwrap().user_sid;
    let gpu = rig.gpu.clone();
    let mut client = rig.server.connect();

    let raw = client.call(m::Apply::NAME, rig.apply_params(80_000)).outcome.unwrap();
    // The schema example, apart from the GPU's id and the time.
    let mut example = schema("apply.response.json")["result"].clone();
    example["state"]["gpu"] = json!(gpu);
    assert!(raw["state"]["applied_at_unix_s"].as_u64().is_some_and(|at| at > 1_700_000_000));
    example["state"]["applied_at_unix_s"] = raw["state"]["applied_at_unix_s"].clone();
    assert_eq!(raw, example);
    // The fake limit was written once, journal first.
    assert_eq!(rig.limit.writes(), [80_000]);
    assert_eq!(rig.limit.current(), Some(80_000));
    let journal = load_journal(&rig.dir, &test_trust()).unwrap();
    assert_eq!(journal.entry(&rig.id()).map(|entry| entry.phase), Some(Phase::Applied));

    // Every client sees what is applied.
    let control = client.ok::<m::GetControls>(rig.params()).controls.remove(0);
    assert_eq!((control.state, control.note), (CapabilityState::Available, None));
    assert_eq!((control.current, control.applied), (Some(80_000), Some(80_000)));
    let state = client.ok::<m::GetTuningState>(rig.params()).state;
    assert_eq!(state.status, TuningStatus::Applied);
    assert_eq!((state.applied, state.before), (Some(limit_mc(80_000)), Some(limit_mc(87_000))));
    assert_eq!(state.source, Some(TuningSource::Manual));

    // On top of it: the first "before" is kept, and nothing is confirmed twice.
    let second = client.ok::<m::Apply>(rig.apply_params(78_000));
    assert!(second.first_confirmed.is_empty());
    assert_eq!(second.state.before, Some(limit_mc(87_000)));

    let raw = client.call(m::Revert::NAME, rig.params()).outcome.unwrap();
    let mut example = schema("revert.response.json")["result"].clone();
    example["state"]["gpu"] = json!(gpu);
    assert_eq!(raw, example);
    assert_eq!(rig.limit.writes(), [80_000, 78_000, 87_000]);
    assert_eq!(rig.limit.current(), Some(87_000));
    assert!(load_journal(&rig.dir, &test_trust()).unwrap().entries.is_empty());
    // With nothing applied a revert succeeds, says so and writes nothing.
    let nothing = client.ok::<m::Revert>(rig.params());
    assert!(nothing.restored.is_empty());
    assert_eq!(nothing.state, TuningState::none(rig.id()));
    assert_eq!(rig.limit.writes().len(), 3);

    // One line for each of the four: the account, the GPU, the values, the
    // outcome.
    let line = |part: &str| {
        let found = rig.lines(part);
        assert_eq!(found.len(), 1, "`{part}`: {found:?}");
        found[0].split_once(" gputuner-service ").unwrap().1.to_owned()
    };
    assert_eq!(
        line("(gpu_temp_limit 80.0 C)"),
        format!(
            "tuning: apply by {own} to GPU {gpu} (gpu_temp_limit 80.0 C): applied; before: \
             gpu_temp_limit 87.0 C; first confirmed write of gpu_temp_limit on this GPU model \
             and driver"
        )
    );
    assert_eq!(
        line("(gpu_temp_limit 78.0 C)"),
        format!(
            "tuning: apply by {own} to GPU {gpu} (gpu_temp_limit 78.0 C): applied; before: \
             gpu_temp_limit 87.0 C"
        )
    );
    assert_eq!(
        line("put back"),
        format!("tuning: revert by {own} on GPU {gpu}: put back gpu_temp_limit 87.0 C")
    );
    assert_eq!(
        line("nothing was applied"),
        format!("tuning: revert by {own} on GPU {gpu}: nothing was applied, so nothing was written")
    );
    drop(client);
    rig.finish();
}

#[test]
fn a_refused_value_reaches_the_wire_with_its_code_and_writes_nothing() {
    let rig = Rig::start("tune-errors", administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    let example = |file: &str| schema(file)["error"].clone();

    // Above the factory value, below the minimum, not a whole degree.
    let out_of_range = example("error.out_of_range.response.json");
    let error = client.refused(m::Apply::NAME, rig.apply_params(90_000));
    assert_eq!(error.code, ErrorCode::OutOfRange);
    assert_eq!(serde_json::to_value(&error).unwrap(), out_of_range);
    for bad in [74_000, 88_000, 80_500, i32::MAX, -1] {
        let error = client.refused(m::Apply::NAME, rig.apply_params(bad));
        assert_eq!(error.code, ErrorCode::OutOfRange, "{bad}");
    }

    // Mistakes in the request.
    let no_gpu = "there is no GPU with the id `nope`";
    let on_nope = json!({ "gpu": "nope", "values": { "gpu_temp_limit_mc": 80_000 } });
    let invalid = [
        (m::Apply::NAME, on_nope, no_gpu),
        (m::Revert::NAME, json!({ "gpu": "nope" }), no_gpu),
        // No value at all.
        (
            m::Apply::NAME,
            json!({ "gpu": rig.gpu, "values": {} }),
            "no value was given, so there is nothing to apply",
        ),
        // A control this service does not know is refused, not ignored.
        (m::Apply::NAME, json!({ "gpu": rig.gpu, "values": { "fan_percent": 50 } }), "fan_percent"),
        (m::Apply::NAME, json!({ "gpu": rig.gpu, "values": { "gpu_temp_limit_mc": "80" } }), ""),
        (m::Apply::NAME, json!({ "gpu": rig.gpu }), "values"),
        (m::Apply::NAME, json!({}), "gpu"),
        (m::Revert::NAME, Value::Null, "gpu"),
    ];
    for (method, params, says) in invalid {
        let error = client.refused(method, params.clone());
        assert_eq!(error.code, ErrorCode::InvalidParams, "{method} {params}");
        assert!(error.message.contains(says), "{method} {params}: {}", error.message);
    }

    // A control that cannot be written here.
    rig.limit.set_range(None, None, None);
    let error = client.refused(m::Apply::NAME, rig.apply_params(80_000));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert_eq!(
        serde_json::to_value(&error).unwrap(),
        example("error.not_available.response.json")
    );
    rig.limit.set_range(Some(75_000), Some(87_000), Some(87_000));

    // Nothing was written to the hardware, nothing journaled, nothing applied.
    assert!(rig.limit.writes().is_empty());
    assert_eq!(rig.limit.current(), Some(87_000));
    assert!(!rig.dir.join(JOURNAL_FILE).exists());
    assert_eq!(client.ok::<m::GetTuningState>(rig.params()).state, TuningState::none(rig.id()));
    // Each attempt left its line, with the account, the values and the code.
    let refused = rig.lines("(gpu_temp_limit 90.0 C)");
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert!(refused[0].ends_with(&format!(
        "tuning: apply by {ADMIN_SID} to GPU {} (gpu_temp_limit 90.0 C): not applied: 90.0 C is \
         outside the 75.0 to 87.0 C this GPU allows for its temperature limit (out_of_range)",
        rig.gpu
    )));
    assert_eq!(rig.lines("(not_available)").len(), 1);
    assert_eq!(rig.lines("(no values): not applied").len(), 1);
    // And after all that the control still works.
    assert_eq!(client.ok::<m::Apply>(rig.apply_params(80_000)).state.status, TuningStatus::Applied);
    assert_eq!(client.ok::<m::Revert>(rig.params()).restored, limit_mc(87_000));
    drop(client);
    rig.finish();
}

#[test]
fn a_change_of_the_tuning_state_reaches_a_subscriber() {
    let rig = Rig::start("tune-event", administrator(ADMIN_SID));
    let mut watcher = rig.server.connect();
    watcher.ok::<m::Subscribe>(json!({}));
    // Another client asked for the events of no GPU at all.
    let mut bystander = rig.server.connect();
    bystander.ok::<m::Subscribe>(json!({ "gpus": [] }));
    let mut actor = rig.server.connect();

    let applied = actor.ok::<m::Apply>(rig.apply_params(80_000));
    let event = next_tuning_event(&mut watcher);
    // The schema example, apart from the GPU's id and the time.
    let mut example = schema("tuning.event.json");
    example["data"]["state"]["gpu"] = json!(rig.gpu);
    example["data"]["state"]["applied_at_unix_s"] = json!(applied.state.applied_at_unix_s);
    assert_eq!(serde_json::to_value(&event).unwrap(), example);
    let data: m::TuningEvent = serde_json::from_value(event.data).unwrap();
    assert_eq!(data.state, applied.state);

    // A value that is found gone is announced the same way.
    rig.limit.set_current(87_000);
    assert_eq!(crate::applied::look(&rig.engine()), 1);
    let data: m::TuningEvent =
        serde_json::from_value(next_tuning_event(&mut watcher).data).unwrap();
    assert_eq!(data.state.status, TuningStatus::None);
    let incident = data.state.last_incident.expect("the incident");
    assert_eq!(incident.kind, IncidentKind::Dropped);
    assert!(incident.detail.contains("reads 87.0 C where 80.0 C was applied"), "{incident:?}");

    // And so is a revert, by whoever made it.
    actor.ok::<m::Apply>(rig.apply_params(79_000));
    assert_eq!(next_tuning_event(&mut watcher).data["state"]["status"], "applied");
    let reverted = actor.ok::<m::Revert>(rig.params());
    let data: m::TuningEvent =
        serde_json::from_value(next_tuning_event(&mut watcher).data).unwrap();
    assert_eq!(data.state, reverted.state);
    assert_eq!(data.state.status, TuningStatus::None);

    // The client that asked for no GPU got the system samples and none of
    // the four tuning events, which were all published before these.
    for _ in 0..3 {
        assert_eq!(bystander.event().event, gt_ipc::SYSTEM_TELEMETRY_EVENT);
    }
    assert!(watcher.ok::<m::Unsubscribe>(json!({})).was_subscribed);
    drop((watcher, bystander, actor));
    rig.finish();
}

#[test]
fn once_the_service_has_begun_to_stop_no_client_changes_hardware() {
    let rig = Rig::start("tune-stopping", administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    client.ok::<m::Apply>(rig.apply_params(80_000));
    // What the stop does before it puts anything back.
    rig.server.ctx.slot.end_tuning();
    let reads = rig.limit.reads();

    for (method, params) in
        [(m::Apply::NAME, rig.apply_params(79_000)), (m::Revert::NAME, rig.params())]
    {
        let error = client.refused(method, params);
        assert_eq!(error.code, ErrorCode::Unavailable, "{method}");
        assert_eq!(error.message, STOPPING_MESSAGE, "{method}");
    }
    assert_eq!(rig.limit.writes(), [80_000]);
    assert_eq!(rig.limit.reads(), reads, "the backend was not asked");
    assert_eq!(rig.lines("not attempted: the service is stopping (unavailable)").len(), 2);
    // Reading goes on for as long as the connection does.
    assert_eq!(client.ok::<m::GetTuningState>(rig.params()).state.status, TuningStatus::Applied);
    assert_eq!(client.ok::<m::GetControls>(rig.params()).controls[0].applied, Some(80_000));
    drop(client);
    rig.finish();
}
