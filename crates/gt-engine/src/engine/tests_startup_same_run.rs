//! A record of a start-up apply left "in progress" by a run of the service
//! that ended inside its two minutes without settling it (killed, crashed),
//! found by a later start of the service **in the same run of Windows**.
//! The machine evidently did not go down under it, so the boot guard must
//! not trip on it at the next start of Windows; a record from another run of
//! Windows still trips it. On a fake temperature limit; no hardware is
//! touched.

use gt_core::{GpuError, IncidentKind, ProfileState, TuningStatus};

use super::tests_startup::{kept_and_marked, service_run, MONDAY, TUESDAY};
use super::tests_tuning::{id, Rig};
use crate::profiles::store::{StartPhase, START_APPLY_FILE};
use crate::profiles::Settle;

use ProfileState::{Kept, Suspect};

/// The service ends without a word: the engine is gone, nothing is
/// settled, and the driver keeps what was applied (Windows runs on).
fn killed(rig: Rig) -> (std::path::PathBuf, crate::testing::FakeLimit) {
    let Rig { dir, limit, engine } = rig;
    drop(engine);
    (dir, limit)
}

fn has(lines: &[String], text: &str) -> bool {
    lines.iter().any(|line| line.contains(text))
}

/// The auditor's case: the service is killed inside the two minutes and
/// started again in the same run of Windows; its recovery puts the values
/// back and makes the profile suspect; the user applies and keeps it again;
/// Windows is restarted in an orderly way. Until 2026-12-02 the record
/// stayed "in progress" through all of it, and the boot guard tripped at
/// the next start of Windows on a profile the user had just kept.
#[test]
fn a_record_left_in_progress_in_this_run_of_windows_is_settled_and_does_not_trip_the_guard() {
    let (dir, limit, quiet) = kept_and_marked("start-same-run-killed");
    let first = service_run(&dir, &limit, Some(MONDAY));
    assert!(first.start().contains("was applied"));
    let (dir, limit) = killed(first);
    assert_eq!(limit.current(), Some(80_000), "the driver kept the values");

    // The service starts again, in the same run of Windows. Recovery found
    // the values still there with nobody watching them and put them back.
    let second = service_run(&dir, &limit, Some(MONDAY));
    assert_eq!(second.limit.current(), Some(87_000));
    assert_eq!(second.profile(&quiet.id).state, Suspect);
    let writes = second.limit.writes();
    let lines = second.engine.start_up_apply();
    assert!(
        has(&lines, "is recorded as stopped: the run of the service that made it ended before its two minutes were up, in this same run of Windows"),
        "{lines:?}"
    );
    // Recovery made the profile suspect, so it is not applied anyway.
    assert!(has(&lines, "is not applied: it is suspect"), "{lines:?}");
    assert_eq!(second.record(), Some((quiet.id.clone(), MONDAY, StartPhase::Stopped)));
    assert_eq!(second.limit.writes(), writes, "nothing was applied again");
    assert_eq!(second.engine.start_up_applies_pending(), 0, "nothing is owed a settling");
    // The user applies and keeps it again, and Windows is restarted.
    second.apply_profile(&quiet.id);
    second.engine.keep(&id()).unwrap();
    let (dir, limit) = second.stop();

    let tuesday = service_run(&dir, &limit, Some(TUESDAY));
    let line = tuesday.start();
    assert!(line.contains("was applied"), "the guard is clear: {line}");
    assert_eq!(tuesday.profile(&quiet.id).state, Kept);
    tuesday.stop();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The same, where the user does nothing at all: the record is settled at
/// the second start of the service whatever follows.
#[test]
fn the_record_is_settled_at_the_next_start_of_the_service_whatever_the_user_does() {
    let (dir, limit, quiet) = kept_and_marked("start-same-run-idle");
    let first = service_run(&dir, &limit, Some(MONDAY));
    first.start();
    let (dir, limit) = killed(first);
    let second = service_run(&dir, &limit, Some(MONDAY));
    second.engine.start_up_apply();
    // The machine goes down later in this run, for whatever reason, long
    // after the start-up apply's values were put back.
    let Rig { dir, limit, engine } = second;
    drop(engine);
    let tuesday = service_run(&dir, &limit, Some(TUESDAY));
    let line = tuesday.start();
    // Recovery made the profile suspect (left unwatched); the boot guard
    // did not trip on top of it.
    assert!(line.contains("it is suspect"), "{line}");
    assert!(!line.contains("boot guard"), "{line}");
    let incident = tuesday.state().last_incident.map(|incident| incident.kind);
    assert_ne!(incident, Some(IncidentKind::SuspectAtStart));
    assert_eq!(tuesday.profile(&quiet.id).state, Suspect);
    tuesday.finish();
}

/// The boot guard is not weakened: a record left "in progress" in another
/// run of Windows still trips it, even where a service of this run of
/// Windows has been started before the start-up apply is looked at.
#[test]
fn a_record_from_another_run_of_windows_still_trips_the_guard() {
    let (dir, limit, quiet) = kept_and_marked("start-same-run-other");
    let monday = service_run(&dir, &limit, Some(MONDAY));
    monday.start();
    let (dir, limit) = killed(monday);
    limit.set_current(87_000);
    let tuesday = service_run(&dir, &limit, Some(TUESDAY));
    let lines = tuesday.engine.start_up_apply();
    assert!(has(&lines, "the boot guard tripped"), "{lines:?}");
    assert!(!has(&lines, "is recorded as stopped"), "{lines:?}");
    assert_eq!(tuesday.profile(&quiet.id).state, Suspect);
    assert_eq!(tuesday.record(), None);
    tuesday.finish();
}

/// The record's file is held open elsewhere for longer than a save waits:
/// the settling is owed, and written at the next look of the watch.
#[test]
fn a_settling_that_cannot_be_written_is_owed_and_written_at_the_next_look() {
    let (dir, limit, quiet) = kept_and_marked("start-same-run-held");
    let first = service_run(&dir, &limit, Some(MONDAY));
    first.start();
    let (dir, limit) = killed(first);
    let second = service_run(&dir, &limit, Some(MONDAY));
    let held = std::fs::File::open(dir.join(START_APPLY_FILE)).unwrap();
    let lines = second.engine.start_up_apply();
    assert!(has(&lines, "could not be settled as stopped"), "{lines:?}");
    assert!(!has(&lines, "is recorded as stopped"), "{lines:?}");
    assert_eq!(second.engine.start_up_applies_pending(), 1, "owed");
    drop(held);
    assert_eq!(second.record(), Some((quiet.id.clone(), MONDAY, StartPhase::InProgress)));
    let lines = second.engine.write_what_is_behind(true);
    assert!(has(&lines, "is recorded as stopped"), "{lines:?}");
    assert_eq!(second.record(), Some((quiet.id.clone(), MONDAY, StartPhase::Stopped)));
    assert_eq!(second.engine.start_up_applies_pending(), 0);
    second.finish();
}

/// Values gone inside the two minutes (a driver reset) keep the record in
/// progress, for the boot guard, as before: a later start of the service
/// in the same run of Windows does not settle it, since no journal entry of
/// it was left behind for its recovery to find.
#[test]
fn values_gone_inside_the_two_minutes_still_trip_the_guard_after_a_restart_of_the_service() {
    let (dir, limit, quiet) = kept_and_marked("start-same-run-dropped");
    let first = service_run(&dir, &limit, Some(MONDAY));
    first.start();
    first.limit.set_current(87_000);
    let lines = first.engine.settle_start_up_apply(Settle::Survived);
    assert!(has(&lines, "is not recorded as survived"), "{lines:?}");
    assert_eq!(first.engine.check_applied().len(), 1, "the watch closes it as dropped");
    // An orderly stop: nothing is left to settle or put back.
    let (dir, limit) = first.stop();
    let second = service_run(&dir, &limit, Some(MONDAY));
    let lines = second.engine.start_up_apply();
    assert!(has(&lines, "its values were gone before that run ended, so its record stays in progress"), "{lines:?}");
    assert_eq!(second.record(), Some((quiet.id.clone(), MONDAY, StartPhase::InProgress)));
    let (dir, limit) = second.stop();
    let tuesday = service_run(&dir, &limit, Some(TUESDAY));
    assert!(tuesday.start().contains("the boot guard tripped"));
    assert_eq!(tuesday.profile(&quiet.id).state, Suspect);
    tuesday.finish();
}

/// Recovery could not put the values back (the driver refused the write):
/// they are still applied from that start-up apply. The record is then
/// taken up by this run, as if the apply had been made now: its two minutes
/// are counted from nothing, and it is settled as survived when the values
/// are still in place then, or as stopped at a stop or when they are taken
/// away on purpose.
#[test]
fn a_record_whose_values_are_still_applied_is_taken_up_and_settled_by_this_run() {
    for ending in ["survived", "reverted", "stopped"] {
        let (dir, limit, quiet) = kept_and_marked(&format!("start-same-run-up-{ending}"));
        let first = service_run(&dir, &limit, Some(MONDAY));
        first.start();
        let (dir, limit) = killed(first);
        limit.fail_next_writes(1, GpuError::vendor_call("NVAPI", -5));
        let second = service_run(&dir, &limit, Some(MONDAY));
        assert_eq!(second.limit.current(), Some(80_000), "the put-back failed");
        assert_eq!(second.state().status, TuningStatus::Applied);
        let writes = second.limit.writes();
        let lines = second.engine.start_up_apply();
        assert!(
            has(&lines, "is taken up by this run of the service: its values are still applied"),
            "{lines:?}"
        );
        assert_eq!(second.limit.writes(), writes, "nothing was applied again");
        assert_eq!(second.record(), Some((quiet.id.clone(), MONDAY, StartPhase::InProgress)));
        assert_eq!(second.engine.start_up_applies_pending(), 1, "owed a settling");
        let phase = match ending {
            "survived" => {
                let lines = second.engine.settle_start_up_apply(Settle::Survived);
                assert!(has(&lines, "is recorded as survived"), "{lines:?}");
                StartPhase::Survived
            }
            "reverted" => {
                second.engine.revert(&id()).unwrap();
                StartPhase::Stopped
            }
            _ => {
                let lines = second.engine.settle_start_up_apply(Settle::Stopped);
                assert!(has(&lines, "is recorded as stopped"), "{lines:?}");
                StartPhase::Stopped
            }
        };
        assert_eq!(second.record(), Some((quiet.id.clone(), MONDAY, phase)), "{ending}");
        assert_eq!(second.engine.start_up_applies_pending(), 0);
        second.stop();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
