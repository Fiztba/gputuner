//! `uninstall`, `start` and `stop` against the fake machine.

use std::os::windows::fs::OpenOptionsExt;

use gt_platform::{CLI_EXE_NAME, WARNING_PREFIX};
use gt_svcctl::{StartType, State, SvcError};

use super::super::env::Env;
use super::super::startstop::{start, stop};
use super::super::uninstall::uninstall;
use super::super::{ActionError, Report};
use super::{warnings, Machine, OnStart, OnStop, NEW_PID, OLD_PID};

fn message(error: ActionError) -> String {
    match error {
        ActionError::Failed { message, .. } => message,
        other => panic!("{other:?}"),
    }
}

#[test]
fn uninstall_stops_deletes_removes_the_programs_and_keeps_the_data_folder() {
    let machine = Machine::new("uninstall").with_old_install(State::Running);
    std::fs::write(machine.data_dir.join("baselines.json"), b"[\"the record\"]").unwrap();
    for leftover in ["gputuner.exe.new", "gputuner-service.exe.old.1794000000001"] {
        std::fs::write(machine.program_dir.join(leftover), b"left behind").unwrap();
    }

    let report = uninstall(&machine.env()).unwrap();

    assert_eq!(
        machine.events(),
        [
            "probe",
            "set_start_type(disabled)",
            "set_failure_actions(none)",
            "request_stop",
            format!("wait_exit({OLD_PID})").as_str(),
            // Stopped first; the override values and a CPU cap left in
            // the power plan go before the service.
            "remove_own_overrides(GPUTuner2)",
            "put_back_cpu_cap(GPUTuner2)",
            "delete",
            "unregister_for_safe_mode",
            // Where the shortcut goes: the entry under "Installed apps".
            "remove_installed_apps_entry",
        ]
    );
    // Nothing was registered for a restart without --at-restart.
    assert!(machine.at_restart.registered.borrow().is_empty());
    assert_eq!(machine.hooks.opened.borrow()[0], (OLD_PID, 3), "opened before the stop was sent");
    assert_eq!(machine.ways_out.registered.get(), Some(false));
    assert!(machine.control.registration().is_none());
    // The programs, the leftovers, the lock and the folder itself are gone.
    assert!(!machine.program_dir.exists());
    // The data folder and what is in it are untouched.
    assert_eq!(
        std::fs::read(machine.data_dir.join("baselines.json")).unwrap(),
        b"[\"the record\"]"
    );
    let said = machine.said();
    for part in [
        &format!("Stopped the service (process id {OLD_PID}) and deleted the registration"),
        "then the folder",
        "The GPUTuner service is removed; the installed programs are gone.",
        &format!("The data folder {} was kept", machine.data_dir.display()),
        "Removing GPUTuner's override values from the display adapters' registry keys:\n  No \
         override journal is open.\n  No restart of Windows is needed, because nothing was \
         deleted.\n",
        "Removed the service's Safe Mode registration.",
    ] {
        assert!(said.contains(part), "{part:?} missing from:\n{said}");
    }
    assert!(!said.contains("Restart Windows:"), "{said}");
    assert_eq!(report.lines, *machine.hooks.said.borrow());

    // Safe to repeat: nothing is registered and nothing is left to remove;
    // the removal of the override values and the cap's put-back are made
    // again all the same.
    machine.events.borrow_mut().clear();
    uninstall(&machine.env()).unwrap();
    assert_eq!(
        machine.events(),
        [
            "probe",
            "remove_own_overrides(GPUTuner2)",
            "put_back_cpu_cap(GPUTuner2)",
            "remove_installed_apps_entry"
        ]
    );
    assert!(machine.said().contains("The service is not registered for Safe Mode."));
    let said = machine.said();
    assert!(said.contains("The service GPUTuner2Service is not registered."), "{said}");
    assert!(said.contains("There is no program folder"), "{said}");
    assert!(machine.data_dir.join("baselines.json").exists());
}

