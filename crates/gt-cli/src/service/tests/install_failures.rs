//! Install when something is in the way: no rights, a registration that
//! cannot be used, unexpected files, a pipe name that is still held, a
//! service that does not come up, and a pipe served by someone else. Each
//! test also checks what was left untouched. (An untrusted data folder has
//! its own file, `data_folder.rs`.)

use std::os::windows::fs::OpenOptionsExt;

use gt_platform::pipe_peer::PipePeer;
use gt_platform::secure_dir;
use gt_platform::token::LOCAL_SYSTEM_SID;
use gt_platform::{CLI_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, REMOVE_EXE_NAME, SERVICE_EXE_NAME, SERVICE_LOG_NAME};
use gt_svcctl::{StartType, State, SvcError, TYPE_OWN_PROCESS};

use super::super::env::{wanted_failure_actions, PipeState};
use super::super::install::install;
use super::super::text;
use super::{failure, Machine, OnStart, OnStop, NEW_PID, NEW_SERVICE_BYTES, OLD_PID, STRANGER};

#[test]
fn without_rights_install_refuses_with_the_command_and_touches_nothing() {
    let machine = Machine::new("norights").without_rights();
    let error = install(&machine.env()).unwrap_err();
    assert_eq!(error.exit_code(), 3);
    let text = error.to_string();
    assert!(text.contains("needs administrator rights"), "{text}");
    assert!(text.contains("Nothing was changed."), "{text}");
    // The exact command, with the full path of the program that was run,
    // is the end of the message.
    let commands = text::command_lines(&machine.own_exe, "install");
    assert!(text.ends_with(&format!("and run:\n  {}", commands.join("\n  "))), "{text}");
    assert!(text.contains(&machine.own_exe.display().to_string()), "{text}");
    assert!(text.ends_with(" service install"), "{text}");
    // Nothing was asked of the service control manager, nothing was said,
    // and neither folder was made.
    assert!(machine.events().is_empty(), "{:?}", machine.events());
    assert!(machine.hooks.said.borrow().is_empty());
    assert!(!machine.program_dir.exists() && !machine.data_dir.exists());

    // A token that could not be read counts as having no rights, and so
    // does an elevated token without the Administrators group enabled.
    let mut machine = Machine::new("norights2");
    machine.token = None;
    assert_eq!(install(&machine.env()).unwrap_err().exit_code(), 3);
    let mut machine = Machine::new("norights3");
    machine.token.as_mut().unwrap().administrators_enabled = false;
    assert_eq!(install(&machine.env()).unwrap_err().exit_code(), 3);
    assert!(machine.events().is_empty());
    // SYSTEM has the rights without being elevated.
    let mut machine = Machine::new("system");
    let token = machine.token.as_mut().unwrap();
    (token.is_system, token.is_elevated, token.administrators_enabled) = (true, false, false);
    install(&machine.env()).unwrap();
}

#[test]
fn a_registration_marked_for_deletion_stops_install_before_any_change() {
    let machine = Machine::new("marked").with_old_install(State::Running);
    *machine.control.probe.borrow_mut() = Err(SvcError::MarkedForDeletion);
    let error = install(&machine.env()).unwrap_err();
    assert_eq!(error.exit_code(), 1);
    let (step, message, aftermath) = failure(error);
    assert_eq!(step, "Step 1 (checks)");
    for part in [
        "marked for deletion",
        "Close the Services console",
        "restart Windows",
        "Nothing was changed.",
    ] {
        assert!(message.contains(part), "{part:?} missing from: {message}");
    }
    assert!(aftermath.is_empty());
    assert_eq!(machine.events(), ["probe"]);
    assert_eq!(machine.control.state(), Some(State::Running));
    machine.old_build_is_still_installed();
}

