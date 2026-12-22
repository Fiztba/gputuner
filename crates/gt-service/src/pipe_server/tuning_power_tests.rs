//! The power limit and the platform power budget over a real pipe, on a
//! private pipe name per test: what `get_controls` lists (the wire example,
//! with a current limit beside them), what an `apply` with the two values
//! answers, who may send one, and what the log says. The current limits
//! have their own wire tests in `tuning_current_tests`.
//!
//! The engines have one GPU on the engine crate's fake controls, which live
//! in memory: nothing here touches hardware, and every journal goes to a
//! temporary folder.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use gt_core::{
    CapabilityState, ControlId, GpuError, GpuId, IncidentKind, ProfileState, TuningState,
    TuningStatus,
};
use gt_engine::testing::{identity, FakeControls, FakeLimit};
use gt_engine::tuning::store::{self, Confirmed};
use gt_engine::tuning::JOURNAL_FILE;
use gt_ipc::methods as m;
use gt_ipc::{Access, ErrorCode, Method};
use serde_json::{json, Value};

use super::tuning::refused_line;
use super::tuning_tests::{schema, ADMIN_SID};
use super::wire_tests::Server;
use super::Identify;
use crate::access::Refusal;
use crate::log;
use crate::testing::{
    administrator, controls_engine, power_mw, standard_user, temp_dir, test_trust, unique_gpu,
};

const USER_SID: &str = "S-1-5-21-10-20-30-1001";
const LIMIT: ControlId = ControlId::PowerLimit;
const CORE: ControlId = ControlId::CoreRailCurrentLimit;
const BUDGET: ControlId = ControlId::PlatformEnvelope;

/// A server whose engine has one GPU with fake controls.
pub(super) struct Rig {
    pub dir: PathBuf,
    pub gpu: String,
    pub controls: FakeControls,
    pub server: Server,
}

impl Rig {
    /// Over what the development laptop reports: a temperature limit, a
    /// power limit of 5 to 175 W at 175 W, and a platform power budget of
    /// 305 W whose reported minimum (the controller's GPU target) is 175 W.
    fn laptop(tag: &str, identify: Arc<Identify>) -> Self {
        Self::over(tag, FakeControls::laptop(), identify)
    }

    pub(super) fn over(tag: &str, controls: FakeControls, identify: Arc<Identify>) -> Self {
        Self::confirmed_over(tag, controls, &[], identify)
    }

    /// As [`Rig::over`], with a data folder in which a write of each of
    /// `confirmed` is already recorded as confirmed on this GPU model and
    /// driver: what an earlier run of the service left there.
    pub(super) fn confirmed_over(
        tag: &str,
        controls: FakeControls,
        confirmed: &[ControlId],
        identify: Arc<Identify>,
    ) -> Self {
        let (dir, gpu) = (temp_dir(tag), unique_gpu(tag));
        record_confirmed(&dir, &gpu, confirmed);
        let engine = controls_engine(&dir, &gpu, &controls);
        Self { dir, gpu, controls, server: Server::start(tag, Some(engine), identify) }
    }

    pub(super) fn id(&self) -> GpuId {
        GpuId::new(self.gpu.as_str())
    }

    pub(super) fn params(&self) -> Value {
        json!({ "gpu": self.gpu })
    }

    /// The params of an `apply` with `values` (as the wire has them).
    pub(super) fn apply(&self, values: Value) -> Value {
        json!({ "gpu": self.gpu, "values": values })
    }

    fn both(&self, limit_mw: u32, budget_mw: u32) -> Value {
        self.apply(json!({ "power_limit_mw": limit_mw, "platform_envelope_mw": budget_mw }))
    }

    /// What the hardware holds: the power limit and the platform budget.
    fn held(&self) -> (Option<i64>, Option<i64>) {
        (self.controls.power_limit().current(), self.controls.budget().current())
    }

    /// The one log line about this rig's GPU that contains `part`, without
    /// its time stamp.
    pub(super) fn line(&self, part: &str) -> String {
        line_about(&self.gpu, part)
    }

