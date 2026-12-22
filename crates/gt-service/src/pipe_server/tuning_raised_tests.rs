//! A limit above the factory maximum over a real pipe, on a private pipe
//! name per test (slice 6, part (a)): who may apply one, what a client
//! without the `override` level is answered, what a profile that holds one
//! comes to, the removal of the override while one is applied, and what
//! the log says.
//!
//! The engines have one GPU on the engine crate's fake backend: its
//! controls live in memory, its driver key is a list held in memory, and
//! the ceiling in force is an override journal made up in memory and saved
//! to the test's own temporary folder. Nothing here touches hardware, and
//! no registry value is created, changed or deleted anywhere.

use std::sync::Arc;

use gt_core::{ControlId, ProfileDraft, TuningValues};
use gt_engine::testing::FakeControls;
use gt_ipc::methods as m;
use gt_ipc::ErrorCode;
use serde_json::json;

use super::tuning_power_tests::{record_confirmed, Rig};
use super::tuning_tests::ADMIN_SID;
use super::wire_tests::Server;
use super::Identify;
use crate::testing::{
    administrator, elevated_administrator, raised_engine, temp_dir, unique_gpu,
};

const LIMIT: ControlId = ControlId::PowerLimit;

/// What a client without the `override` level is told for 190 W.
const NEEDS_OVERRIDE: &str = "nothing was applied: the power limit of 190.0 W, above its factory \
    maximum of 175.0 W, is asked for, and a limit above the factory maximum needs an elevated \
    administrator (the `override` access level, held by a terminal opened with \"Run as \
    administrator\"). Up to 175.0 W, the `tune` level is enough.";

impl Rig {
    /// As [`Rig::confirmed_over`], with a power ceiling of this app's in
    /// force on the GPU, as [`raised_engine`] makes it: the factory maximum
    /// of the board power `factory`, raised to `ceiling`. The driver's
    /// reported maximum is whatever `controls` report.
    pub(super) fn raised(
        tag: &str,
        controls: FakeControls,
        confirmed: &[ControlId],
        (factory, ceiling): (u32, u32),
        identify: Arc<Identify>,
    ) -> Self {
        let (dir, gpu) = (temp_dir(tag), unique_gpu(tag));
        record_confirmed(&dir, &gpu, confirmed);
        let engine = raised_engine(&dir, &gpu, &controls, (factory, ceiling));
        Self { dir, gpu, controls, server: Server::start(tag, Some(engine), identify) }
    }

    /// The laptop's controls with the board power maximum reported at
    /// 200 W, the factory maximum at 175 W and a ceiling of 200 W in force.
    fn raised_laptop(tag: &str, identify: Arc<Identify>) -> Self {
        let controls = FakeControls::laptop();
        controls.power_limit().set_range(Some(5_000), Some(150_000), Some(200_000));
        Self::raised(tag, controls, &[], (175_000, 200_000), identify)
    }
}

fn limit(mw: u32) -> TuningValues {
    TuningValues { power_limit_mw: Some(mw), ..TuningValues::default() }
}