#[test]
fn a_service_of_that_name_that_is_not_an_own_process_service_is_left_alone() {
    let machine = Machine::new("shared").with_old_install(State::Stopped);
    {
        let mut service = machine.control.service.borrow_mut();
        let registration = &mut service.as_mut().unwrap().0;
        (registration.service_type, registration.own_process) = (0x20, false);
    }
    let (step, message, _) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 1 (checks)");
    assert!(message.contains("does not run in a process of its own (type 0x20)"), "{message}");
    assert!(message.contains("sc.exe delete GPUTuner2Service"), "{message}");
    assert_eq!(machine.events(), ["probe"]);
    assert_eq!(machine.control.registration().unwrap().service_type, 0x20);
    assert_ne!(TYPE_OWN_PROCESS, 0x20);
}

#[test]
fn a_source_folder_others_can_write_or_a_missing_program_stops_install() {
    let machine = Machine::new("source");
    Machine::let_users_write(&machine.source_dir);
    let (step, message, _) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 1 (checks)");
    let stage = text::command_lines(&machine.own_exe, "stage");
    for part in [
        "can be written by Users (S-1-5-32-545)",
        "with 'gputuner service stage' from this folder",
        &stage[0],
        "Nothing was changed.",
    ] {
        assert!(message.contains(part), "{part:?} missing from: {message}");
    }
    assert!(!message.contains("only you can write"), "{message}");
    assert!(!message.to_lowercase().contains("repair"), "{message}");
    assert!(machine.events().is_empty() && !machine.program_dir.exists());

    let machine = Machine::new("source2");
    std::fs::remove_file(machine.source_dir.join(SERVICE_EXE_NAME)).unwrap();
    let (_, message, _) = failure(install(&machine.env()).unwrap_err());
    assert!(message.contains("gputuner-service.exe is missing"), "{message}");

}

#[test]
fn programs_with_a_second_name_install_from_a_build_folder() {
    // A build tool gives every program it produces a second name (a hard
    // link). That does not let anyone else change the file, so install runs
    // from such a folder; the installed copies have one name each.
    let machine = Machine::new("source3");
    for name in [SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME] {
        let program = machine.source_dir.join(name);
        std::fs::hard_link(&program, machine.source_dir.join(format!("deps-{name}"))).unwrap();
    }
    install(&machine.env()).unwrap();
    for name in [SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME] {
        let installed = machine.program_dir.join(name);
        assert_eq!(
            std::fs::read(&installed).unwrap(),
            std::fs::read(machine.source_dir.join(name)).unwrap()
        );
        secure_dir::check_file(&installed, &machine.env().trust).unwrap();
    }
}

#[test]
fn an_unexpected_file_in_the_program_folder_stops_install_with_the_list() {
    let machine = Machine::new("unexpected").with_old_install(State::Running);
    std::fs::write(machine.program_dir.join("powrprof.dll"), b"planted").unwrap();
    std::fs::create_dir(machine.program_dir.join("gputuner.exe.new")).unwrap();
    let (step, message, aftermath) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 2 (program folder)");
    assert!(message.contains("gputuner.exe.new, powrprof.dll"), "{message}");
    assert!(message.contains("Remove these entries"), "{message}");
    // What was not done is said: every later step, and that the service
    // and the programs were not touched.
    assert_eq!(
        aftermath,
        [
            "Install stopped before: step 3 (data folder), step 4 (stop the old service), step 5 \
             (programs), step 6 (registration), step 6b (Safe Mode registration), step 7 (start \
             and verify), step 8 (failure actions), and so before writing the Start menu \
             shortcut (step 9) and writing the entry under Installed apps (step 10).",
            "The service, its registration and the installed programs are as they were.",
        ]
    );
    // Nothing was stopped, removed or locked.
    assert_eq!(machine.events(), ["probe"]);
    assert_eq!(machine.control.state(), Some(State::Running));
    assert_eq!(
        Machine::names_in(&machine.program_dir),
        [REMOVE_EXE_NAME, SERVICE_EXE_NAME, CLI_EXE_NAME, "gputuner.exe.new", "powrprof.dll"]
    );

    // A program folder that fails the trust check is not used or changed.
    let machine = Machine::new("untrustedprograms").with_old_install(State::Stopped);
    Machine::let_users_write(&machine.program_dir);
    let (step, message, _) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 2 (program folder)");
    assert!(message.contains("is not trusted: it can be written by S-1-5-32-545"), "{message}");
    assert!(message.contains("An administrator has to remove that folder"), "{message}");
    assert!(!message.to_lowercase().contains("repair"), "{message}");
    machine.old_build_is_still_installed();
}