    pub(super) fn finish(self) {
        self.server.stop();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Records in `dir` a write of each of `confirmed` as confirmed on the model
/// and driver of the GPU `gpu`: what an earlier run of the service left
/// there. Nothing when `confirmed` is empty.
pub(super) fn record_confirmed(dir: &std::path::Path, gpu: &str, confirmed: &[ControlId]) {
    if confirmed.is_empty() {
        return;
    }
    let model = identity(gpu, 0x10de, "1.0");
    let (pci, branch) = (model.pci.as_ref(), model.driver.branch.as_deref());
    let mut record = Confirmed::default();
    for control in confirmed {
        assert!(record.add(pci, branch, *control, 1_763_000_000));
    }
    store::ensure_dir(dir, &test_trust()).unwrap();
    store::save_confirmed(dir, &test_trust(), &record).unwrap();
}

/// The one log line that names `key` (a GPU's or a profile's id of this
/// test's own) and contains `part`, without its time stamp.
pub(super) fn line_about(key: &str, part: &str) -> String {
    let found: Vec<String> =
        log::capture::containing(key).into_iter().filter(|l| l.contains(part)).collect();
    assert_eq!(found.len(), 1, "`{part}`: {found:?}");
    found[0].split_once(" gputuner-service ").unwrap().1.to_owned()
}

#[test]
fn any_client_reads_the_controls_as_the_wire_example_shows_them() {
    // The machine of the example: a power limit of 35 to 140 W at 115 W
    // whose factory maximum of 140 W a power ceiling of 150 W in force
    // raised (the driver reports 150 W), a core rail current limit of 120 A
    // whose writes an earlier run confirmed, no platform power controller,
    // and a memory clock offset of -2000 to +6000 MHz at 0.
    let no_controller = GpuError::not_supported("this machine has no platform power controller");
    let core_rail = FakeLimit::current_limit(CORE, 1, 120_000, 120_000, 120_000);
    let controls = FakeControls::new()
        .with(FakeLimit::laptop())
        .with(FakeLimit::power(35_000, 115_000, 150_000, 115_000))
        .with(core_rail)
        .without(BUDGET, no_controller)
        .with(FakeLimit::laptop_mem_clock());
    // A standard user: read access and nothing more.
    let ceiling = (140_000, 150_000);
    let rig = Rig::raised("power-read", controls, &[CORE], ceiling, standard_user(USER_SID));
    let mut client = rig.server.connect();

    let raw = client.call(m::GetControls::NAME, rig.params()).outcome.unwrap();
    let example = schema("get_controls.response.json");
    assert_eq!(raw["gpu"], rig.gpu.as_str());
    assert_eq!(raw["controls"], example["result"]["controls"], "field for field");

    let listed = client.ok::<m::GetControls>(rig.params()).controls;
    let ids: Vec<ControlId> = listed.iter().map(|control| control.id).collect();
    assert_eq!(ids, [ControlId::GpuTempLimit, LIMIT, CORE, BUDGET, ControlId::MemClockOffset]);
    assert_eq!(listed[1].state, CapabilityState::Unverified);
    assert_eq!((listed[1].max, listed[1].ceiling), (Some(140_000), Some(150_000)));
    assert_eq!(listed[2].state, CapabilityState::Available, "confirmed by the earlier run");
    assert_eq!(
        listed[3].state.reason(),
        Some("this machine has no platform power controller"),
        "the reason as the backend gave it"
    );
    // Reading wrote nothing: not to the hardware, not to the folder.
    assert!(rig.controls.writes().is_empty());
    assert!(!rig.dir.join(JOURNAL_FILE).exists());
    drop(client);
    rig.finish();
}

#[test]
fn a_client_that_holds_tune_applies_and_reverts_both_power_values() {
    // An administrator who has not elevated: `tune`, and not `override`.
    let rig = Rig::laptop("power-apply", administrator(ADMIN_SID));
    let gpu = rig.gpu.clone();
    let mut client = rig.server.connect();

    let listed = client.ok::<m::GetControls>(rig.params()).controls;
    let [_, limit, budget] = &listed[..] else { panic!("three controls: {listed:?}") };
    assert_eq!((limit.min, limit.max, limit.step), (Some(5_000), Some(175_000), Some(1_000)));
    assert_eq!((budget.min, budget.max, budget.step), (Some(175_000), Some(305_000), Some(1_000)));

    let raw = client.call(m::Apply::NAME, rig.both(100_000, 200_000)).outcome.unwrap();
    let both = json!({ "power_limit_mw": 100_000, "platform_envelope_mw": 200_000 });
    let before = json!({ "power_limit_mw": 175_000, "platform_envelope_mw": 305_000 });
    assert_eq!(raw["state"]["status"], "applied");
    assert_eq!((&raw["state"]["applied"], &raw["state"]["before"]), (&both, &before));
    assert_eq!(raw["state"]["source"], "manual");
    assert_eq!(raw["first_confirmed"], json!(["power_limit", "platform_envelope"]));
    // In the fixed order: the power limit first.
    assert_eq!(rig.controls.writes(), [(LIMIT, 100_000), (BUDGET, 200_000)]);
    assert_eq!(rig.held(), (Some(100_000), Some(200_000)));

    // Every client sees what is applied, and the ranges as they are now.
    let listed = client.ok::<m::GetControls>(rig.params()).controls;
    let [_, limit, budget] = &listed[..] else { panic!("three controls: {listed:?}") };
    assert_eq!((limit.state.clone(), limit.applied), (CapabilityState::Available, Some(100_000)));
    assert_eq!((limit.min, limit.max), (Some(5_000), Some(175_000)), "its own range");
    assert_eq!((budget.applied, budget.min, budget.max), (Some(200_000), Some(175_000), Some(305_000)));
    let state = client.ok::<m::GetTuningState>(rig.params()).state;
    assert_eq!(state.status, TuningStatus::Applied);
    assert_eq!(state.applied, Some(power_mw(100_000, 200_000)));

    // Put back in the same order.
    rig.controls.forget_writes();
    let reverted = client.ok::<m::Revert>(rig.params());
    assert_eq!(reverted.restored, power_mw(175_000, 305_000));
    assert_eq!(reverted.state, TuningState::none(rig.id()));
    assert_eq!(rig.controls.writes(), [(LIMIT, 175_000), (BUDGET, 305_000)]);
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));

