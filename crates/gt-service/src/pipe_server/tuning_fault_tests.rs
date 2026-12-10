//! The tuning methods when something goes wrong: a write that does not read
//! back, a driver that refuses, a journal that belongs to another GPU model
//! or cannot be read, an engine with no data folder. Then the pure parts:
//! the wire code of every tuning error, and what of a client's request may
//! reach the log.
//!
//! Like `tuning_tests`, on a fake temperature limit that lives in memory:
//! no hardware is touched.

use std::fs;
use std::path::PathBuf;

use gt_core::{CapabilityState, GpuError, GpuId, IncidentKind, TuningSource, TuningStatus};
use gt_engine::testing::{identity, FakeLimit};
use gt_engine::tuning::store::{save_journal, Journal, JournalEntry, Phase};
use gt_engine::tuning::{TuningStoreError, JOURNAL_FILE};
use gt_engine::TuningError;
use gt_ipc::methods as m;
use gt_ipc::{Access, ErrorCode, Method};
use gt_platform::secure_dir::{self, Kind, SecureDirError, Trust};
use gt_platform::token::TokenFacts;
use serde_json::{json, Value};

use super::tuning::{
    failure_for, log_refused, logged_on_panic, refused_line, shown, JOURNAL_NEEDS_RIGHTS,
};
use super::tuning_tests::{schema, Rig, ADMIN_SID};
use super::wire_tests::Server;
use crate::access::{self, Refusal};
use crate::log::{self, Throttle};
use crate::testing::{
    administrator, engine_in_judged_by, engine_with_gpus, limit_gpu, limit_mc, temp_dir,
    test_trust, tuning_engine, unique_gpu,
};