#[test]
fn a_program_file_that_cannot_even_be_renamed_stops_install_before_the_service_is_stopped() {
    for name in [SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME] {
        let machine = Machine::new(&format!("locked-{name}")).with_old_install(State::Running);
        // Another program has an installed program open for reading and
        // lets nobody delete or rename it meanwhile.
        let target = machine.program_dir.join(name);
        let held = std::fs::OpenOptions::new().read(true).share_mode(0x1).open(&target).unwrap();

        let (step, message, aftermath) = failure(install(&machine.env()).unwrap_err());
        drop(held);
        assert_eq!(step, "Step 2 (program folder)", "{name}");
        assert_eq!(
            message,
            format!(
                "Another program has {} open in a way that keeps it from being replaced. It is \
                 free again when that program closes it or its user signs out. Nothing was \
                 changed.",
                target.display()
            )
        );
        assert_eq!(
            aftermath.last().unwrap(),
            "The service, its registration and the installed programs are as they were."
        );
        // The running service was left alone, and so were the programs:
        // nothing was stopped, written, set aside or left behind.
        assert_eq!(machine.events(), ["probe"], "{name}");
        assert_eq!(machine.control.state(), Some(State::Running));
        machine.old_build_is_still_installed();
        // The look tried again before it gave up: the fake clock moved.
        assert_eq!(gt_svcctl::Clock::now(&machine.clock).as_millis(), 300, "{name}");
    }
    // Once the program lets go, the same install goes through.
    let machine = Machine::new("locked-then-free").with_old_install(State::Running);
    install(&machine.env()).unwrap();
    assert_eq!(std::fs::read(machine.program_dir.join(SERVICE_EXE_NAME)).unwrap(), NEW_SERVICE_BYTES);
}

#[test]
fn a_pipe_name_still_held_after_the_stop_stops_install_and_puts_the_service_back() {
    // Another process takes the name the moment the old service lets go.
    let machine = Machine::new("pipeheld").with_old_install(State::Running);
    let squatter = PipePeer { owner_sid: STRANGER.to_owned(), server_pid: Some(777) };
    *machine.hooks.pipe_once_stopped.borrow_mut() = Some(PipeState::Served(squatter));
    // The app's own writer takes a control character out, so the line is
    // put into the file past it: this is a log something else wrote into.
    secure_dir::append_line(&machine.data_dir, SERVICE_LOG_NAME, &machine.trust, 256 * 1024, "x").unwrap();
    std::fs::write(
        machine.data_dir.join(SERVICE_LOG_NAME),
        "2026-11-11T10:00:00Z gputuner-service stopping \u{1b}[31m(requested)\n",
    )
    .unwrap();

    let (step, message, aftermath) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 4 (stop the old service)");
    for part in
        ["served by process 777 (C:\\Somewhere\\program-777.exe)", STRANGER, "install stops here"]
    {
        assert!(message.contains(part), "{part:?} missing from: {message}");
    }
    // The programs and the registration's program were not touched, and
    // what was taken away for the stop was put back.
    machine.old_build_is_still_installed();
    let events = machine.events();
    let tail: Vec<&str> = events.iter().rev().take(3).rev().map(String::as_str).collect();
    let start = format!("start(--replaces={OLD_PID})");
    assert_eq!(tail, ["set_start_type(automatic)", "set_failure_actions(3 steps)", start.as_str()]);
    assert!(!events.contains(&"create_or_rewrite".to_owned()), "{events:?}");
    let registration = machine.control.registration().unwrap();
    assert_eq!(registration.start_type, StartType::Automatic);
    assert_eq!(registration.failure_actions, Some(wanted_failure_actions()));
    assert_eq!(machine.control.state(), Some(State::Running));
    let report = aftermath.join("\n");
    for part in [
        "Put back: the service starts with Windows",
        "Put back: the failure actions",
        "Started the service program that is in place.",
        &format!("The service is now running, process id {NEW_PID}."),
        "is served by process 777",
        "The end of the service log",
        "gputuner-service stopping ?[31m(requested)",
    ] {
        assert!(report.contains(part), "{part:?} missing from:\n{report}");
    }
    assert!(!report.contains('\u{1b}'), "{report:?}");
}

