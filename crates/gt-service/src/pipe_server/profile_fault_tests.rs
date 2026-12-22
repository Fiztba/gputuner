//! The profile methods when a request is refused: a profile that is not
//! there, a profile of another GPU model, a draft that breaks a rule, values
//! the GPU does not allow, nothing to keep, a profiles file that cannot be
//! read. Then the pure parts: the wire code of every refusal, and what of a
//! refused request reaches the log.
//!
//! Like `profile_tests`, on a fake temperature limit that lives in memory:
//! no hardware is touched.

use gt_core::{GpuId, TuningStatus};
use gt_engine::profiles::PROFILES_FILE;
use gt_engine::testing::FakeLimit;
use gt_engine::{ProfileError, ProfilesUnreadable};
use gt_ipc::methods as m;
use gt_ipc::{Access, ErrorCode, Method};
use gt_platform::secure_dir::{self, Kind};
use gt_platform::token::TokenFacts;
use serde_json::{json, Value};

use super::profile_tests::new_profile;
use super::profiles::{
    profile_failure, profile_text, state_words, unreadable_failure, PROFILES_NEED_RIGHTS,
};
use super::tuning::refused_line;
use super::tuning_tests::{schema, Rig, ADMIN_SID};
use crate::access::Refusal;
use crate::log;
use crate::testing::{
    administrator, draft, engine_in, limit_gpu, limit_gpu_of_model, temp_dir, test_trust,
    tuning_engine, unique_gpu,
};

/// The log lines that contain `marker` and `part`.
fn lines(marker: &str, part: &str) -> Vec<String> {
    log::capture::containing(marker).into_iter().filter(|line| line.contains(part)).collect()
}