#[test]
fn uninstall_without_rights_refuses_and_touches_nothing() {
    let machine = Machine::new("uninstallrights").with_old_install(State::Running).without_rights();
    let error = uninstall(&machine.env()).unwrap_err();
    assert_eq!(error.exit_code(), 3);
    assert!(error.to_string().ends_with(" service uninstall"), "{error}");
    assert!(machine.events().is_empty());
    assert_eq!(machine.control.state(), Some(State::Running));
    assert_eq!(Machine::names_in(&machine.program_dir), super::OLD_PROGRAMS_SORTED);
    type Run = for<'a, 'b> fn(&'a Env<'b>) -> Result<Report, ActionError>;
    let others: [(&str, Run); 2] = [("start", start), ("stop", stop)];
    for (action, run) in others {
        let error = run(&machine.env()).unwrap_err();
        assert_eq!(error.exit_code(), 3, "{action}");
        assert!(error.to_string().ends_with(&format!(" service {action}")), "{error}");
    }
    assert!(machine.events().is_empty());
}

#[test]
fn the_refusal_gives_the_command_for_each_terminal_when_the_path_needs_quotes() {
    let mut machine =
        Machine::new("rightsquoted").with_old_install(State::Running).without_rights();
    machine.own_exe = std::path::PathBuf::from(r"C:\Program Files\GPUTuner2\gputuner.exe");
    let error = stop(&machine.env()).unwrap_err();
    assert_eq!(error.exit_code(), 3);
    assert_eq!(
        error.to_string(),
        "'gputuner service stop' needs administrator rights, which this terminal does not have. \
         Nothing was changed.\n\
         Open a terminal as administrator and run:\n  \
         PowerShell:      & 'C:\\Program Files\\GPUTuner2\\gputuner.exe' service stop\n  \
         Command Prompt:  \"C:\\Program Files\\GPUTuner2\\gputuner.exe\" service stop"
    );
    // A program whose own path is unknown still names the command.
    let mut env = machine.env();
    env.own_exe = Err("GetModuleFileNameW failed".to_owned());
    let text = uninstall(&env).unwrap_err().to_string();
    assert!(text.ends_with("and run:\n  gputuner service uninstall"), "{text}");
    assert!(machine.events().is_empty());
}

#[test]
fn uninstall_leaves_a_service_of_that_name_that_is_not_this_apps_alone() {
    let machine = Machine::new("uninstallshared").with_old_install(State::Running);
    {
        let mut service = machine.control.service.borrow_mut();
        let registration = &mut service.as_mut().unwrap().0;
        (registration.service_type, registration.own_process) = (0x20, false);
    }
    let text = message(uninstall(&machine.env()).unwrap_err());
    for part in [
        "does not run in a process of its own (type 0x20)",
        "is not removed",
        "sc.exe delete GPUTuner2Service",
        "Nothing was changed.",
    ] {
        assert!(text.contains(part), "{part:?} missing from: {text}");
    }
    // Asked whether it could be changed, and nothing more: not disabled,
    // not stopped, not deleted, and the programs are where they were.
    assert_eq!(machine.events(), ["probe"]);
    assert_eq!(machine.control.state(), Some(State::Running));
    assert_eq!(Machine::names_in(&machine.program_dir), super::OLD_PROGRAMS_SORTED);
}

#[test]
fn a_registration_that_is_only_marked_for_deletion_is_explained() {
    // Another program has the service open: the delete only marks it.
    let machine = Machine::new("marks").with_old_install(State::Stopped);
    machine.control.delete_only_marks.set(true);
    uninstall(&machine.env()).unwrap();
    let said = machine.said();
    for part in [
        "Windows has only marked it for deletion",
        "another program still has the service open",
        "restarting Windows completes the removal",
        "The GPUTuner service is stopped and marked for deletion; the installed programs are gone.",
    ] {
        assert!(said.contains(part), "{part:?} missing from:\n{said}");
    }
    assert!(!machine.program_dir.exists());

    // Run again while it is still marked: nothing can be changed, the
    // programs are removed all the same, and the same explanation is given.
    let machine = Machine::new("marked2").with_old_install(State::Stopped);
    *machine.control.probe.borrow_mut() = Err(SvcError::MarkedForDeletion);
    uninstall(&machine.env()).unwrap();
    assert_eq!(
        machine.events(),
        [
            "probe",
            "remove_own_overrides(GPUTuner2)",
            "put_back_cpu_cap(GPUTuner2)",
            "unregister_for_safe_mode",
            "remove_installed_apps_entry"
        ]
    );
    assert!(machine.said().contains("was removed earlier."), "{}", machine.said());
    assert!(machine.said().contains("only marked it for deletion"), "{}", machine.said());
    assert!(!machine.program_dir.exists());
}