#[test]
fn a_tune_client_is_refused_above_the_factory_maximum_with_access_denied() {
    // An administrator who has not elevated: `tune`, and not `override`.
    let rig = Rig::raised_laptop("raised-tune", administrator(ADMIN_SID));
    let gpu = rig.gpu.clone();
    let mut client = rig.server.connect();
    let listed = client.ok::<m::GetControls>(rig.params()).controls;
    let power = listed.iter().find(|control| control.id == LIMIT).unwrap();
    assert_eq!((power.max, power.ceiling), (Some(175_000), Some(200_000)));

    let error = client.refused(m::Apply::NAME, rig.apply(json!({ "power_limit_mw": 190_000 })));
    assert_eq!((error.code, error.message.as_str()), (ErrorCode::AccessDenied, NEEDS_OVERRIDE));
    assert!(rig.controls.writes().is_empty(), "nothing was written");
    // Above the ceiling it is out of range, whoever asks.
    let error = client.refused(m::Apply::NAME, rig.apply(json!({ "power_limit_mw": 201_000 })));
    assert_eq!(error.code, ErrorCode::OutOfRange);
    // At or below the factory maximum `tune` is enough, as before.
    let raw = client.call(m::Apply::NAME, rig.apply(json!({ "power_limit_mw": 175_000 })));
    assert_eq!(raw.outcome.unwrap()["state"]["status"], "applied");
    client.ok::<m::Revert>(rig.params());
    assert_eq!(
        rig.line("(power_limit 190.0 W): not applied"),
        format!(
            "tuning: apply by {ADMIN_SID} to GPU {gpu} (power_limit 190.0 W): not applied: \
             {NEEDS_OVERRIDE} (access_denied)"
        )
    );
    // A profile that holds 190 W is stored with `tune`, and not applied
    // with it; marking it to be applied at start is refused with the
    // access-denied answer, which `override` alone may make.
    let draft = ProfileDraft {
        id: None,
        name: "Raised".into(),
        gpu: Some(rig.id()),
        values: limit(190_000),
        automatic: gt_core::Automatic::NONE,
    };
    let stored = client.ok::<m::PutProfile>(json!({ "profile": draft })).profile;
    let error = client.refused(m::Apply::NAME, json!({ "gpu": gpu, "profile": stored.id }));
    assert_eq!((error.code, error.message.as_str()), (ErrorCode::AccessDenied, NEEDS_OVERRIDE));
    let marked = ProfileDraft { id: Some(stored.id.clone()), automatic: gt_core::Automatic::BOTH, ..draft };
    let error = client.refused(m::PutProfile::NAME, json!({ "profile": marked }));
    assert_eq!(error.code, ErrorCode::AccessDenied);
    assert!(error.message.contains("marking a limit above the factory maximum to be applied automatically needs an elevated administrator"), "{}", error.message);
    assert!(rig.controls.writes().iter().all(|&(_, value)| value <= 175_000), "nothing above");
    drop(client);
    rig.finish();
}

#[test]
fn an_override_client_applies_within_the_ceiling_and_the_log_says_it_is_above() {
    let rig = Rig::raised_laptop("raised-override", elevated_administrator(ADMIN_SID));
    let gpu = rig.gpu.clone();
    let mut client = rig.server.connect();
    let raw = client.call(m::Apply::NAME, rig.apply(json!({ "power_limit_mw": 190_000 })));
    let raw = raw.outcome.unwrap();
    assert_eq!(raw["state"]["status"], "applied");
    assert_eq!((&raw["state"]["applied"], &raw["state"]["before"]), (&json!({ "power_limit_mw": 190_000 }), &json!({ "power_limit_mw": 175_000 })));
    assert_eq!(rig.controls.writes(), [(LIMIT, 190_000)]);
    assert_eq!(
        rig.line("(power_limit 190.0 W): applied"),
        format!(
            "tuning: apply by {ADMIN_SID} to GPU {gpu} (power_limit 190.0 W): applied; before: \
             power_limit 175.0 W; first confirmed write of power_limit on this GPU model and \
             driver; above the factory maximum, with the override level: the power limit of \
             190.0 W, above its factory maximum of 175.0 W"
        )
    );
    let listed = client.ok::<m::GetControls>(rig.params()).controls;
    let power = listed.iter().find(|control| control.id == LIMIT).unwrap();
    assert_eq!((power.applied, power.max, power.ceiling), (Some(190_000), Some(175_000), Some(200_000)));
    // Above the ceiling: out of range for this client too.
    let error = client.refused(m::Apply::NAME, rig.apply(json!({ "power_limit_mw": 201_000 })));
    assert_eq!(error.code, ErrorCode::OutOfRange);

    // The removal puts the limit back first, and the log says so.
    rig.controls.forget_writes();
    let removed = client.ok::<m::RemoveOverride>(rig.params());
    assert_eq!(removed.state.status, gt_core::OverrideStatus::RemovalPending);
    assert_eq!(rig.controls.writes(), [(LIMIT, 175_000)]);
    assert!(client.ok::<m::GetTuningState>(rig.params()).state.applied.is_none());
    let line = rig.line("is put back first");
    assert_eq!(
        line,
        format!(
            "override: remove_override by {ADMIN_SID} on GPU {gpu}: override on GPU {gpu}: \
             {ADMIN_SID} removes the override while the power limit of 190.0 W, above its \
             factory maximum of 175.0 W, is applied, so what is applied is put back first: the \
             power limit of 175.0 W"
        )
    );
    // The ceiling is gone at once.
    let listed = client.ok::<m::GetControls>(rig.params()).controls;
    let power = listed.iter().find(|control| control.id == LIMIT).unwrap();
    assert_eq!((power.max, power.ceiling), (Some(175_000), None));
    drop(client);
    rig.finish();
}

