//! Files that fell behind memory are written again
//! ([`Engine::write_what_is_behind`]): the tuning journal after a put-back,
//! the profiles after the safeguard set one aside, and the record of a
//! start-up apply whose values were taken away on purpose. Each test holds
//! the file open, as a reader of this app's or a virus scanner does, for
//! longer than a save waits, so that the save fails; then lets go. Power
//! limits live in memory; no hardware and no registry value is touched.

use std::time::Duration;

use gt_core::ProfileState;

use super::override_after::{OverrideTick, OVERRIDE_CHECK_AFTER};
use super::tests::test_trust;
use super::tests_ceiling::id as ceiling_id;
use super::tests_ceiling_path::{Machine, SATURDAY};
use super::tests_override::TUESDAY as OVERRIDE_TUESDAY;
use super::tests_override_after::{driver_with_max, After};
use super::tests_raised_start::kept_and_marked as raised_kept_and_marked;
use super::tests_startup::{kept_and_marked, service_run, MONDAY, TUESDAY};
use super::tests_tuning::{id, rig};
use crate::profiles::store::{self as profile_store, StartPhase, PROFILES_FILE, START_APPLY_FILE};
use crate::tuning::store::{self as journal_store, JOURNAL_FILE};
use crate::ceiling::journal::journal_file_name;
use crate::ApplyLevel::Override;

/// The one line of `lines`.
fn one(lines: &[String]) -> &str {
    let [line] = lines else { panic!("one line: {lines:?}") };
    line
}