#[test]
fn a_profile_that_is_not_there_is_not_found() {
    let rig = Rig::start("profile-not-found", administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    let example = schema("error.not_found.response.json")["error"].clone();
    let nobody = "p-0000000000000000";

    // Applied by an id that names no profile: the schema example.
    let error = client.refused(m::Apply::NAME, json!({ "gpu": rig.gpu, "profile": nobody }));
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_eq!(serde_json::to_value(&error).unwrap(), example);
    // Deleted, and changed: the same answer.
    let error = client.refused(m::DeleteProfile::NAME, json!({ "id": nobody }));
    assert_eq!(serde_json::to_value(&error).unwrap(), example);
    let mut change = new_profile("Quiet", &rig.gpu, 80_000);
    change["profile"]["id"] = json!(nobody);
    let error = client.refused(m::PutProfile::NAME, change);
    assert_eq!(serde_json::to_value(&error).unwrap(), example);

    // Nothing was written anywhere.
    assert!(rig.limit.writes().is_empty());
    assert!(!rig.dir.join(PROFILES_FILE).exists());
    assert_eq!(client.ok::<m::GetTuningState>(rig.params()).state.status, TuningStatus::None);
    // Each attempt left its line, with the code; the id is shown as sent.
    let applied = lines(&rig.gpu, "not applied");
    assert_eq!(applied.len(), 1, "{applied:?}");
    assert!(
        applied[0].ends_with(&format!(
            "tuning: apply by {ADMIN_SID} to GPU {} (the profile {nobody}, which is not stored): \
             not applied: there is no profile with the id {nobody} (not_found)",
            rig.gpu
        )),
        "{applied:?}"
    );
    drop(client);
    rig.finish();
}

#[test]
fn a_profile_is_never_applied_to_a_gpu_of_another_model() {
    let dir = temp_dir("profile-mismatch");
    let (gpu, limit) = (unique_gpu("profile-mismatch"), FakeLimit::laptop());
    // A second GPU, of another model, with a limit of its own.
    let (other, other_limit) = (unique_gpu("profile-other-model"), FakeLimit::laptop());
    let gpus = vec![limit_gpu(&gpu, &limit), limit_gpu_of_model(&other, 0x9999, &other_limit)];
    let engine = engine_in(&dir, gpus);
    let rig = Rig::over("profile-mismatch", dir, gpu, limit, engine, administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    let quiet = client.ok::<m::PutProfile>(new_profile("Quiet", &rig.gpu, 80_000)).profile;

    let reads = other_limit.reads();
    let error = client.refused(m::Apply::NAME, json!({ "gpu": other, "profile": quiet.id }));
    assert_eq!(error.code, ErrorCode::GpuMismatch);
    let example = schema("error.gpu_mismatch.response.json")["error"].clone();
    assert_eq!(serde_json::to_value(&error).unwrap(), example);
    // Nothing was asked of the other GPU, let alone written to it.
    assert_eq!(other_limit.reads(), reads);
    assert!(other_limit.writes().is_empty() && rig.limit.writes().is_empty());
    let state = client.ok::<m::GetTuningState>(json!({ "gpu": other })).state;
    assert_eq!(state.status, TuningStatus::None);
    assert_eq!(lines(&other, "(gpu_mismatch)").len(), 1);

    // A change to the profile that names the other GPU is refused too.
    let mut change = new_profile("Quiet", &other, 80_000);
    change["profile"]["id"] = json!(quiet.id);
    let error = client.refused(m::PutProfile::NAME, change);
    assert_eq!(error.code, ErrorCode::GpuMismatch);
    assert_eq!(serde_json::to_value(error.code).unwrap(), "gpu_mismatch");
    assert!(error.message.contains("a different GPU model"), "{}", error.message);
    // The same model: it is applied.
    let applied = client.ok::<m::Apply>(json!({ "gpu": rig.gpu, "profile": quiet.id }));
    assert_eq!(applied.state.profile.as_deref(), Some(quiet.id.as_str()));
    drop(client);
    rig.finish();
}

#[test]
fn a_draft_that_breaks_a_rule_and_a_keep_with_nothing_to_keep_are_refused_with_their_codes() {
    let rig = Rig::start("profile-refused", administrator(ADMIN_SID));
    let gpu = rig.gpu.clone();
    let mut client = rig.server.connect();
    let quiet = client.ok::<m::PutProfile>(new_profile("Quiet", &gpu, 80_000)).profile;
    let stored = std::fs::read(rig.dir.join(PROFILES_FILE)).unwrap();

    // Mistakes in the request.
    let no_gpu = json!({ "profile": {
        "name": "Nowhere", "values": { "gpu_temp_limit_mc": 80_000 }, "automatic": { "mains": false, "battery": false }
    } });
    let no_values = json!({ "profile": {
        "name": "Empty", "gpu": gpu, "values": {}, "automatic": { "mains": false, "battery": false }
    } });
    let both =
        json!({ "gpu": gpu, "profile": quiet.id, "values": { "gpu_temp_limit_mc": 80_000 } });
    let invalid = [
        (m::PutProfile::NAME, new_profile("   ", &gpu, 80_000), "a profile needs a name"),
        (m::PutProfile::NAME, new_profile(&"x".repeat(65), &gpu, 80_000), "at most 64"),
        // Unique without regard to case among the profiles of one model.
        (m::PutProfile::NAME, new_profile("QUIET", &gpu, 79_000), "already has a profile named"),
        (m::PutProfile::NAME, no_values, "at least one value"),
        (m::PutProfile::NAME, no_gpu, "has to name the GPU"),
        (m::PutProfile::NAME, new_profile("Lost", "nope", 80_000), "no GPU with the id `nope`"),
        (m::PutProfile::NAME, json!({}), "profile"),
        (m::PutProfile::NAME, json!({ "profile": { "name": 7 } }), ""),
        (m::DeleteProfile::NAME, json!({}), "id"),
        (m::DeleteProfile::NAME, Value::Null, "id"),
        (m::Keep::NAME, json!({ "gpu": "nope" }), "no GPU with the id `nope`"),
        (m::Keep::NAME, json!({}), "gpu"),
        // `apply` takes values or a profile, never both and never neither.
        (m::Apply::NAME, both, "either `values` or `profile`, not both"),
        (m::Apply::NAME, json!({ "gpu": gpu }), "either `values` or `profile`"),
        (m::Apply::NAME, json!({ "gpu": gpu, "profile": 7 }), ""),
    ];
    for (method, params, says) in invalid {
        let error = client.refused(method, params.clone());
        assert_eq!(error.code, ErrorCode::InvalidParams, "{method} {params}");
        assert!(error.message.contains(says), "{method} {params}: {}", error.message);
    }

    // Values the GPU does not allow now.
    let error = client.refused(m::PutProfile::NAME, new_profile("Hot", &gpu, 90_000));
    assert_eq!(error.code, ErrorCode::OutOfRange);
    assert_eq!(serde_json::to_value(error.code).unwrap(), "out_of_range");
    assert!(error.message.contains("90.0 C is outside"), "{}", error.message);

    // Nothing to keep: nothing is applied, or it was applied by hand.
    let error = client.refused(m::Keep::NAME, rig.params());
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert_eq!(serde_json::to_value(error.code).unwrap(), "not_available");
    let nothing = format!("there is no profile to keep on GPU {gpu}: nothing is applied to it");
    assert_eq!(error.message, nothing);
    client.ok::<m::Apply>(rig.apply_params(79_000));
    let error = client.refused(m::Keep::NAME, rig.params());
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert!(error.message.contains("applied by hand, not from a profile"), "{}", error.message);
    client.ok::<m::Revert>(rig.params());

    // None of it changed what is stored.
    assert_eq!(std::fs::read(rig.dir.join(PROFILES_FILE)).unwrap(), stored);
    assert_eq!(client.ok::<m::ListProfiles>(json!({})).profiles, [quiet]);
    // A refusal leaves its line, with the account and the code.
    let hot = lines("of `Hot`, a new profile", "not stored");
    let hot: Vec<&String> = hot.iter().filter(|line| line.contains("90.0 C is outside")).collect();
    assert!(!hot.is_empty() && hot.iter().all(|line| line.ends_with("(out_of_range)")), "{hot:?}");
    let kept = lines(&format!("keep by {ADMIN_SID} on GPU {gpu}"), "not kept");
    assert_eq!(kept.len(), 2, "{kept:?}");
    assert!(kept.iter().all(|line| line.ends_with("(not_available)")), "{kept:?}");
    drop(client);
    rig.finish();
}

#[test]
fn profiles_that_cannot_be_read_are_never_listed_as_none() {
    let dir = temp_dir("profile-unreadable");
    let (gpu, limit) = (unique_gpu("profile-unreadable"), FakeLimit::laptop());
    secure_dir::ensure_dir(&dir, &test_trust(), Kind::Data).unwrap();
    secure_dir::write_file(&dir, PROFILES_FILE, &test_trust(), Kind::Data, b"{broken").unwrap();
    let engine = tuning_engine(&dir, &gpu, &limit);
    let rig = Rig::over("profile-unreadable", dir, gpu, limit, engine, administrator(ADMIN_SID));
    let mut client = rig.server.connect();

    // Not an empty list: that would say there are no profiles.
    let error = client.refused(m::ListProfiles::NAME, json!({}));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert!(error.message.starts_with("the stored profiles cannot be read: "), "{}", error.message);
    assert!(error.message.contains("an administrator has to remove it"), "{}", error.message);
    assert!(!error.message.to_lowercase().contains("repair"), "{}", error.message);
    // Nothing can be stored over it, and no profile can be applied.
    let error = client.refused(m::PutProfile::NAME, new_profile("Quiet", &rig.gpu, 80_000));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert!(error.message.contains("cannot be read"), "{}", error.message);
    let by_id = json!({ "gpu": rig.gpu, "profile": "p-0000000000000000" });
    let error = client.refused(m::Apply::NAME, by_id);
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert_eq!(std::fs::read(rig.dir.join(PROFILES_FILE)).unwrap(), b"{broken", "left untouched");
    assert!(rig.limit.writes().is_empty());
    // Values named by hand do not need the profiles.
    assert!(client.ok::<m::Apply>(rig.apply_params(80_000)).state.is_applied());
    client.ok::<m::Revert>(rig.params());
    drop(client);
    rig.finish();
}

fn facts(elevated: bool) -> TokenFacts {
    TokenFacts {
        is_system: false,
        user_sid: "S-1-5-21-10-20-30-1001".to_owned(),
        in_administrators_group: true,
        administrators_enabled: elevated,
        is_elevated: elevated,
    }
}

#[test]
fn every_refusal_of_a_profile_has_its_wire_code_and_its_plain_message() {
    let text = || "the reason".to_owned();
    let cases = [
        (ProfileError::NotFound("p-0000000000000000".into()), "not_found"),
        (ProfileError::Invalid(text()), "invalid_params"),
        (ProfileError::UnknownGpu(GpuId::new("nope")), "invalid_params"),
        (ProfileError::OutOfRange(text()), "out_of_range"),
        (ProfileError::NotAvailable(text()), "not_available"),
        (ProfileError::GpuMismatch(text()), "gpu_mismatch"),
        (ProfileError::NeedsOverride(text()), "access_denied"),
    ];
    for (error, name) in cases {
        let (code, message) = profile_failure(&error);
        assert_eq!(serde_json::to_value(code).unwrap(), name, "{error:?}");
        assert_eq!(error.wire_code(), name, "{error:?}");
        assert_eq!(message, error.to_string(), "{error:?}");
    }

    // Profiles that cannot be read.
    let unreadable = |needs_administrator_rights| ProfilesUnreadable {
        reason: r"C:\ProgramData\GPUTuner2\profiles.json: CreateFileW failed (0x80070005)".into(),
        needs_administrator_rights,
    };
    // For want of rights, in a service that has none: the client is told
    // that, and nothing of the cause.
    let (code, message) = unreadable_failure(&unreadable(true), Some(&facts(false)));
    assert_eq!(code, ErrorCode::ServiceNotElevated);
    assert_eq!(message, PROFILES_NEED_RIGHTS);
    for detail in ["CreateFileW", "0x", "ProgramData"] {
        assert!(!message.contains(detail), "{message}");
    }
    // With those rights, when the service's own token is not known, and
    // when rights would not cure it, the cause is said.
    let others = [
        (unreadable(true), Some(facts(true))),
        (unreadable(true), None),
        (unreadable(false), Some(facts(false))),
    ];
    for (unreadable, service) in others {
        let (code, message) = unreadable_failure(&unreadable, service.as_ref());
        assert_eq!(code, ErrorCode::NotAvailable);
        assert_eq!(message, format!("the stored profiles cannot be read: {}", unreadable.reason));
    }
}

#[test]
fn a_refused_change_to_the_profiles_is_named_in_the_log_and_cannot_take_it_over() {
    let refusal = Refusal::NeedsLevel { required: Access::Tune, held: Access::Read };
    let who = "S-1-5-21-10-20-30-1001";
    let put = json!({ "profile": { "name": "Quiet", "gpu": "g0" } });
    assert_eq!(
        refused_line(who, Method::PutProfile, &put, &refusal),
        format!("tuning: put_profile by {who} on a profile named `Quiet`: refused: {refusal}")
    );
    let delete = json!({ "id": "p-3f9a1c0e5b7d2a41" });
    assert_eq!(
        refused_line(who, Method::DeleteProfile, &delete, &refusal),
        format!(
            "tuning: delete_profile by {who} on the profile p-3f9a1c0e5b7d2a41: refused: {refusal}"
        )
    );
    assert_eq!(
        refused_line(who, Method::Keep, &json!({ "gpu": "g0" }), &refusal),
        format!("tuning: keep by {who} on GPU g0: refused: {refusal}")
    );
    let by_profile = json!({ "gpu": "g0", "profile": "p-3f9a1c0e5b7d2a41" });
    assert_eq!(
        refused_line(who, Method::Apply, &by_profile, &refusal),
        format!(
            "tuning: apply by {who} on GPU g0 (the profile p-3f9a1c0e5b7d2a41): refused: {refusal}"
        )
    );
    // A refused request is not read, so whatever it holds is shown as far
    // as it can be, on one line, and never at length.
    let long = "x".repeat(1_000_000);
    let odd = [
        Value::Null,
        json!({}),
        json!([1, 2]),
        json!({ "profile": 7, "id": 7, "gpu": 7 }),
        json!({ "profile": { "name": long }, "id": long, "gpu": long }),
        json!({ "profile": { "name": "a\nb" }, "id": "p-1\r\nevil", "gpu": "g0\nevil" }),
        json!({ "gpu": "g0", "profile": long }),
    ];
    for params in odd {
        for method in [Method::PutProfile, Method::DeleteProfile, Method::Keep, Method::Apply] {
            let line = refused_line(who, method, &params, &refusal);
            assert!(line.len() < 700, "{} bytes", line.len());
            assert_eq!(line.lines().count(), 1, "{line}");
            assert!(line.contains("refused: not permitted"), "{line}");
        }
    }
    let unnamed = refused_line(who, Method::PutProfile, &json!({}), &refusal);
    assert!(unnamed.contains("on a profile whose name cannot be read"), "{unnamed}");
    let unnamed = refused_line(who, Method::DeleteProfile, &json!({}), &refusal);
    assert!(unnamed.contains("on a profile it did not name"), "{unnamed}");

    // How a stored profile and its state read in a log line.
    let dir = temp_dir("profile-text");
    let engine = tuning_engine(&dir, "g0", &FakeLimit::laptop());
    let quiet = engine.put_profile(&draft("Quiet", "g0", 80_000)).unwrap();
    assert_eq!(profile_text(&quiet), format!("the profile `Quiet` ({})", quiet.id));
    let words: Vec<&str> = gt_core::ProfileState::ALL.into_iter().map(state_words).collect();
    assert_eq!(words, ["untested", "on trial", "kept", "failed", "suspect"]);
    assert!(engine.shutdown_within(std::time::Duration::from_secs(5)));
    drop(engine);
    let _ = std::fs::remove_dir_all(&dir);
}