    // One line for each: the account, the GPU, every value in its unit, and
    // what came of it.
    assert_eq!(
        rig.line("): applied"),
        format!(
            "tuning: apply by {ADMIN_SID} to GPU {gpu} (power_limit 100.0 W, platform_envelope \
             200.0 W): applied; before: power_limit 175.0 W, platform_envelope 305.0 W; first \
             confirmed write of power_limit, platform_envelope on this GPU model and driver"
        )
    );
    assert_eq!(
        rig.line("put back"),
        format!(
            "tuning: revert by {ADMIN_SID} on GPU {gpu}: put back power_limit 175.0 W, \
             platform_envelope 305.0 W"
        )
    );
    drop(client);
    rig.finish();
}

#[test]
fn over_the_wire_the_two_power_controls_do_not_depend_on_each_other() {
    // A platform controller whose GPU target is 100 W, with an envelope of
    // 150 W in force: below the power limit's own range.
    let controls = FakeControls::laptop().with(FakeLimit::budget_over(100_000, 150_000));
    controls.power_limit().set_current(120_000);
    let rig = Rig::over("power-apart", controls, administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    let raw = client.call(m::GetControls::NAME, rig.params()).outcome.unwrap();
    let (limit, budget) = (&raw["controls"][1], &raw["controls"][2]);
    assert_eq!((&limit["id"], &limit["min"], &limit["max"]), (&json!("power_limit"), &json!(5_000), &json!(175_000)));
    assert_eq!((&budget["id"], &budget["min"], &budget["max"]), (&json!("platform_envelope"), &json!(100_000), &json!(150_000)));

    // A power limit above the budget in force, alone and with a budget lower
    // still: each is checked in its own range, and both are applied.
    let alone = client.call(m::Apply::NAME, rig.apply(json!({ "power_limit_mw": 170_000 })));
    assert_eq!(alone.outcome.unwrap()["state"]["status"], "applied");
    rig.controls.forget_writes();
    let raw = client.call(m::Apply::NAME, rig.both(175_000, 120_000)).outcome.unwrap();
    let both = json!({ "power_limit_mw": 175_000, "platform_envelope_mw": 120_000 });
    assert_eq!(raw["state"]["applied"], both);
    assert_eq!(rig.controls.writes(), [(LIMIT, 175_000), (BUDGET, 120_000)]);
    assert_eq!(rig.held(), (Some(175_000), Some(120_000)));
    // Put back in the same order.
    rig.controls.forget_writes();
    assert_eq!(client.ok::<m::Revert>(rig.params()).restored, power_mw(120_000, 150_000));
    assert_eq!(rig.controls.writes(), [(LIMIT, 120_000), (BUDGET, 150_000)]);
    drop(client);
    rig.finish();

    // A budget whose minimum is not reported is read-only, and says why.
    let controls = FakeControls::laptop().with(FakeLimit::budget(305_000));
    let rig = Rig::over("power-no-floor", controls, administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    let listed = client.ok::<m::GetControls>(rig.params()).controls;
    let reason = "the lowest platform power budget the platform controller takes is not known, \
                  so it is not changed here";
    assert_eq!((listed[2].state.clone(), listed[2].note.as_deref()), (CapabilityState::ReadOnly, Some(reason)));
    let error = client.refused(m::Apply::NAME, rig.apply(json!({ "platform_envelope_mw": 250_000 })));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert_eq!(error.message, format!("the platform power budget cannot be changed here: {reason}"));
    assert!(rig.controls.writes().is_empty());
    drop(client);
    rig.finish();
}

#[test]
fn a_client_without_tune_cannot_apply_a_power_value() {
    let rig = Rig::laptop("power-refused", standard_user(USER_SID));
    let mut client = rig.server.connect();
    let requests = [
        rig.both(100_000, 200_000),
        rig.apply(json!({ "power_limit_mw": 150_000 })),
        rig.apply(json!({ "platform_envelope_mw": 250_000 })),
    ];
    for params in requests {
        let error = client.refused(m::Apply::NAME, params);
        assert_eq!(error.code, ErrorCode::AccessDenied);
        assert!(error.message.contains("needs the `tune` access level"), "{}", error.message);
    }
    // Nothing was written or journaled, and reading goes on.
    assert!(rig.controls.writes().is_empty());
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    assert!(!rig.dir.join(JOURNAL_FILE).exists());
    assert_eq!(client.ok::<m::GetControls>(rig.params()).controls.len(), 3);
    // The line such a refusal leaves names the values in their unit too.
    let refusal = Refusal::NeedsLevel { required: Access::Tune, held: Access::Read };
    assert_eq!(
        refused_line(USER_SID, Method::Apply, &rig.both(100_000, 200_000), &refusal),
        format!(
            "tuning: apply by {USER_SID} on GPU {} (power_limit 100.0 W, platform_envelope \
             200.0 W): refused: {refusal}",
            rig.gpu
        )
    );
    drop(client);
    rig.finish();
}

#[test]
fn a_refused_power_value_reaches_the_wire_with_its_code_and_writes_nothing() {
    let rig = Rig::laptop("power-errors", administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    let out_of_range = |client: &mut super::wire_tests::Client, params: Value, text: &str| {
        let error = client.refused(m::Apply::NAME, params);
        assert_eq!(error.code, ErrorCode::OutOfRange, "{}", error.message);
        assert_eq!(error.message, text);
    };
    // The budget below the lowest value the platform controller keeps,
    // alone and next to a power limit that is fine: both numbers are named.
    out_of_range(
        &mut client,
        rig.both(100_000, 150_000),
        "150.0 W is outside the 175.0 W to 305.0 W this GPU allows for the platform power budget",
    );
    out_of_range(
        &mut client,
        rig.apply(json!({ "platform_envelope_mw": 174_000 })),
        "174.0 W is outside the 175.0 W to 305.0 W this GPU allows for the platform power budget",
    );
    // The power limit in its own range and on its step.
    out_of_range(
        &mut client,
        rig.apply(json!({ "power_limit_mw": 176_000 })),
        "176.0 W is outside the 5.0 W to 175.0 W this GPU allows for the power limit",
    );
    out_of_range(
        &mut client,
        rig.apply(json!({ "power_limit_mw": 150_500 })),
        "150.5 W is not a whole multiple of 1.0 W, the step of the power limit",
    );
    // Not a value at all.
    for bad in [json!({ "power_limit_mw": -1 }), json!({ "platform_envelope_mw": "250" })] {
        let error = client.refused(m::Apply::NAME, rig.apply(bad.clone()));
        assert_eq!(error.code, ErrorCode::InvalidParams, "{bad}");
    }
    // A control that cannot be written here.
    rig.controls.budget().set_writable(false);
    let error = client.refused(m::Apply::NAME, rig.both(100_000, 200_000));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert_eq!(
        error.message,
        "the platform power budget cannot be changed here: this build has no way to set it on \
         this machine"
    );
    rig.controls.budget().set_writable(true);

    // Nothing was written, nothing journaled, nothing applied.
    assert!(rig.controls.writes().is_empty());
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    assert!(!rig.dir.join(JOURNAL_FILE).exists());
    assert_eq!(client.ok::<m::GetTuningState>(rig.params()).state, TuningState::none(rig.id()));
    // Each attempt left its line, with the values in their unit and the code.
    assert_eq!(
        rig.line("(power_limit 100.0 W, platform_envelope 150.0 W)"),
        format!(
            "tuning: apply by {ADMIN_SID} to GPU {} (power_limit 100.0 W, platform_envelope \
             150.0 W): not applied: 150.0 W is outside the 175.0 W to 305.0 W this GPU allows for \
             the platform power budget (out_of_range)",
            rig.gpu
        )
    );
    assert!(rig.line("(platform_envelope 174.0 W)").ends_with("(out_of_range)"));
    assert!(rig.line("(not_available)").contains("(power_limit 100.0 W, platform_envelope 200.0 W)"));
    drop(client);
    rig.finish();
}

#[test]
fn a_power_limit_that_does_not_read_back_reaches_the_wire_with_both_numbers() {
    let rig = Rig::laptop("power-mismatch", administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    rig.controls.power_limit().next_write_lands_on(120_000);
    let error = client.refused(m::Apply::NAME, rig.both(100_000, 200_000));
    assert_eq!(error.code, ErrorCode::ReadbackMismatch);
    assert_eq!(
        error.message,
        "the power limit was written as 100.0 W but reads back as 120.0 W; it was put back and \
         nothing stays applied"
    );
    // Put back, and the budget, which comes after the limit, was never
    // written.
    assert_eq!(rig.controls.writes(), [(LIMIT, 100_000), (LIMIT, 175_000)]);
    assert_eq!(rig.held(), (Some(175_000), Some(305_000)));
    let state = client.ok::<m::GetTuningState>(rig.params()).state;
    assert_eq!(state.status, TuningStatus::None);
    assert_eq!(state.last_incident.map(|i| i.kind), Some(IncidentKind::ApplyFailed));
    assert!(rig.line("not applied").ends_with("nothing stays applied (readback_mismatch)"));
    // The control is read-only for the rest of this run, and says why.
    let listed = client.ok::<m::GetControls>(rig.params()).controls;
    assert_eq!(listed[1].state, CapabilityState::ReadOnly);
    let error = client.refused(m::Apply::NAME, rig.apply(json!({ "power_limit_mw": 150_000 })));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert!(error.message.contains("a change failed earlier in this run"), "{}", error.message);
    drop(client);
    rig.finish();
}

#[test]
fn a_profile_that_holds_both_power_values_is_stored_applied_and_kept_over_the_wire() {
    let rig = Rig::laptop("power-profile", administrator(ADMIN_SID));
    let gpu = rig.gpu.clone();
    let mut client = rig.server.connect();
    let values = json!({ "power_limit_mw": 100_000, "platform_envelope_mw": 200_000 });
    let draft = |values: &Value| {
        json!({ "profile": {
            "name": "Quiet", "gpu": gpu, "values": values, "automatic": { "mains": false, "battery": false }
        } })
    };
    // A value out of its range is refused like one of an apply.
    let unfit = json!({ "power_limit_mw": 100_000, "platform_envelope_mw": 150_000 });
    let error = client.refused(m::PutProfile::NAME, draft(&unfit));
    assert_eq!(error.code, ErrorCode::OutOfRange);
    assert!(error.message.starts_with("150.0 W is outside the 175.0 W to 305.0 W"), "{}", error.message);

    let stored = client.ok::<m::PutProfile>(draft(&values)).profile;
    assert_eq!(stored.values, power_mw(100_000, 200_000));
    assert_eq!((stored.state, stored.can_apply_automatically), (ProfileState::Untested, true));
    assert!(rig.controls.writes().is_empty(), "storing a profile writes nothing to hardware");
    // The line of a stored profile names the profile, not a GPU.
    assert_eq!(
        line_about(&stored.id, "stored as"),
        format!(
            "tuning: put_profile by {ADMIN_SID} of `Quiet`, a new profile: stored as the profile \
             `Quiet` ({}): power_limit 100.0 W, platform_envelope 200.0 W, untested",
            stored.id
        )
    );

    let applied = client.ok::<m::Apply>(json!({ "gpu": gpu, "profile": stored.id }));
    assert_eq!(applied.state.applied, Some(power_mw(100_000, 200_000)));
    assert_eq!(applied.state.profile.as_deref(), Some(stored.id.as_str()));
    assert_eq!(rig.controls.writes(), [(LIMIT, 100_000), (BUDGET, 200_000)]);
    assert_eq!(
        rig.line("): applied"),
        format!(
            "tuning: apply by {ADMIN_SID} to GPU {gpu} (the profile `Quiet` ({})): applied \
             power_limit 100.0 W, platform_envelope 200.0 W; before: power_limit 175.0 W, \
             platform_envelope 305.0 W; first confirmed write of power_limit, platform_envelope \
             on this GPU model and driver; the profile is now on trial",
            stored.id
        )
    );
    let kept = client.ok::<m::Keep>(rig.params()).profile;
    assert_eq!(kept.state, ProfileState::Kept);
    assert_eq!(client.ok::<m::Revert>(rig.params()).restored, power_mw(175_000, 305_000));
    drop(client);
    rig.finish();
}