#[test]
fn a_put_back_whose_journal_could_not_be_written_is_written_at_the_next_look() {
    let machine = rig("behind-journal");
    machine.apply(80_000).unwrap();
    let on_disk = || journal_store::load_journal(&machine.dir, &test_trust()).unwrap();
    assert!(on_disk().entry(&id()).is_some());
    // Nothing is behind: nothing is said.
    assert!(machine.engine.write_what_is_behind(false).is_empty());

    let held = std::fs::File::open(machine.dir.join(JOURNAL_FILE)).unwrap();
    machine.engine.revert(&id()).unwrap();
    assert!(!machine.state().is_applied(), "memory says what the hardware holds");
    assert!(on_disk().entry(&id()).is_some(), "the file still says applied");
    // The look: it cannot be written, which is said once for each cause.
    let lines = machine.engine.write_what_is_behind(false);
    let line = one(&lines);
    assert!(line.starts_with("tuning: the journal's file is behind what happened and could not be written ("), "{line}");
    assert!(line.contains("it is tried again at every look and when the service stops"), "{line}");
    assert!(line.contains("takes it for a run that did not end in an orderly way"), "{line}");
    assert!(machine.engine.write_what_is_behind(false).is_empty(), "said once");
    drop(held);
    // The next look writes it, and says so.
    let lines = machine.engine.write_what_is_behind(true);
    assert_eq!(one(&lines), "tuning: the journal's file is written now, and holds what happened again");
    assert!(on_disk().entry(&id()).is_none());
    assert!(machine.engine.write_what_is_behind(false).is_empty());
    // The next start of the service finds nothing left over.
    let (dir, limit) = (machine.dir.clone(), machine.limit.clone());
    drop(machine);
    let next = service_run(&dir, &limit, Some(TUESDAY));
    assert!(next.state().last_incident.is_none(), "{:?}", next.state().last_incident);
    drop(next);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_profile_set_aside_whose_file_could_not_be_written_is_written_at_the_next_look() {
    let mut machine = Machine::new("behind-profiles");
    machine.ceiling_on_trial();
    let raised = raised_kept_and_marked(&machine);
    machine.engine().apply_profile(&ceiling_id(), &raised.id, Override).unwrap();
    let on_disk = |dir: &std::path::Path| {
        let stored = profile_store::load_stored(dir, &test_trust()).unwrap();
        let profile = stored.profiles.into_iter().find(|p| p.id == raised.id).unwrap();
        (profile.state, profile.apply_at_start, stored.override_marks.contains(&raised.id))
    };
    assert_eq!(on_disk(&machine.dir).1, true);

    // The driver is reset; the watch sets the raised limit aside while the
    // profiles' file cannot be written.
    let held = std::fs::File::open(machine.dir.join(PROFILES_FILE)).unwrap();
    machine.limit.drop_own_limit();
    let (dropped, lines) = machine.engine().check_applied_logged();
    assert_eq!(dropped.len(), 1, "{lines:?}");
    let after = machine.profile(&raised.id);
    assert_eq!((after.state, after.apply_at_start), (ProfileState::Suspect, false));
    assert_eq!(on_disk(&machine.dir).1, true, "the file still marks it for start, at the override level");
    assert!(on_disk(&machine.dir).2);
    let lines = machine.engine().write_what_is_behind(false);
    let line = one(&lines);
    assert!(line.starts_with("profiles: the profiles' file is behind what happened and could not be written ("), "{line}");
    assert!(line.contains("with the state and the start mark they had then"), "{line}");
    assert!(machine.engine().write_what_is_behind(false).is_empty(), "said once");
    drop(held);
    let lines = machine.engine().write_what_is_behind(false);
    assert_eq!(one(&lines), "profiles: the profiles' file is written now, and holds what happened again");
    assert_eq!(on_disk(&machine.dir), (ProfileState::Suspect, false, false));
    // So the next start of Windows applies nothing at start.
    machine.engine().settle_start_up_apply(crate::profiles::Settle::Stopped);
    machine.service_start(SATURDAY, 200_000);
    let lines = machine.engine().start_up_apply();
    assert_eq!(lines, ["start-up apply: no profile is marked to be applied at start"]);
}

#[test]
fn a_start_up_apply_taken_away_while_its_record_could_not_be_written_is_settled_at_the_next_look() {
    let (dir, limit, quiet) = kept_and_marked("behind-start-up");
    let monday = service_run(&dir, &limit, Some(MONDAY));
    monday.start();
    let held = std::fs::File::open(dir.join(START_APPLY_FILE)).unwrap();
    // The user puts the values back inside the two minutes.
    monday.engine.revert(&id()).unwrap();
    assert_eq!(monday.record(), Some((quiet.id.clone(), MONDAY, StartPhase::InProgress)));
    assert_eq!(monday.engine.start_up_applies_pending(), 1, "owed a settling as stopped");
    let lines = monday.engine.write_what_is_behind(false);
    let line = one(&lines);
    assert!(line.starts_with("start-up apply: the record of start-up applies is behind what happened and could not be written ("), "{line}");
    assert!(line.contains("the boot guard trips at the next start of Windows on values that were taken away on purpose"), "{line}");
    assert!(monday.engine.write_what_is_behind(false).is_empty(), "said once");
    assert_eq!(monday.engine.start_up_applies_pending(), 1);
    drop(held);
    let lines = monday.engine.write_what_is_behind(false);
    let line = one(&lines);
    assert!(line.contains("is recorded as stopped: its values were taken away on purpose"), "{line}");
    assert_eq!(monday.record(), Some((quiet.id.clone(), MONDAY, StartPhase::Stopped)));
    assert_eq!(monday.engine.start_up_applies_pending(), 0);
    // The boot guard is clear at the next start of Windows.
    let (dir, limit) = monday.stop();
    let tuesday = service_run(&dir, &limit, Some(TUESDAY));
    assert!(tuesday.start().contains("was applied"), "the guard is clear");
    tuesday.stop();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The settling at two minutes meets one that is owed a settling as stopped
/// (no look came in between): it is recorded as stopped, never judged as an
/// apply that did not survive.
#[test]
fn the_two_minutes_settle_an_owed_one_as_stopped() {
    let (dir, limit, quiet) = kept_and_marked("behind-start-up-two-minutes");
    let monday = service_run(&dir, &limit, Some(MONDAY));
    monday.start();
    let held = std::fs::File::open(dir.join(START_APPLY_FILE)).unwrap();
    monday.engine.revert(&id()).unwrap();
    drop(held);
    let lines = monday.engine.settle_start_up_apply(crate::profiles::Settle::Survived);
    let line = one(&lines);
    assert!(line.contains("is recorded as stopped: its values were taken away on purpose"), "{line}");
    assert_eq!(monday.record(), Some((quiet.id.clone(), MONDAY, StartPhase::Stopped)));
    assert_eq!(monday.engine.start_up_applies_pending(), 0);
    monday.stop();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The override journal cannot be written when the service finds itself in
/// the first run of Windows under the values: the first run is not on
/// record, so a crash under them would not be found at the next start.
/// The decision is made again on the watch until the record is written, and
/// the failure is logged once. Until 2026-12-02 it was given up for the run.
#[test]
fn a_first_run_under_an_override_that_could_not_be_recorded_is_recorded_on_the_watch() {
    let mut rig = After::new("behind-first-run");
    rig.ceiling.set_power(Some(driver_with_max(174_000)));
    let file = rig.dir.join(journal_file_name(&ceiling_id()));
    rig.restart_with(OVERRIDE_TUESDAY, vec![rig.whole()]);
    let held = std::fs::File::open(&file).unwrap();
    let lines = rig.engine().override_at_start(false);
    let line = one(&lines);
    assert!(line.contains("this is the first run of Windows under the values GPUTuner wrote, and it could not be recorded: "), "{line}");
    assert!(line.contains("it is tried again on the watch"), "{line}");
    assert_eq!(rig.journal().first_run, None);
    assert_eq!(rig.engine().override_checks_pending(), 0);
    // Tried again at every tick, and said once.
    assert!(rig.tick(1).is_empty(), "said once");
    assert_eq!(rig.journal().first_run, None);
    drop(held);
    let lines = rig.tick(1);
    let line = one(&lines);
    assert!(line.contains("it is recorded as in progress (it could not be recorded at first), and the check that the driver took them is made two minutes from now"), "{line}");
    assert_eq!(rig.journal().first_run.map(|first| first.boot_session), Some(OVERRIDE_TUESDAY));
    assert_eq!(rig.engine().override_checks_pending(), 1);
    assert!(rig.tick(1).is_empty(), "decided once");
}

/// The same, with the file free again before discovery has had its minute:
/// the record is not kept waiting for that minute (until 2026-12-02 it
/// was, and a crash inside it would not have been found at the next start).
/// Nothing else is decided that early.
#[test]
fn a_first_run_that_could_not_be_recorded_is_recorded_before_discovery_has_had_its_minute() {
    let early = |rig: &After| {
        rig.engine().override_tick(OverrideTick {
            waited: Duration::from_secs(1),
            check_after: OVERRIDE_CHECK_AFTER,
            discovery_had_a_minute: false,
        })
    };
    let mut rig = After::new("behind-first-run-early");
    rig.ceiling.set_power(Some(driver_with_max(174_000)));
    let file = rig.dir.join(journal_file_name(&ceiling_id()));
    rig.restart_with(OVERRIDE_TUESDAY, vec![rig.whole()]);
    let held = std::fs::File::open(&file).unwrap();
    assert_eq!(rig.engine().override_at_start(false).len(), 1);
    assert!(early(&rig).is_empty(), "said once");
    assert_eq!(rig.journal().first_run, None);
    drop(held);
    let lines = early(&rig);
    let line = one(&lines);
    assert!(line.contains("it is recorded as in progress (it could not be recorded at first)"), "{line}");
    assert_eq!(rig.journal().first_run.map(|first| first.boot_session), Some(OVERRIDE_TUESDAY));
    assert_eq!(rig.engine().override_checks_pending(), 1);
    assert!(early(&rig).is_empty(), "recorded once");
    // The decision at start that waited is still made at the minute, and
    // finds the first run begun.
    assert!(rig.tick(1).iter().all(|line| !line.contains("recorded as in progress")));
    assert_eq!(rig.engine().override_checks_pending(), 1);
}

/// The settings file is held by another program, with no sharing, at the
/// moment the service starts: the settings in memory start empty. A change
/// of one setting made later is made to what the file holds, not to the
/// empty settings, so that the other setting is not erased without a word.
#[test]
fn a_change_after_a_settings_file_that_could_not_be_read_at_start_keeps_the_other_setting() {
    use std::os::windows::fs::OpenOptionsExt;
    let mut machine = rig("behind-settings");
    let (dir, trust) = (machine.dir.clone(), test_trust());
    machine.engine.use_settings_dir(dir.clone(), trust.clone());
    machine.engine.set_adapter_rating(Some(330_000)).unwrap();
    let file = dir.join(crate::settings_store::SETTINGS_FILE);
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
    machine.engine.use_settings_dir(dir.clone(), trust.clone());
    drop(held);
    assert!(!machine.engine.settings_failures().is_empty(), "the read at start failed");
    assert_eq!(machine.engine.settings().adapter_rating_mw, None);
    assert!(file.exists(), "a file that could not be read is left where it is");
    let after = machine.engine.set_allow_unvalidated_overrides(true).unwrap();
    assert_eq!(after.adapter_rating_mw, Some(330_000), "the stored rating is kept");
    assert!(after.allow_unvalidated_overrides);
    let stored = crate::settings_store::read(&dir, &trust).unwrap().unwrap();
    assert_eq!((stored.adapter_rating_mw, stored.allow_unvalidated_overrides), (Some(330_000), true));
    drop(machine);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The budget's numbers' file is held by another program, with no sharing,
/// at the moment the service starts. Until 2026-12-02 a budget the user had
/// switched on then stayed unavailable, and did not clamp, for the whole
/// run. Now the service's tick reads the file again.
#[test]
fn a_budget_file_that_could_not_be_read_at_start_is_read_at_a_later_tick() {
    use std::os::windows::fs::OpenOptionsExt;
    use super::tests_budget::{budget_engine, START_MS};
    use crate::budget::file::{self as budget_file, BudgetFile, BUDGET_FILE};
    use crate::testing::{FakeLoad, FakePowerPlan};
    let dir = super::tests::temp_dir("behind-budget");
    let stored = BudgetFile { enabled: true, ..BudgetFile::default() };
    budget_file::save(&dir, &test_trust(), &stored).unwrap();
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(dir.join(BUDGET_FILE)).unwrap();
    let (plan, load) = (FakePowerPlan::laptop(), FakeLoad::new());
    let clock = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(START_MS));
    let mut engine = budget_engine(&dir, &plan, &load, &clock);
    assert!(!engine.budget_enabled(), "not known to be on");
    assert!(engine.calibration_tick().is_empty(), "still held: nothing is known");
    drop(held);
    // Tried again every five seconds, not at every tick.
    clock.fetch_add(4_000, std::sync::atomic::Ordering::SeqCst);
    assert!(engine.calibration_tick().is_empty());
    assert!(!engine.budget_enabled());
    clock.fetch_add(1_000, std::sync::atomic::Ordering::SeqCst);
    let lines = engine.calibration_tick();
    assert!(lines[0].contains("budget: the numbers' file, which could not be read when the service started, is read now"), "{lines:?}");
    assert!(lines.iter().any(|line| line.contains("the adapter budget is on")), "{lines:?}");
    assert!(engine.budget_enabled());
    assert!(!engine.calibration_tick().iter().any(|line| line.contains("is read now")), "once");
    engine.shutdown();
    drop(engine);
    let _ = std::fs::remove_dir_all(&dir);
}
