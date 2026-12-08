//! The memory clock offset over a real pipe, on a private pipe name per
//! test: what `get_controls` lists, what an `apply` with an offset answers
//! for a client that holds `tune`, what is refused and with which code, a
//! profile that holds it, and what the log says, every value in signed MHz.
//!
//! The engines have one GPU on the engine crate's fake controls, which live
//! in memory: nothing here touches hardware, and every journal goes to a
//! temporary folder.

use gt_core::{CapabilityState, ControlId, TuningState};
use gt_engine::testing::FakeControls;
use gt_engine::tuning::JOURNAL_FILE;
use gt_ipc::methods as m;
use gt_ipc::ErrorCode;
use serde_json::{json, Value};

use super::tuning_power_tests::Rig;
use super::tuning_tests::ADMIN_SID;
use crate::testing::administrator;

const MEM: ControlId = ControlId::MemClockOffset;

/// A server over what the development laptop reports, with a memory clock
/// offset of -2000 to +6000 MHz at 0.
fn laptop(tag: &str) -> Rig {
    Rig::over(tag, FakeControls::laptop_with_mem_clock(), administrator(ADMIN_SID))
}

/// The params of an `apply` with the offset alone.
fn offset(rig: &Rig, khz: i64) -> Value {
    rig.apply(json!({ "mem_clock_offset_khz": khz }))
}

#[test]
fn a_tune_client_reads_applies_and_reverts_the_offset_and_the_log_says_mhz() {
    let rig = laptop("mem-apply");
    let gpu = rig.gpu.clone();
    let mut client = rig.server.connect();
    let raw = client.call(m::GetControls::NAME, rig.params()).outcome.unwrap();
    let unverified = "not yet confirmed on this GPU model and driver: the first change is a test \
                      that is read back and can be put back";
    assert_eq!(
        raw["controls"][3],
        json!({
            "id": "mem_clock_offset", "state": "unverified", "unit": "kilohertz",
            "min": -2_000_000, "max": 6_000_000, "step": 1_000, "current": 0, "applied": null,
            "reduce_only": false, "note": unverified, "ceiling": null
        })
    );

    let raw = client.call(m::Apply::NAME, offset(&rig, -200_000)).outcome.unwrap();
    assert_eq!(raw["state"]["status"], "applied");
    assert_eq!(raw["state"]["applied"], json!({ "mem_clock_offset_khz": -200_000 }));
    assert_eq!(raw["state"]["before"], json!({ "mem_clock_offset_khz": 0 }));
    assert_eq!(raw["first_confirmed"], json!(["mem_clock_offset"]));
    assert_eq!(rig.controls.writes(), [(MEM, -200_000)]);
    let listed = client.ok::<m::GetControls>(rig.params()).controls;
    let mem = listed.iter().find(|control| control.id == MEM).unwrap();
    assert_eq!((mem.state.clone(), mem.applied, mem.current), (CapabilityState::Available, Some(-200_000), Some(-200_000)));

    rig.controls.forget_writes();
    let reverted = client.call(m::Revert::NAME, rig.params()).outcome.unwrap();
    assert_eq!(reverted["restored"], json!({ "mem_clock_offset_khz": 0 }));
    assert_eq!(rig.controls.writes(), [(MEM, 0)]);
    assert_eq!(client.ok::<m::GetTuningState>(rig.params()).state, TuningState::none(rig.id()));
    assert_eq!(
        rig.line("): applied"),
        format!(
            "tuning: apply by {ADMIN_SID} to GPU {gpu} (mem_clock_offset -200 MHz): applied; \
             before: mem_clock_offset 0 MHz; first confirmed write of mem_clock_offset on this \
             GPU model and driver"
        )
    );
    assert_eq!(
        rig.line("put back"),
        format!("tuning: revert by {ADMIN_SID} on GPU {gpu}: put back mem_clock_offset 0 MHz")
    );
    drop(client);
    rig.finish();
}

#[test]
fn a_refused_offset_reaches_the_wire_with_its_code_and_writes_nothing() {
    let rig = laptop("mem-errors");
    let mut client = rig.server.connect();
    let refused = |client: &mut super::wire_tests::Client, params: Value, code: ErrorCode, text: &str| {
        let error = client.refused(m::Apply::NAME, params);
        assert_eq!((error.code, error.message.as_str()), (code, text));
    };
    refused(
        &mut client,
        offset(&rig, 150_500),
        ErrorCode::OutOfRange,
        "+150.5 MHz is not a whole multiple of 1 MHz, the step of the memory clock offset",
    );
    refused(
        &mut client,
        offset(&rig, 6_001_000),
        ErrorCode::OutOfRange,
        "+6001 MHz is outside the -2000 MHz to +6000 MHz this GPU allows for the memory clock \
         offset",
    );
    for bad in [json!({ "mem_clock_offset_khz": "150000" }), json!({ "mem_clock_offset_khz": 3_000_000_000_i64 })] {
        let error = client.refused(m::Apply::NAME, rig.apply(bad.clone()));
        assert_eq!(error.code, ErrorCode::InvalidParams, "{bad}");
    }
    assert!(rig.controls.writes().is_empty());
    assert!(!rig.dir.join(JOURNAL_FILE).exists());
    assert!(rig.line("(mem_clock_offset +150.5 MHz)").ends_with("(out_of_range)"));
    drop(client);
    rig.finish();
}

#[test]
fn a_profile_with_the_offset_is_stored_applied_and_refused_the_start_up_mark() {
    let rig = laptop("mem-profile");
    let mut client = rig.server.connect();
    let values = json!({ "mem_clock_offset_khz": 150_000 });
    let draft = |apply_at_start: bool| json!({ "profile": {
        "name": "Fast", "gpu": rig.gpu, "values": values, "apply_at_start": apply_at_start
    } });
    let error = client.refused(m::PutProfile::NAME, draft(true));
    assert_eq!(error.code, ErrorCode::InvalidParams);
    assert_eq!(
        error.message,
        "this profile cannot be applied when the service starts: only values that cannot make the \
         GPU unstable, such as a lower temperature limit, are applied at start"
    );
    let stored = client.ok::<m::PutProfile>(draft(false)).profile;
    assert!(!stored.can_apply_at_start);
    assert!(rig.controls.writes().is_empty());
    let applied = client.call(m::Apply::NAME, json!({ "gpu": rig.gpu, "profile": stored.id })).outcome.unwrap();
    assert_eq!(applied["state"]["applied"], values);
    assert_eq!(rig.controls.writes(), [(MEM, 150_000)]);
    assert_eq!(
        super::tuning_power_tests::line_about(&stored.id, "stored as"),
        format!(
            "tuning: put_profile by {ADMIN_SID} of `Fast`, a new profile: stored as the profile \
             `Fast` ({}): mem_clock_offset +150 MHz, untested",
            stored.id
        )
    );
    drop(client);
    rig.finish();
}