#[test]
fn a_service_that_will_not_stop_is_reported_with_its_state_and_process_id_after_30_s() {
    let machine = Machine::new("nostop").with_old_install(State::Running);
    machine.control.on_stop.set(OnStop::Never);
    let (step, message, aftermath) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 4 (stop the old service)");
    assert!(
        message.contains(&format!(
            "did not stop within 30 s; it is stop pending, process id {OLD_PID} as last reported"
        )),
        "{message}"
    );
    assert!(message.contains("Nothing ends its process for you"), "{message}");
    // The wait ended at the limit, on the fake clock.
    assert_eq!(gt_svcctl::Clock::now(&machine.clock).as_secs(), 30);
    machine.old_build_is_still_installed();
    assert!(aftermath.join("\n").contains("The service is now stop pending"), "{aftermath:?}");

    // "Stopped" was reported and the process stays: the same limit.
    let machine = Machine::new("noexit").with_old_install(State::Running);
    machine.hooks.process_exits.set(false);
    let (step, message, _) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 4 (stop the old service)");
    assert!(
        message.contains(&format!("its process {OLD_PID} has not exited within 30 s")),
        "{message}"
    );
    machine.old_build_is_still_installed();
}

#[test]
fn step_7_refuses_a_pipe_with_the_wrong_owner_or_the_wrong_server_process() {
    let wrong_owner = PipePeer { owner_sid: STRANGER.to_owned(), server_pid: Some(NEW_PID) };
    let wrong_process = PipePeer { owner_sid: LOCAL_SYSTEM_SID.to_owned(), server_pid: Some(777) };
    let no_process = PipePeer { owner_sid: LOCAL_SYSTEM_SID.to_owned(), server_pid: None };
    for (name, peer) in
        [("owner", wrong_owner), ("process", wrong_process), ("noprocess", no_process)]
    {
        let machine = Machine::new(name);
        *machine.hooks.session_peer.borrow_mut() = Some(Ok(peer.clone()));
        let (step, message, aftermath) = failure(install(&machine.env()).unwrap_err());
        assert_eq!(step, "Step 7 (start and verify)", "{name}");
        assert!(message.contains("nothing was sent to it"), "{name}: {message}");
        assert!(message.contains(&format!("process id {NEW_PID}")), "{name}: {message}");
        if peer.owner_sid == STRANGER {
            assert!(message.contains(STRANGER), "{message}");
        }
        // Connected, looked, and left: no hello, and no failure actions for
        // a service that was never confirmed.
        let events = machine.events();
        assert_eq!(
            events[..5],
            ["probe", "create_or_rewrite", "register_for_safe_mode", "start", "connect"],
            "{name}"
        );
        // The Safe Mode registration this install made is removed again.
        assert!(events.contains(&"unregister_for_safe_mode".to_owned()), "{name}: {events:?}");
        assert!(aftermath.contains(
            &"Put back: the Safe Mode registration this install made was removed again.".to_owned()
        ));
        assert_eq!(machine.ways_out.registered.get(), Some(false));
        assert!(!events.contains(&"hello".to_owned()), "{name}: {events:?}");
        assert!(!events.iter().any(|e| e.starts_with("set_failure_actions")), "{name}: {events:?}");
        assert!(machine
            .control
            .registration()
            .unwrap()
            .failure_actions
            .unwrap()
            .actions
            .is_empty());
        assert!(aftermath.join("\n").contains("The service is now running"), "{aftermath:?}");
    }
    // An owner that cannot be read is refused the same way.
    let machine = Machine::new("unreadable");
    *machine.hooks.session_peer.borrow_mut() = Some(Err("GetSecurityInfo failed".to_owned()));
    let (step, message, _) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 7 (start and verify)");
    assert!(message.contains("could not be read, so nothing was sent to it"), "{message}");
    assert!(!machine.events().contains(&"hello".to_owned()));
}

