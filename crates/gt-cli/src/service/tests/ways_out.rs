//! The ways out of a power-ceiling override that install, uninstall and
//! status take care of, against the fake machine: the Safe Mode
//! registration (made, kept, undone, refused), uninstall's removal of this
//! app's override values (with values written and with none, finished and
//! not), and what status says. The registry is never touched: the fake
//! [`super::FakeWaysOut`] answers.

use gt_platform::WARNING_PREFIX;
use gt_svcctl::{StartType, State, SvcError};
use serde_json::{json, Value};

use super::super::install::install;
use super::super::safe_mode;
use super::super::status::status;
use super::super::status_json::to_json;
use super::super::status_text::{to_text, SAFE_MODE_LEFT_OVER, SAFE_MODE_MISSING, SAFE_MODE_REGISTERED};
use super::super::uninstall::uninstall;
use super::{failure, warnings, Machine, OLD_PID};
use crate::ceiling::offline::Removal;

/// What the engine reports after deleting one of this app's values in a
/// later run of Windows than the write.
fn removal_with_a_value(complete: bool) -> Removal {
    let mut lines = vec![
        "Deleted romOverride00 = 950625004af4a3080004c0d40100 in the driver key 0001 (NVIDIA \
         GeForce RTX 4070 Laptop GPU)."
            .to_owned(),
        "Override journal override-nvidia_3a2860_3a0.json (GPU nvidia:2860:0): removal pending."
            .to_owned(),
    ];
    if !complete {
        lines.push(
            "Not deleted: romOverride01 = 00 in the driver key 0001: access denied.".to_owned(),
        );
    }
    lines.push(
        "Restart Windows: the graphics driver may still hold the values it loaded until it loads \
         again."
            .to_owned(),
    );
    Removal { lines, restart_needed: true, complete }
}

fn position(events: &[String], event: &str) -> usize {
    events.iter().position(|e| e == event).unwrap_or_else(|| panic!("{event}: {events:?}"))
}

#[test]
fn a_safe_mode_registration_that_fails_stops_install_before_the_start() {
    let machine = Machine::new("safefails");
    *machine.ways_out.register_fails.borrow_mut() = Some("access denied".to_owned());
    let (step, message, aftermath) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, safe_mode::STEP);
    assert_eq!(
        message,
        "The service could not be registered for Safe Mode (access denied). Without that \
         registration it does not start in Safe Mode, and cannot remove an override there."
    );
    assert_eq!(
        aftermath[0],
        "Install stopped before: step 7 (start and verify), step 8 (failure actions), and so \
         before writing the Start menu shortcut (step 9) and writing the entry under Installed \
         apps (step 10)."
    );
    // Nothing of it was made, so nothing is undone; the rest is put back as
    // for any later step.
    let events = machine.events();
    assert!(!events.contains(&"unregister_for_safe_mode".to_owned()), "{events:?}");
    assert!(position(&events, "create_or_rewrite") < position(&events, "register_for_safe_mode"));
    assert!(aftermath.iter().any(|line| line.starts_with("Put back: the service starts with")));
}

#[test]
fn a_later_failure_leaves_a_registration_that_was_there_before() {
    let machine = Machine::new("safekept").with_old_install(State::Running);
    *machine.control.fail.borrow_mut() = Some(("start", SvcError::Other { call: "x", code: 5 }));
    let (step, _, aftermath) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 7 (start and verify)");
    let events = machine.events();
    assert!(!events.contains(&"register_for_safe_mode".to_owned()), "{events:?}");
    assert!(!events.contains(&"unregister_for_safe_mode".to_owned()), "{events:?}");
    assert!(!aftermath.iter().any(|line| line.contains("Safe Mode")), "{aftermath:?}");
    assert_eq!(machine.ways_out.registered.get(), Some(true));
}

#[test]
fn an_upgrade_that_fails_after_registering_for_safe_mode_undoes_it() {
    let machine = Machine::new("safeundo").with_old_install(State::Running);
    machine.ways_out.registered.set(Some(false));
    *machine.control.fail.borrow_mut() = Some(("start", SvcError::Other { call: "x", code: 5 }));
    let (_, _, aftermath) = failure(install(&machine.env()).unwrap_err());
    let events = machine.events();
    let start = position(&events, &format!("start(--replaces={OLD_PID})"));
    assert!(position(&events, "register_for_safe_mode") < start);
    assert!(start < position(&events, "unregister_for_safe_mode"));
    assert_eq!(machine.ways_out.registered.get(), Some(false));
    assert_eq!(
        aftermath[1],
        "Put back: the Safe Mode registration this install made was removed again."
    );
    // An undo that fails says so and names what removes it.
    let machine = Machine::new("safeundofails");
    *machine.control.fail.borrow_mut() = Some(("start", SvcError::Other { call: "x", code: 5 }));
    *machine.ways_out.unregister_fails.borrow_mut() = Some("access denied".to_owned());
    let (_, _, aftermath) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(
        aftermath[1],
        "The Safe Mode registration this install made could not be removed again (access \
         denied). 'gputuner service uninstall' removes it."
    );
}