#[test]
fn uninstall_lists_what_it_could_not_remove_and_the_commands_that_finish_the_job() {
    // Run from the program folder: this program cannot delete itself.
    let mut machine = Machine::new("uninstallself").with_old_install(State::Stopped);
    machine.own_exe = machine.program_dir.join(CLI_EXE_NAME);
    // And an old build that is still running, renamed aside earlier.
    let aside = machine.program_dir.join("gputuner-service.exe.old.1794000000001");
    std::fs::write(&aside, b"still running").unwrap();
    let held = std::fs::OpenOptions::new().read(true).share_mode(0x3).open(&aside).unwrap();

    let report = uninstall(&machine.env()).unwrap();
    drop(held);

    assert!(machine.control.registration().is_none());
    assert_eq!(
        Machine::names_in(&machine.program_dir),
        ["gputuner-service.exe.old.1794000000001", CLI_EXE_NAME]
    );
    let said = machine.said();
    let own = machine.program_dir.join(CLI_EXE_NAME);
    for part in [
        &format!("{WARNING_PREFIX}Left in place"),
        &format!("  {}", own.display()),
        &format!("  {}", aside.display()),
        &format!("  del \"{}\"", own.display()),
        &format!("  del \"{}\"", aside.display()),
        &format!("  rmdir \"{}\"", machine.program_dir.display()),
        "part of the program folder is still there",
    ] {
        assert!(said.contains(part), "{part:?} missing from:\n{said}");
    }
    // Without --at-restart nothing is renamed or registered.
    assert!(machine.at_restart.registered.borrow().is_empty());
    assert!(!said.contains("next restart"), "{said}");
    // One warning, which holds every path and command; the summary that
    // points to it is progress.
    let found = warnings(&report.lines);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert!(found[0].contains(&format!("  rmdir \"{}\"", machine.program_dir.display())));
}

#[test]
fn uninstall_deletes_nothing_in_a_program_folder_that_is_not_trusted_or_not_its_own() {
    let machine = Machine::new("uninstalluntrusted").with_old_install(State::Stopped);
    Machine::let_users_write(&machine.program_dir);
    uninstall(&machine.env()).unwrap();
    assert!(machine.control.registration().is_none(), "the registration is still removed");
    assert_eq!(Machine::names_in(&machine.program_dir), super::OLD_PROGRAMS_SORTED);
    let said = machine.said();
    let untrusted = format!(
        "{WARNING_PREFIX}The program folder {} is not trusted (it can be written by S-1-5-32-545",
        machine.program_dir.display()
    );
    assert!(said.contains(&untrusted), "{said}");
    assert!(said.contains("so nothing in it was deleted"), "{said}");
    assert!(!said.to_lowercase().contains("repair"), "{said}");

    // The folder is judged again right before the programs are removed: one
    // that stopped passing the check while the service was being removed is
    // left exactly as it is.
    let machine = Machine::new("uninstallchanged").with_old_install(State::Running);
    let folder = machine.program_dir.clone();
    *machine.control.during_delete.borrow_mut() =
        Some(Box::new(move || Machine::let_users_write(&folder)));
    uninstall(&machine.env()).unwrap();
    assert!(machine.control.registration().is_none());
    assert_eq!(Machine::names_in(&machine.program_dir), super::OLD_PROGRAMS_SORTED);
    assert!(machine.said().contains("so nothing in it was deleted"), "{}", machine.said());

    // Files install did not put there are never removed, so the folder
    // stays, and that is said.
    let machine = Machine::new("uninstallextra").with_old_install(State::Stopped);
    std::fs::write(machine.program_dir.join("notes.txt"), b"mine").unwrap();
    uninstall(&machine.env()).unwrap();
    assert_eq!(Machine::names_in(&machine.program_dir), ["notes.txt"]);
    let said = machine.said();
    assert!(said.contains(&format!("  rmdir \"{}\"", machine.program_dir.display())), "{said}");
}