#[test]
fn a_write_that_does_not_read_back_or_is_refused_reaches_the_wire_with_its_code() {
    // The driver ignores the write: it reads back as it was.
    let rig = Rig::start("tune-mismatch", administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    rig.limit.ignore_next_writes(1);
    let error = client.refused(m::Apply::NAME, rig.apply_params(80_000));
    assert_eq!(error.code, ErrorCode::ReadbackMismatch);
    let example = schema("error.readback_mismatch.response.json")["error"].clone();
    assert_eq!(serde_json::to_value(&error).unwrap(), example);
    // Nothing stays applied, and the incident is there for every client.
    let state = client.ok::<m::GetTuningState>(rig.params()).state;
    assert_eq!(state.status, TuningStatus::None);
    assert_eq!(state.last_incident.map(|i| i.kind), Some(IncidentKind::ApplyFailed));
    assert_eq!(rig.limit.current(), Some(87_000));
    assert_eq!(rig.lines("(readback_mismatch)").len(), 1);
    // The control is read-only for the rest of this run, and says why.
    let control = client.ok::<m::GetControls>(rig.params()).controls.remove(0);
    assert_eq!(control.state, CapabilityState::ReadOnly);
    let error = client.refused(m::Apply::NAME, rig.apply_params(79_000));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert!(error.message.contains("a change failed earlier in this run"), "{}", error.message);
    drop(client);
    rig.finish();

    // The driver refuses the write.
    let rig = Rig::start("tune-driver", administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    rig.limit.fail_next_writes(1, GpuError::vendor_call("NVAPI", -5));
    let error = client.refused(m::Apply::NAME, rig.apply_params(80_000));
    assert_eq!(error.code, ErrorCode::Internal);
    assert_eq!(
        error.message,
        "the driver did not accept the change: NVAPI failed with vendor status -5"
    );
    assert_eq!(rig.limit.current(), Some(87_000));
    assert_eq!(client.ok::<m::GetTuningState>(rig.params()).state.status, TuningStatus::None);
    let logged = rig.lines("not applied");
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert!(logged[0].ends_with("NVAPI failed with vendor status -5 (internal)"), "{logged:?}");
    drop(client);
    rig.finish();

    // A revert the driver refuses: what is applied stays, and is said.
    let rig = Rig::start("tune-revert-fails", administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    client.ok::<m::Apply>(rig.apply_params(80_000));
    rig.limit.fail_next_writes(1, GpuError::Timeout { what: "the driver".into() });
    let error = client.refused(m::Revert::NAME, rig.params());
    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(client.ok::<m::GetTuningState>(rig.params()).state.status, TuningStatus::Applied);
    let logged = rig.lines("not put back");
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert!(logged[0].ends_with("(timeout)"), "{logged:?}");
    // It can be tried again.
    assert_eq!(client.ok::<m::Revert>(rig.params()).restored, limit_mc(87_000));
    drop(client);
    rig.finish();
}

#[test]
fn values_journaled_for_another_gpu_model_are_not_put_back_on_this_one() {
    // The journal of a previous run names another model under this GPU's id.
    let dir = temp_dir("tune-other-model");
    let (gpu, limit) = (unique_gpu("tune-other-model"), FakeLimit::laptop());
    let id = GpuId::new(gpu.as_str());
    secure_dir::ensure_dir(&dir, &test_trust(), Kind::Data).unwrap();
    let mut other_model = identity(&gpu, 0x10de, "1.0").pci.unwrap();
    other_model.device_id = 0x9999;
    let mut journal = Journal::default();
    journal.set_entry(JournalEntry {
        gpu: id.clone(),
        pci: Some(other_model),
        phase: Phase::Applied,
        applied: limit_mc(80_000),
        before: limit_mc(87_000),
        applied_at_unix_s: 1_762_790_401,
        source: TuningSource::Manual,
        profile: None,
        boot_session: None,
        platform_target_before_mw: None,
        vf_shape_asked: None,
    });
    save_journal(&dir, &test_trust(), &journal).unwrap();
    limit.set_current(80_000);
    let engine = tuning_engine(&dir, &gpu, &limit);
    let rig = Rig::over("tune-other-model", dir, gpu, limit, engine, administrator(ADMIN_SID));
    let mut client = rig.server.connect();

    let error = client.refused(m::Revert::NAME, rig.params());
    assert_eq!(error.code, ErrorCode::GpuMismatch);
    assert_eq!(serde_json::to_value(error.code).unwrap(), "gpu_mismatch");
    assert!(error.message.contains("a different GPU model"), "{}", error.message);
    assert!(rig.limit.writes().is_empty(), "nothing was written to this model");
    assert_eq!(rig.limit.current(), Some(80_000));
    assert_eq!(rig.lines("(gpu_mismatch)").len(), 1);
    drop(client);
    rig.finish();
}

#[test]
fn a_journal_that_cannot_be_read_blocks_tuning_and_is_said_plainly() {
    let dir = temp_dir("tune-journal");
    let (gpu, limit) = (unique_gpu("tune-journal"), FakeLimit::laptop());
    secure_dir::ensure_dir(&dir, &test_trust(), Kind::Data).unwrap();
    secure_dir::write_file(&dir, JOURNAL_FILE, &test_trust(), Kind::Data, b"{broken").unwrap();
    let engine = tuning_engine(&dir, &gpu, &limit);
    let rig = Rig::over("tune-journal", dir, gpu, limit, engine, administrator(ADMIN_SID));
    let mut client = rig.server.connect();

    // What is applied is not known, so a revert cannot claim success.
    let error = client.refused(m::Revert::NAME, rig.params());
    assert_eq!(error.code, ErrorCode::Internal);
    assert!(error.message.starts_with("what is applied is not known"), "{}", error.message);
    // And nothing is applied without a journal to write first.
    let error = client.refused(m::Apply::NAME, rig.apply_params(80_000));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert!(error.message.starts_with("nothing can be applied here"), "{}", error.message);
    assert!(!error.message.to_lowercase().contains("repair"), "{}", error.message);
    // The control says the same before anyone tries.
    let control = client.ok::<m::GetControls>(rig.params()).controls.remove(0);
    assert_eq!(control.state, CapabilityState::ReadOnly);
    assert!(rig.limit.writes().is_empty());
    assert_eq!(fs::read(rig.dir.join(JOURNAL_FILE)).unwrap(), b"{broken", "left untouched");
    drop(client);
    rig.finish();
}

#[test]
fn an_engine_without_a_data_folder_shows_the_controls_and_applies_nothing() {
    // What an unelevated console run comes to: no folder for the journal.
    let (gpu, limit) = (unique_gpu("tune-no-folder"), FakeLimit::laptop());
    let engine = engine_with_gpus(vec![limit_gpu(&gpu, &limit)]);
    let server = Server::start("tune-no-folder", Some(engine), administrator(ADMIN_SID));
    let mut client = server.connect();
    let params = json!({ "gpu": gpu });

    let control = client.ok::<m::GetControls>(params.clone()).controls.remove(0);
    assert_eq!(control.state, CapabilityState::ReadOnly);
    assert_eq!(control.current, Some(87_000), "it is still shown");
    let note = control.note.expect("the reason");
    assert!(note.contains("nothing can be applied here"), "{note}");

    let reads = limit.reads();
    let apply = json!({ "gpu": gpu, "values": { "gpu_temp_limit_mc": 80_000 } });
    let error = client.refused(m::Apply::NAME, apply);
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert_eq!(serde_json::to_value(error.code).unwrap(), "not_available");
    assert_eq!(error.message, note);
    assert!(error.message.contains("needs the installed service"), "{}", error.message);
    assert_eq!(limit.reads(), reads, "the backend was not even asked");
    assert!(limit.writes().is_empty());
    // Nothing is applied, so a revert has nothing to do.
    assert!(client.ok::<m::Revert>(params).restored.is_empty());
    drop(client);
    server.stop();
}

/// The service's real rule ([`Trust::machine`]) on a folder that does not
/// exist yet: what `gputuner-service --console` meets when it is run without
/// administrator rights on a machine where the service was never installed.
#[test]
fn a_service_without_administrator_rights_says_what_applying_needs() {
    let dir = temp_dir("tune-needs-admin");
    let (gpu, limit) = (unique_gpu("tune-needs-admin"), FakeLimit::laptop());
    let engine = engine_in_judged_by(&dir, Trust::machine(), vec![limit_gpu(&gpu, &limit)]);
    let rig = Rig::over("tune-needs-admin", dir, gpu, limit, engine, administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    let own = gt_platform::token::current_process_token_facts().unwrap();
    let reads = rig.limit.reads();
    let response = client.call(m::Apply::NAME, rig.apply_params(80_000));
    if access::has_administrator_rights(&own) {
        // Run from an administrator terminal the folder can be made, and
        // the journal that is written first has a home.
        assert!(response.is_ok(), "{response:?}");
        assert_eq!(client.ok::<m::Revert>(rig.params()).restored, limit_mc(87_000));
    } else {
        let error = response.outcome.expect_err("the journal has no home");
        assert_eq!(error.code, ErrorCode::NotAvailable);
        assert_eq!(serde_json::to_value(error.code).unwrap(), "not_available");
        assert!(error.message.starts_with("nothing can be applied here"), "{}", error.message);
        let needs = "or a foreground run of it with administrator rights";
        assert!(error.message.contains(needs), "{}", error.message);
        assert!(!error.message.to_lowercase().contains("repair"), "{}", error.message);
        // Nothing was asked of the driver, written to it or left behind.
        assert_eq!(rig.limit.reads(), reads);
        assert!(rig.limit.writes().is_empty());
        assert!(!rig.dir.exists());
        // The control says so to every client, and is still shown.
        let control = client.ok::<m::GetControls>(rig.params()).controls.remove(0);
        assert_eq!(control.state, CapabilityState::ReadOnly);
        assert_eq!(control.current, Some(87_000));
        assert_eq!(rig.lines("(not_available)").len(), 1);
    }
    drop(client);
    rig.finish();
}

fn facts(user_sid: &str, admin: bool, elevated: bool) -> TokenFacts {
    TokenFacts {
        is_system: user_sid == gt_platform::token::LOCAL_SYSTEM_SID,
        user_sid: user_sid.to_owned(),
        in_administrators_group: admin,
        administrators_enabled: admin && elevated,
        is_elevated: elevated,
    }
}

#[test]
fn every_tuning_error_has_its_wire_code_and_its_plain_message() {
    let what = || "the limit".to_owned();
    let cases = [
        (TuningError::OutOfRange("90.0 C is outside".into()), "out_of_range"),
        (TuningError::NotAvailable("it cannot be changed here".into()), "not_available"),
        (TuningError::ReadbackMismatch("it reads back as 87.0 C".into()), "readback_mismatch"),
        (TuningError::GpuMismatch("a different GPU model".into()), "gpu_mismatch"),
        // Mistakes in the request.
        (TuningError::UnknownGpu(GpuId::new("nope")), "invalid_params"),
        (TuningError::NothingToApply, "invalid_params"),
        // What the driver said, by its kind.
        (TuningError::Backend(GpuError::vendor_call("NVAPI", -5)), "internal"),
        (TuningError::Backend(GpuError::DeviceNotFound), "not_found"),
        (TuningError::Backend(GpuError::not_supported("writing controls")), "not_supported"),
        (TuningError::Backend(GpuError::LibraryUnavailable { library: what() }), "unavailable"),
        (TuningError::Backend(GpuError::Timeout { what: what() }), "timeout"),
        (TuningError::Backend(GpuError::InvalidArgument { what: what() }), "invalid_params"),
        (TuningError::Backend(GpuError::other("a panic in the backend")), "internal"),
        // The driver denied the service: not `access_denied`, which tells a
        // client that it lacks the level and should ask an administrator.
        (TuningError::Backend(GpuError::AccessDenied { what: what() }), "internal"),
        (TuningError::Backend(GpuError::NeedsPrivilegedModule { what: what() }), "internal"),
    ];
    for (error, name) in cases {
        let (code, message) = failure_for(&error, None);
        assert_eq!(serde_json::to_value(code).unwrap(), name, "{error:?}");
        assert_eq!(message, error.to_string(), "{error:?}");
        assert_ne!(code, ErrorCode::AccessDenied, "{error:?}");
    }

    // A journal that cannot be read.
    const USER: &str = "S-1-5-21-10-20-30-1001";
    let path = || PathBuf::from(r"C:\ProgramData\GPUTuner2\tuning-journal.json");
    let denied = || {
        let source = SecureDirError::Api { call: "CreateFileW", code: 0x8007_0005 };
        TuningError::Store(TuningStoreError::Io { path: path(), source })
    };
    let unusable = || {
        let reason = "it is not valid".to_owned();
        TuningError::Store(TuningStoreError::Unusable { path: path(), reason })
    };
    let (user, admin) = (facts(USER, false, false), facts(USER, true, false));
    let (elevated, system) = (facts(USER, true, true), facts("S-1-5-18", true, true));
    // For want of rights, in a service that has none: the client is told
    // that, and nothing of the cause.
    for service in [&user, &admin] {
        let (code, message) = failure_for(&denied(), Some(service));
        assert_eq!(code, ErrorCode::ServiceNotElevated);
        assert_eq!(serde_json::to_value(code).unwrap(), "service_not_elevated");
        assert_eq!(message, JOURNAL_NEEDS_RIGHTS);
        for detail in ["CreateFileW", "0x", "ProgramData"] {
            assert!(!message.contains(detail), "{message}");
        }
    }
    // With those rights, or when the service's own token is not known, the
    // cause is something else and is said.
    for service in [Some(&elevated), Some(&system), None] {
        let (code, message) = failure_for(&denied(), service);
        assert_eq!(code, ErrorCode::Internal);
        assert_eq!(message, denied().to_string());
    }
    // A journal that is there and cannot be understood: rights do not cure it.
    for service in [Some(&user), Some(&system), None] {
        let (code, message) = failure_for(&unusable(), service);
        assert_eq!(code, ErrorCode::Internal);
        assert!(message.starts_with("what is applied is not known"), "{message}");
        assert!(message.contains("an administrator has to remove it"), "{message}");
    }
}

#[test]
fn what_a_client_sent_cannot_take_over_the_log() {
    assert_eq!(shown("pci-10de-2860-0100", 64), "pci-10de-2860-0100");
    assert_eq!(shown("", 64), "");
    // Line breaks and other control characters would start a line of the
    // client's own, or move the cursor of whoever reads the log.
    assert_eq!(shown("g0\r\n2026-01-01T00:00:00Z gputuner-service stopped", 64).lines().count(), 1);
    assert_eq!(shown("a\u{1b}[2Jb\tc\0d", 64), "a [2Jb c d");
    // No control characters, and still a second line in some viewers, or
    // text reordered or hidden: none of it reaches the log as it is.
    let forged = shown("g0\u{2028}2026-01-01T00:00:00Z gputuner-service stopped", 64);
    assert_eq!(forged, "g0 2026-01-01T00:00:00Z gputuner-service stopped");
    assert_eq!(shown("a\u{2029}b\u{202e}c\u{200b}d\u{2066}e\u{feff}f", 64), "a b c d e f");
    // And it cannot be made long.
    let long = "x".repeat(1_000_000);
    assert_eq!(shown(&long, 64), format!("{}...", "x".repeat(64)));
    assert_eq!(shown(&"y".repeat(64), 64), "y".repeat(64), "exactly as long as allowed");
    // Cut between characters, not inside one (two letters with an umlaut,
    // then a euro sign).
    assert_eq!(shown("\u{e4}\u{f6}\u{20ac}", 2), "\u{e4}\u{f6}...");

    let refusal = Refusal::NeedsLevel { required: Access::Tune, held: Access::Read };
    let who = "S-1-5-21-10-20-30-1001";
    let params = json!({ "gpu": "g0", "values": { "gpu_temp_limit_mc": 80_000 } });
    assert_eq!(
        refused_line(who, Method::Apply, &params, &refusal),
        format!(
            "tuning: apply by {who} on GPU g0 (gpu_temp_limit 80.0 C): refused: {refusal}"
        )
    );
    assert_eq!(
        refused_line(who, Method::Revert, &json!({ "gpu": "g0" }), &refusal),
        format!("tuning: revert by {who} on GPU g0: refused: {refusal}")
    );
    // A refused request is not read, so whatever it holds is shown as far
    // as it can be, and never at length.
    let odd = [
        Value::Null,
        json!({}),
        json!([1, 2]),
        json!({ "gpu": 7, "values": "all of them" }),
        json!({ "gpu": long, "values": { "fan_percent": 50 } }),
        json!({ "gpu": "g0\nevil", "values": { "gpu_temp_limit_mc": 1e99 } }),
    ];
    for params in odd {
        for method in [Method::Apply, Method::Revert] {
            let nobody = "a client whose account is not known";
            let line = refused_line(nobody, method, &params, &refusal);
            assert!(line.len() < 700, "{} bytes", line.len());
            assert_eq!(line.lines().count(), 1, "{line}");
            assert!(line.contains("refused: not permitted"), "{line}");
        }
    }
    let unnamed = refused_line(who, Method::Apply, &json!({}), &refusal);
    let asked = "on a GPU it did not name (with values that cannot be read)";
    assert!(unnamed.contains(asked), "{unnamed}");

    // However often a client is refused, one line reaches the log.
    let throttle = Throttle::new();
    let marker = format!("S-1-5-21-{}", gt_platform::secure_dir::random_suffix());
    for _ in 0..500 {
        log_refused(&throttle, &marker, Method::Apply, &params, &refusal);
    }
    let logged = log::capture::containing(&marker);
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert!(logged[0].contains("apply by") && logged[0].contains("refused"), "{logged:?}");
}

#[test]
fn a_request_that_panics_still_leaves_its_line_in_the_log() {
    let marker = format!("S-1-5-21-{}", gt_platform::secure_dir::random_suffix());
    let call = format!("apply by {marker}");
    // A request that goes through comes back with what it came to, and
    // this adds nothing to the log.
    assert_eq!(logged_on_panic(&call, || 7), 7);
    assert!(log::capture::containing(&marker).is_empty());

    let panicking = || logged_on_panic::<()>(&call, || panic!("the engine panics (a test)"));
    let payload = std::panic::catch_unwind(panicking).expect_err("the panic was swallowed");
    // The panic goes on to whoever answers the client, unchanged.
    assert_eq!(payload.downcast_ref::<&str>(), Some(&"the engine panics (a test)"));
    let logged = log::capture::containing(&marker);
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert!(logged[0].contains(&format!("tuning: apply by {marker}: failed")), "{logged:?}");
    assert!(logged[0].contains("the service panicked"), "{logged:?}");
}