#[test]
fn uninstall_on_a_machine_with_an_override_written_removes_it_and_asks_for_a_restart() {
    let machine = Machine::new("unoverride").with_old_install(State::Running);
    *machine.ways_out.removal.borrow_mut() = removal_with_a_value(true);
    let report = uninstall(&machine.env()).unwrap();
    let events = machine.events();
    // Stopped, then the values, then the service, then Safe Mode.
    assert!(position(&events, &format!("wait_exit({OLD_PID})")) < position(&events, "delete"));
    let removal = position(&events, "remove_own_overrides(GPUTuner2)");
    assert!(position(&events, "request_stop") < removal, "{events:?}");
    assert!(removal < position(&events, "delete"), "{events:?}");
    assert!(position(&events, "delete") < position(&events, "unregister_for_safe_mode"));
    let said = machine.said();
    let expected = removal_with_a_value(true)
        .lines
        .iter()
        .map(|line| format!("  {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(said.contains(&format!(
        "Removing GPUTuner's override values from the display adapters' registry keys:\n{expected}\n"
    )));
    // The restart is asked for again at the end.
    assert_eq!(
        report.lines.last().unwrap(),
        "Restart Windows: the graphics driver may still hold the override values it loaded \
         until it loads again."
    );
    assert!(said.contains("The GPUTuner service is removed; the installed programs are gone."));
}

#[test]
fn a_removal_that_does_not_finish_keeps_the_service_and_puts_it_back() {
    let machine = Machine::new("unleft").with_old_install(State::Running);
    *machine.ways_out.removal.borrow_mut() = removal_with_a_value(false);
    let (step, message, aftermath) = failure(uninstall(&machine.env()).unwrap_err());
    assert_eq!(step, safe_mode::STEP_REMOVAL);
    assert!(message.starts_with("GPUTuner's override values were not all removed"), "{message}");
    assert!(message.contains("makes a deletion that is owed at its next start"), "{message}");
    let events = machine.events();
    assert!(!events.contains(&"delete".to_owned()), "{events:?}");
    assert!(!events.contains(&"unregister_for_safe_mode".to_owned()), "{events:?}");
    // Put back as install puts it back: starts with Windows, and runs.
    let registration = machine.control.registration().unwrap();
    assert_eq!(registration.start_type, StartType::Automatic);
    assert_eq!(machine.control.state(), Some(State::Running));
    assert!(aftermath.iter().any(|line| line == "Started the service program that is in place."));
    assert_eq!(machine.ways_out.registered.get(), Some(true));
    assert!(machine.program_dir.exists());
}

#[test]
fn without_a_service_a_removal_that_does_not_finish_is_said_and_uninstall_goes_on() {
    let machine = Machine::new("unleftnone");
    *machine.ways_out.removal.borrow_mut() = removal_with_a_value(false);
    let report = uninstall(&machine.env()).unwrap();
    assert_eq!(
        machine.events(),
        [
            "probe",
            "remove_own_overrides(GPUTuner2)",
            "put_back_cpu_cap(GPUTuner2)",
            "remove_installed_apps_entry"
        ]
    );
    // The engine's report lines are progress; the line that says the values
    // are not all gone, with the commands, is the one warning. "Restart
    // Windows" is what the design intends.
    let found = warnings(&report.lines);
    assert_eq!(
        found,
        [[format!(
            "{WARNING_PREFIX}GPUTuner's override values were not all removed: from an \
             administrator terminal, 'gputuner override remove --offline' shows what is left and \
             'gputuner override remove --offline --yes' removes it."
        )]]
    );
    assert!(report.lines.last().unwrap().starts_with("Restart Windows:"));
}

#[test]
fn a_safe_mode_registration_that_cannot_be_removed_is_said() {
    let machine = Machine::new("unsafe").with_old_install(State::Stopped);
    *machine.ways_out.unregister_fails.borrow_mut() = Some("access denied".to_owned());
    let report = uninstall(&machine.env()).unwrap();
    let said = machine.said();
    // A warning, said once: the summary that points to it is progress.
    assert_eq!(
        warnings(&report.lines),
        [[format!(
            "{WARNING_PREFIX}The service's Safe Mode registration could not be removed (access \
             denied). Run 'gputuner service uninstall' again to remove it."
        )]]
    );
    assert!(said.contains("\nThe Safe Mode registration is still there (see above)."));
    // One that cannot be read is removed all the same.
    let machine = Machine::new("unsafeunread").with_old_install(State::Stopped);
    machine.ways_out.registered.set(None);
    uninstall(&machine.env()).unwrap();
    assert!(machine.events().contains(&"unregister_for_safe_mode".to_owned()));
}

#[test]
fn status_says_whether_the_service_is_registered_for_safe_mode() {
    let line = |machine: &Machine| {
        let text = to_text(&status(&machine.env()));
        text.lines().find(|line| line.starts_with("Safe Mode: ")).unwrap().to_owned()
    };
    let machine = Machine::new("stsafe").with_old_install(State::Running);
    assert_eq!(line(&machine), format!("Safe Mode: {SAFE_MODE_REGISTERED}"));
    let json = to_json(&status(&machine.env()));
    assert_eq!(json["registered_for_safe_mode"], json!(true));
    assert_eq!(json["safe_mode_problem"], Value::Null);

    machine.ways_out.registered.set(Some(false));
    assert_eq!(line(&machine), format!("Safe Mode: {SAFE_MODE_MISSING}"));
    assert_eq!(to_json(&status(&machine.env()))["registered_for_safe_mode"], json!(false));

    machine.ways_out.registered.set(None);
    assert_eq!(line(&machine), "Safe Mode: could not be read (the SafeBoot key cannot be read)");
    let json = to_json(&status(&machine.env()));
    assert_eq!(json["registered_for_safe_mode"], Value::Null);
    assert_eq!(json["safe_mode_problem"], "the SafeBoot key cannot be read");

    // A registration left behind by a service that is gone.
    let machine = Machine::new("stsafeleft");
    machine.ways_out.registered.set(Some(true));
    assert_eq!(line(&machine), format!("Safe Mode: {SAFE_MODE_LEFT_OVER}"));
    // Status only reads.
    assert!(machine.events().is_empty(), "{:?}", machine.events());
}