#[test]
fn an_override_client_applies_a_profile_that_holds_a_raised_value() {
    let rig = Rig::raised_laptop("raised-profile", elevated_administrator(ADMIN_SID));
    let gpu = rig.gpu.clone();
    let mut client = rig.server.connect();
    let draft = ProfileDraft {
        id: None,
        name: "Raised".into(),
        gpu: Some(rig.id()),
        values: limit(190_000),
        automatic: gt_core::Automatic::NONE,
    };
    let stored = client.ok::<m::PutProfile>(json!({ "profile": draft })).profile;
    let raw = client.call(m::Apply::NAME, json!({ "gpu": gpu, "profile": stored.id }));
    let raw = raw.outcome.unwrap();
    assert_eq!((raw["state"]["source"].as_str(), raw["state"]["profile"].as_str()), (Some("profile"), Some(stored.id.as_str())));
    assert_eq!(rig.controls.writes(), [(LIMIT, 190_000)]);
    let line = rig.line("applied power_limit 190.0 W");
    assert!(line.contains("; above the factory maximum, with the override level: the power limit of 190.0 W, above its factory maximum of 175.0 W"), "{line}");
    drop(client);
    rig.finish();
}

#[test]
fn on_a_laptop_with_a_platform_controller_the_log_names_the_target_as_well() {
    use gt_engine::testing::FakePlatform;
    use gt_engine::testing::FakeWrite::{Policy, Target};
    let (tag, identify) = ("raised-target", elevated_administrator(ADMIN_SID));
    let controls = FakeControls::laptop();
    controls.power_limit().set_range(Some(5_000), Some(150_000), Some(200_000));
    let platform = FakePlatform::clearing(&controls.power_limit(), 175_000);
    let (dir, gpu) = (temp_dir(tag), unique_gpu(tag));
    record_confirmed(&dir, &gpu, &[LIMIT]);
    let engine = crate::testing::raised_engine_with(
        &dir,
        &gpu,
        &controls,
        (175_000, 200_000),
        Some(&platform),
    );
    let server = Server::start(tag, Some(engine), identify);
    let rig = Rig { dir, gpu, controls, server };
    let gpu = rig.gpu.clone();
    let mut client = rig.server.connect();
    let raw = client.call(m::Apply::NAME, rig.apply(json!({ "power_limit_mw": 180_000 })));
    assert_eq!(raw.outcome.unwrap()["state"]["status"], "applied");
    assert_eq!(platform.order(), [Target(180_000), Policy(180_000)]);
    assert_eq!(
        rig.line("(power_limit 180.0 W): applied"),
        format!(
            "tuning: apply by {ADMIN_SID} to GPU {gpu} (power_limit 180.0 W): applied; before: \
             power_limit 175.0 W; above the factory maximum, with the override level: the power \
             limit of 180.0 W, above its factory maximum of 175.0 W; the platform controller's \
             GPU target 175.0 W -> 180.0 W"
        )
    );
    // The revert: the target back first, then the policy's limit.
    platform.forget_writes();
    client.ok::<m::Revert>(rig.params());
    assert_eq!(platform.order(), [Target(175_000), Policy(175_000)]);
    assert_eq!(platform.target(), Some(175_000));
    // At or below the factory maximum: no target, and the line names none.
    platform.forget_writes();
    client.ok::<m::Apply>(rig.apply(json!({ "power_limit_mw": 170_000 })));
    assert_eq!(platform.order(), [Policy(170_000)]);
    let line = rig.line("(power_limit 170.0 W): applied");
    assert!(!line.contains("GPU target"), "{line}");
    client.ok::<m::Revert>(rig.params());
    drop(client);
    rig.finish();
}
