//! The hold's decision, from journals, states and maps made up in memory.
//! Nothing is read or written.

use gt_core::{GpuId, OverrideStatus, TuningState, TuningStatus, TuningValues};

use super::*;
use crate::ceiling::journal::tests::{ceiling_journal, proof_journal};
use crate::ceiling::journal::{Closing, JournalStatus};
use crate::testing::fake_map;

/// The ceiling's journal: 200 W on a factory 175 W, written in the run of
/// Windows 7.
fn journal() -> OverrideJournal {
    ceiling_journal("g0")
}

fn nothing_applied() -> TuningState {
    TuningState::none(GpuId::new("g0"))
}

/// The override `written`, the driver reporting the board power maximum
/// the journal wrote (it has loaded it), nothing applied, and the power
/// limit reading `reading_mw`.
fn inputs<'a>(journal: &'a OverrideJournal, applied: &'a TuningState, reading_mw: i64) -> HoldInputs<'a> {
    let driver_max_mw = journal.board_max_written();
    HoldInputs { journal: Some(journal), status: OverrideStatus::Written, driver_max_mw, applied, reading_mw: Ok(reading_mw), target_mw: None }
}

#[test]
fn a_target_above_the_factory_maximum_is_written_back_before_the_power_limit_is_looked_at() {
    let (journal, applied, map) = (journal(), nothing_applied(), fake_map());
    for reading in [200_000, 175_000, 150_000] {
        let raised = HoldInputs { target_mw: Some(180_000), ..inputs(&journal, &applied, reading) };
        assert_eq!(decide_hold(&raised, Ok(&map)), Hold::Target { target_mw: 180_000, factory_mw: 175_000 });
    }
    // At or below the factory maximum the target is left alone, and the
    // power limit decides as before.
    for target in [175_000, 150_000] {
        let held = HoldInputs { target_mw: Some(target), ..inputs(&journal, &applied, 175_000) };
        assert_eq!(decide_hold(&held, Ok(&map)), Hold::Held { reading_mw: 175_000, factory_mw: 175_000 });
        let above = HoldInputs { target_mw: Some(target), ..inputs(&journal, &applied, 200_000) };
        assert_eq!(decide_hold(&above, Ok(&map)), Hold::Write { reading_mw: 200_000, factory_mw: 175_000 });
    }
    // Never while a power limit is applied, never without a ceiling, and
    // never without a map.
    let mut limited = nothing_applied();
    limited.status = TuningStatus::Applied;
    limited.applied = Some(TuningValues { power_limit_mw: Some(180_000), ..TuningValues::default() });
    let applied_now = HoldInputs { target_mw: Some(180_000), ..inputs(&journal, &limited, 180_000) };
    assert_eq!(decide_hold(&applied_now, Ok(&map)), Hold::Waits("GPUTuner has a power limit applied".into()));
    let gone = HoldInputs { status: OverrideStatus::RemovedExternally, target_mw: Some(180_000), ..inputs(&journal, &applied, 200_000) };
    assert!(matches!(decide_hold(&gone, Ok(&map)), Hold::NoCeiling(_)));
    let unmapped = HoldInputs { target_mw: Some(180_000), ..inputs(&journal, &applied, 200_000) };
    assert!(matches!(decide_hold(&unmapped, Err("x".into())), Hold::Cannot(_)));
}

#[test]
fn a_reading_above_the_factory_maximum_is_written_at_the_factory_maximum() {
    let (journal, applied, map) = (journal(), nothing_applied(), fake_map());
    let hold = decide_hold(&inputs(&journal, &applied, 200_000), Ok(&map));
    assert_eq!(hold, Hold::Write { reading_mw: 200_000, factory_mw: 175_000 });
    // One milliwatt above is above.
    let hold = decide_hold(&inputs(&journal, &applied, 175_001), Ok(&map));
    assert_eq!(hold, Hold::Write { reading_mw: 175_001, factory_mw: 175_000 });
}

#[test]
fn a_reading_at_or_below_the_factory_maximum_is_held_and_nothing_is_written() {
    let (journal, applied, map) = (journal(), nothing_applied(), fake_map());
    for reading in [175_000, 150_000, 5_000] {
        let hold = decide_hold(&inputs(&journal, &applied, reading), Ok(&map));
        assert_eq!(hold, Hold::Held { reading_mw: reading, factory_mw: 175_000 });
    }
}

#[test]
fn the_proof_is_never_held() {
    let (proof, applied, map) = (proof_journal("g0"), nothing_applied(), fake_map());
    let hold = decide_hold(&inputs(&proof, &applied, 200_000), Ok(&map));
    assert_eq!(hold, Hold::NoCeiling("the proof needs no hold: it lowers"));
}

#[test]
fn a_driver_that_has_not_loaded_the_raise_is_not_held() {
    // Replaces "the run of Windows of the write is not held": the hold is
    // tied to what the driver reports (brief P18-S, part D).
    let (journal, applied, map) = (journal(), nothing_applied(), fake_map());
    for driver_max_mw in [Some(175_000), Some(190_000), None] {
        let unloaded = HoldInputs { driver_max_mw, ..inputs(&journal, &applied, 200_000) };
        assert_eq!(decide_hold(&unloaded, Ok(&map)), Hold::NoCeiling("the driver does not report the board power maximum GPUTuner wrote"));
    }
    // A journal that raised no board power maximum holds nothing.
    let mut rails = journal.clone();
    rails.written[0].touches.role = gt_core::PowerPolicyRole::CoreRail;
    assert_eq!(decide_hold(&inputs(&rails, &applied, 200_000), Ok(&map)), Hold::NoCeiling("the override raises no board power maximum"));
}