#[test]
fn uninstall_that_cannot_stop_the_service_says_what_state_it_is_left_in() {
    let machine = Machine::new("uninstallnostop").with_old_install(State::Running);
    machine.control.on_stop.set(OnStop::Never);
    let text = message(uninstall(&machine.env()).unwrap_err());
    assert!(text.contains("did not stop within 30 s"), "{text}");
    assert!(text.contains("left disabled and registered"), "{text}");
    assert!(!machine.events().contains(&"delete".to_owned()));
    // Nothing was removed while the service might still be running.
    assert_eq!(Machine::names_in(&machine.program_dir), super::OLD_PROGRAMS_SORTED);
}

#[test]
fn start_starts_a_stopped_service_and_reports_the_process() {
    let machine = Machine::new("start").with_old_install(State::Stopped);
    start(&machine.env()).unwrap();
    assert_eq!(machine.events(), ["start"]);
    assert_eq!(machine.said(), format!("The GPUTuner service is running, process id {NEW_PID}."));
    // The lock was taken and released.
    assert_eq!(Machine::names_in(&machine.program_dir), super::OLD_PROGRAMS_SORTED);

    // Already running: nothing is asked of Windows.
    machine.events.borrow_mut().clear();
    start(&machine.env()).unwrap();
    assert!(machine.events().is_empty());
    assert!(machine.said().contains("is already running, process id 4242."), "{}", machine.said());
}

#[test]
fn start_explains_a_missing_disabled_or_failing_service() {
    let machine = Machine::new("startmissing");
    let text = message(start(&machine.env()).unwrap_err());
    assert!(
        text.contains("is not installed") && text.contains("gputuner service install"),
        "{text}"
    );
    assert!(machine.events().is_empty());

    let machine = Machine::new("startdisabled").with_old_install(State::Stopped);
    machine.control.service.borrow_mut().as_mut().unwrap().0.start_type = StartType::Disabled;
    let text = message(start(&machine.env()).unwrap_err());
    assert!(text.contains("is disabled") && text.contains("gputuner service install"), "{text}");

    let machine = Machine::new("startfails").with_old_install(State::Stopped);
    machine.control.on_start.set(OnStart::StopsAgain { win32: 1066, service: 4 });
    let error = start(&machine.env()).unwrap_err();
    assert_eq!(error.exit_code(), 1);
    let text = error.to_string();
    assert!(
        text.contains("service exit code 4 (hardware discovery did not finish in time)"),
        "{text}"
    );
    assert!(text.contains("Nothing serves the pipe"), "{text}");

    let machine = Machine::new("starthangs").with_old_install(State::Stopped);
    machine.control.on_start.set(OnStart::Hangs);
    let text = message(start(&machine.env()).unwrap_err());
    assert!(text.contains("within 60 s; it is start pending, process id 4242"), "{text}");

    // A registration that differs from what install writes is pointed out.
    let machine = Machine::new("startdiffers").with_old_install(State::Stopped);
    machine.control.service.borrow_mut().as_mut().unwrap().0.account =
        "NT AUTHORITY\\LocalService".into();
    start(&machine.env()).unwrap();
    assert!(
        machine.said().contains("its registration is not what install writes"),
        "{}",
        machine.said()
    );
}

#[test]
fn stop_stops_a_running_service_and_leaves_its_registration_alone() {
    let machine = Machine::new("stop").with_old_install(State::Running);
    let before = machine.control.registration().unwrap();
    stop(&machine.env()).unwrap();
    assert_eq!(machine.events(), ["request_stop", format!("wait_exit({OLD_PID})").as_str()]);
    assert_eq!(machine.control.state(), Some(State::Stopped));
    assert_eq!(machine.control.registration().unwrap(), before, "not disabled, actions kept");
    assert!(machine.said().contains(&format!("is stopped (it ran as process {OLD_PID})")));

    // Already stopped: nothing is sent.
    machine.events.borrow_mut().clear();
    stop(&machine.env()).unwrap();
    assert!(machine.events().is_empty());
    assert!(machine.said().contains("is already stopped"), "{}", machine.said());

    let machine = Machine::new("stopmissing");
    let text = message(stop(&machine.env()).unwrap_err());
    assert!(text.contains("is not installed"), "{text}");

    let machine = Machine::new("stopnever").with_old_install(State::Running);
    machine.control.on_stop.set(OnStop::Never);
    let text = message(stop(&machine.env()).unwrap_err());
    assert!(
        text.contains("did not stop within 30 s; it is stop pending, process id 1000"),
        "{text}"
    );
}