#[test]
fn a_service_that_stops_again_hangs_or_never_finishes_discovery_fails_step_7() {
    // It stops with its own exit code 2: named, and not retried behind the
    // report, because no failure actions were set for a fresh install.
    let machine = Machine::new("stopsagain");
    machine.control.on_start.set(OnStart::StopsAgain { win32: 1066, service: 2 });
    let (step, message, aftermath) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 7 (start and verify)");
    assert!(
        message.contains("service exit code 2 (the pipe name is held by another process)"),
        "{message}"
    );
    assert!(!machine.events().iter().any(|e| e.starts_with("set_failure_actions")));
    let report = aftermath.join("\n");
    assert!(report.contains("stopped; it last ended with service exit code 2"), "{report}");
    assert!(report.contains("Nothing serves the pipe"), "{report}");
    assert!(report.contains("There is no service log"), "{report}");

    // It never leaves "start pending": 60 s, then the state and process id.
    let machine = Machine::new("hangs");
    machine.control.on_start.set(OnStart::Hangs);
    let (step, message, _) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 7 (start and verify)");
    assert!(
        message.contains(&format!(
            "did not reach \"running\" within 60 s; it is start pending, process id {NEW_PID} as \
             last reported"
        )),
        "{message}"
    );

    // It runs and answers hello, and discovery never finishes: 60 s.
    let machine = Machine::new("nodiscovery");
    machine.hooks.starting_answers.set(u32::MAX);
    let (step, message, _) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 7 (start and verify)");
    assert!(message.contains("did not finish finding the hardware within 60 s"), "{message}");
    assert!(machine.events().contains(&"hello".to_owned()));
    assert!(!machine.events().contains(&"gpus".to_owned()));

    // No answer to hello.
    let machine = Machine::new("nohello");
    *machine.hooks.hello.borrow_mut() = Err("no answer to 'hello' within 5 s".to_owned());
    let (step, message, _) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 7 (start and verify)");
    assert!(message.contains("no answer to 'hello' within 5 s"), "{message}");
}

#[test]
fn a_failed_upgrade_after_the_stop_puts_back_start_type_failure_actions_and_the_service() {
    // The registration cannot be rewritten: the old service comes back.
    let machine = Machine::new("rewritefails").with_old_install(State::Running);
    *machine.control.fail.borrow_mut() =
        Some(("create_or_rewrite", SvcError::Other { call: "ChangeServiceConfigW", code: 1057 }));
    let (step, message, aftermath) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 6 (registration)");
    assert!(message.contains("ChangeServiceConfigW failed with Windows error 1057"), "{message}");
    let events = machine.events();
    let after: Vec<&str> = events
        .iter()
        .skip_while(|e| *e != "create_or_rewrite")
        .skip(1)
        .map(String::as_str)
        .collect();
    // The one that comes back is told too, so that it applies again what
    // it had applied.
    let start = format!("start(--replaces={OLD_PID})");
    assert_eq!(after, ["set_start_type(automatic)", "set_failure_actions(3 steps)", start.as_str()]);
    let registration = machine.control.registration().unwrap();
    assert_eq!(registration.start_type, StartType::Automatic);
    assert_eq!(registration.failure_actions, Some(wanted_failure_actions()));
    assert_eq!(machine.control.state(), Some(State::Running));
    assert!(aftermath.join("\n").contains("Started the service program that is in place."));

    // When even the putting back fails, that is said and nothing is hidden.
    let machine = Machine::new("putbackfails").with_old_install(State::Running);
    machine.control.on_stop.set(OnStop::Never);
    *machine.control.fail.borrow_mut() = Some(("set_start_type", SvcError::AccessDenied));
    let (step, message, _) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 4 (stop the old service)");
    assert!(message.contains("could not be set to disabled"), "{message}");

    // Step 8 failing leaves a running, verified service and says so.
    let machine = Machine::new("actionsfail");
    *machine.control.fail.borrow_mut() = Some(("set_failure_actions", SvcError::AccessDenied));
    let (step, _, aftermath) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 8 (failure actions)");
    assert!(aftermath.join("\n").contains(&format!("now running, process id {NEW_PID}")));
}