#[test]
fn values_not_in_the_key_or_a_closed_journal_or_none_are_not_held() {
    let (journal, applied, map) = (journal(), nothing_applied(), fake_map());
    let not_ours = "no ceiling of GPUTuner's is in the key or held by the driver";
    for status in [OverrideStatus::RemovedExternally, OverrideStatus::None, OverrideStatus::Unexpected, OverrideStatus::ReloadFailed, OverrideStatus::Unknown] {
        let other = HoldInputs { status, ..inputs(&journal, &applied, 200_000) };
        assert_eq!(decide_hold(&other, Ok(&map)), Hold::NoCeiling(not_ours), "{status:?}");
    }
    let none = HoldInputs { journal: None, ..inputs(&journal, &applied, 200_000) };
    assert_eq!(decide_hold(&none, Ok(&map)), Hold::NoCeiling("there is no override journal"));
}

#[test]
fn a_removal_pending_with_the_driver_still_holding_the_raise_is_held() {
    let (mut journal, applied, map) = (journal(), nothing_applied(), fake_map());
    journal.status = JournalStatus::RemovalPending { removed_at_unix_s: 1, removed_in_session: Some(7), removed_by: "w".into() };
    let pending = HoldInputs { status: OverrideStatus::RemovalPending, ..inputs(&journal, &applied, 200_000) };
    assert_eq!(decide_hold(&pending, Ok(&map)), Hold::Write { reading_mw: 200_000, factory_mw: 175_000 });
    // Once the driver has loaded again without the values, nothing.
    let let_go = HoldInputs { driver_max_mw: Some(175_000), ..pending.clone() };
    assert!(matches!(decide_hold(&let_go, Ok(&map)), Hold::NoCeiling(_)));
    let _ = Closing::Removed;
}

#[test]
fn a_power_limit_applied_by_this_app_is_left_alone() {
    let (journal, map) = (journal(), fake_map());
    let mut applied = nothing_applied();
    applied.status = TuningStatus::Applied;
    applied.applied = Some(TuningValues { power_limit_mw: Some(160_000), ..TuningValues::default() });
    let hold = decide_hold(&inputs(&journal, &applied, 200_000), Ok(&map));
    assert_eq!(hold, Hold::Waits("GPUTuner has a power limit applied".into()));
    // Something else applied is no power limit: the hold runs.
    applied.applied = Some(TuningValues { gpu_temp_limit_mc: Some(80_000), ..TuningValues::default() });
    assert!(matches!(decide_hold(&inputs(&journal, &applied, 200_000), Ok(&map)), Hold::Write { .. }));
    // What is applied is not known: it cannot run.
    applied.status = TuningStatus::Unknown;
    assert!(matches!(decide_hold(&inputs(&journal, &applied, 200_000), Ok(&map)), Hold::Cannot(why) if why.starts_with("what GPUTuner has applied to this GPU is not known")));
}

#[test]
fn without_a_map_the_hold_cannot_run() {
    let (journal, applied) = (journal(), nothing_applied());
    let hold = decide_hold(&inputs(&journal, &applied, 200_000), Err("no firmware image has been given for this GPU yet".into()));
    assert_eq!(hold, Hold::Cannot("there is no map of the firmware image, so there is no factory maximum to hold it at (no firmware image has been given for this GPU yet)".into()));
    // Also when the reading is at the factory maximum: without the map
    // nobody can tell.
    let hold = decide_hold(&inputs(&journal, &applied, 175_000), Err("x".into()));
    assert!(matches!(hold, Hold::Cannot(_)), "{hold:?}");
    // A map without a board power policy.
    let mut map = fake_map();
    map.policies.retain(|policy| policy.role != gt_core::PowerPolicyRole::TotalBoardPower);
    assert!(matches!(decide_hold(&inputs(&journal, &applied, 200_000), Ok(&map)), Hold::Cannot(why) if why.contains("holds no total board power policy")));
}

#[test]
fn a_gpu_that_does_not_answer_waits() {
    let (journal, applied, map) = (journal(), nothing_applied(), fake_map());
    let silent = HoldInputs { reading_mw: Err("could not be read (the driver did not answer)".into()), ..inputs(&journal, &applied, 0) };
    assert_eq!(decide_hold(&silent, Ok(&map)), Hold::Waits("the GPU does not answer: its power limit could not be read (the driver did not answer)".into()));
    // Even without a map: nothing can be done before it answers.
    assert!(matches!(decide_hold(&silent, Err("x".into())), Hold::Waits(_)));
}

#[test]
fn on_trial_and_kept_ceilings_are_held_like_written_ones() {
    let (mut journal, applied, map) = (journal(), nothing_applied(), fake_map());
    journal.check = Some(gt_core::OverrideCheck {
        at_unix_s: 1,
        passed: true,
        text: "passed".into(),
        platform_before: None,
        platform_after: None,
        enforced_limit_mw: None,
    });
    let on_trial = HoldInputs { status: OverrideStatus::OnTrial, ..inputs(&journal, &applied, 200_000) };
    assert!(matches!(decide_hold(&on_trial, Ok(&map)), Hold::Write { .. }));
    journal.kept = Some(crate::ceiling::KeptBy { at_unix_s: 2, by: "MACHINE\\owner".into() });
    let kept = HoldInputs { status: OverrideStatus::Kept, ..inputs(&journal, &applied, 200_000) };
    assert!(matches!(decide_hold(&kept, Ok(&map)), Hold::Write { .. }));
}
