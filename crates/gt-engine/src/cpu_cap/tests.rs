//! The pure parts of the cap: what a put-back writes, the words of the log,
//! and the journal file's rules. No power plan is touched.

use gt_core::cpu_cap::{CpuCapIncident, CpuCapIncidentKind};

use super::*;
use crate::tuning::store::{Phase, Versioned};

/// Every class there.
fn all(mhz: ClassCaps) -> PlanCaps {
    PlanCaps::new(mhz, gt_core::cpu_cap::EVERY_CLASS_PRESENT)
}

#[test]
fn a_put_back_writes_only_where_this_apps_value_still_is() {
    let before = [0, 2_500, 0];
    // Every class holds this app's cap: all of it goes back.
    assert_eq!(put_back_target(&all([3_000; 3]), &[3_000], &before), all(before));
    // Somebody changed one class: theirs stays, the rest goes back.
    assert_eq!(put_back_target(&all([3_000, 2_000, 3_000]), &[3_000], &before), all([0, 2_000, 0]));
    // Nothing of this app's is left: nothing changes.
    let theirs = all([2_600; 3]);
    assert_eq!(put_back_target(&theirs, &[3_000], &before), theirs);
    // A second cap that failed half way: both values are this app's.
    assert_eq!(put_back_target(&all([2_000, 3_000, 3_000]), &[3_000, 2_000], &before), all(before));
}

#[test]
fn a_put_back_never_writes_a_class_that_is_absent() {
    let two = [true, true, false];
    let now = PlanCaps::every(3_000, two);
    // An entry of an earlier build holds three numbers; the third is not
    // written back on a Windows without that class.
    let to = put_back_target(&now, &[3_000], &[0, 2_500, 4_000]);
    assert_eq!(to, PlanCaps::new([0, 2_500, 0], two));
    // Only class 0 there.
    let one = [true, false, false];
    let to = put_back_target(&PlanCaps::every(2_000, one), &[2_000], &[0, 0, 0]);
    assert_eq!(to, PlanCaps::new([0; 3], one));
}

#[test]
fn caps_read_plainly() {
    assert_eq!(caps_text(&all([0, 0, 0])), "no cap");
    assert_eq!(caps_text(&all([3_000; 3])), "3000 MHz");
    assert_eq!(caps_text(&all([3_000, 2_500, 0])), "3000 MHz / 2500 MHz / no cap");
    // An absent class is never "no cap".
    let two = [true, true, false];
    assert_eq!(
        caps_text(&PlanCaps::every(3_000, two)),
        "3000 MHz (Windows has no setting for efficiency class 2 here)"
    );
    assert_eq!(
        caps_text(&PlanCaps::new([3_000, 0, 0], two)),
        "3000 MHz / no cap / absent (Windows has no setting for efficiency class 2 here)"
    );
    assert_eq!(
        caps_text(&PlanCaps::every(0, [true, false, false])),
        "no cap (Windows has no setting for efficiency classes 1 and 2 here)"
    );
}

fn entry() -> CapEntry {
    CapEntry {
        plan: "381b4222-f694-41f0-9685-ff5bb260df2e".into(),
        before_mhz: [0, 0, 0],
        applied_mhz: 3_000,
        asked_mhz: None,
        written_mhz: None,
        phase: Phase::Applied,
        applied_at_unix_s: 1_764_050_000,
        boot_session: Some(133_000_000_000_000_000),
        who: "S-1-5-21-1-2-3-1001".into(),
        // Even: a process token is always odd, so no process of the service has it.
        process: 2,
        earlier_mhz: Vec::new(),
    }
}

#[test]
fn the_journal_names_every_field_and_refuses_what_no_cap_could_be() {
    let file = CapFile {
        entry: Some(entry()),
        incident: Some(CpuCapIncident {
            at_unix_s: 1_764_050_100,
            kind: CpuCapIncidentKind::Dropped,
            detail: "somebody else changed it".into(),
        }),
        ..CapFile::default()
    };
    let json = serde_json::to_value(&file).unwrap();
    // Version 2 since 2026-12-03: a value for each class.
    assert_eq!(json["version"], 2);
    let fields: Vec<&str> =
        json["entry"].as_object().unwrap().keys().map(String::as_str).collect();
    for field in [
        "plan",
        "before_mhz",
        "applied_mhz",
        "phase",
        "applied_at_unix_s",
        "boot_session",
        "who",
        "process",
    ] {
        assert!(fields.contains(&field), "{field} is missing from {fields:?}");
    }
    assert_eq!(json["entry"]["phase"], "applied");
    assert_eq!(serde_json::from_value::<CapFile>(json).unwrap(), file);
    assert_eq!(file.flaw(), None);
    assert_eq!(CapFile::default().flaw(), None);

    let flawed = |change: fn(&mut CapEntry)| {
        let mut bad = entry();
        change(&mut bad);
        CapFile { entry: Some(bad), ..CapFile::default() }.flaw()
    };
    assert!(flawed(|e| e.plan = "balanced".into()).unwrap().contains("plan"));
    assert!(flawed(|e| e.before_mhz = [0, 99_999, 0]).unwrap().contains("no frequencies"));
    assert!(flawed(|e| e.applied_mhz = 500).unwrap().contains("500 MHz"));
    assert!(flawed(|e| e.applied_mhz = 30_000).unwrap().contains("30000 MHz"));
    assert!(flawed(|e| e.earlier_mhz = vec![3_000, 500]).unwrap().contains("500 MHz"));
    // The earlier caps are written only when there are any.
    assert!(json_has_no_earlier());
}

/// An entry with no earlier caps has no such field in the file; one with
/// them names them, and reads back.
fn json_has_no_earlier() -> bool {
    let json = serde_json::to_value(entry()).unwrap();
    let mut second = entry();
    second.earlier_mhz = vec![3_500];
    let named = serde_json::to_value(&second).unwrap();
    json.get("earlier_mhz").is_none()
        && named["earlier_mhz"] == serde_json::json!([3_500])
        && serde_json::from_value::<CapEntry>(named).unwrap() == second
        && second.ours() == vec![3_000, 3_500]
}

#[test]
fn an_entry_knows_whether_this_process_wrote_it() {
    let mut mine = entry();
    mine.process = crate::ceiling::process_token();
    assert!(mine.is_this_process());
    assert!(!entry().is_this_process());
}
