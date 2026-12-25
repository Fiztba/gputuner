//! Install when everything goes well: a fresh install, an upgrade over a
//! running service, an install run from the program folder, and the pieces
//! those rest on (the lock file, the names in the program folder).

use std::os::windows::fs::OpenOptionsExt;

use gt_platform::secure_dir::{self, Kind};
use gt_platform::{CLI_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, REMOVE_EXE_NAME, SERVICE_EXE_NAME, WARNING_PREFIX, WINDOW_EXE_NAME};
use gt_svcctl::{StartType, State};

use super::super::env::{desired, wanted_failure_actions, LOCK_FILE_NAME};
use super::super::folders::{self, classify, Entry};
use super::super::install::install;
use super::super::programs;
use super::super::uninstall::uninstall;
use super::super::Progress;
use super::{warnings, Machine, NEW_CLI_BYTES, NEW_PID, NEW_SERVICE_BYTES, OLD_PID};

#[test]
fn a_warning_begins_with_the_prefix_and_its_later_lines_with_two_spaces() {
    let machine = Machine::new("warnlines");
    let env = machine.env();
    let mut progress = Progress::new(env.hooks);
    progress.say("Done.");
    progress.warn("One thing did not go as intended:\n  C:\\a\nTo finish, run:\n  del \"C:\\a\"");
    progress.warn("A second thing.");
    progress.say("Then this:");
    progress.say("  Not part of a warning after a line of progress.");
    let report = progress.into_report();
    let expected = [
        "Done.".to_owned(),
        format!("{WARNING_PREFIX}One thing did not go as intended:"),
        "  C:\\a".to_owned(),
        "  To finish, run:".to_owned(),
        "  del \"C:\\a\"".to_owned(),
        format!("{WARNING_PREFIX}A second thing."),
        "Then this:".to_owned(),
        "  Not part of a warning after a line of progress.".to_owned(),
    ];
    assert_eq!(report.lines, expected);
    // Each line is shown as it is kept.
    assert_eq!(*machine.hooks.said.borrow(), expected);
    assert_eq!(
        warnings(&report.lines),
        [&expected[1..5], &expected[5..6]].map(<[String]>::to_vec)
    );
}

#[test]
fn a_clean_install_upgrade_and_uninstall_with_a_window_say_no_warning() {
    let machine = Machine::new("warnnone");
    std::fs::write(machine.source_dir.join(WINDOW_EXE_NAME), b"window, new build").unwrap();
    let first = install(&machine.env()).unwrap();
    assert!(first.lines.iter().any(|line| line.starts_with("Wrote the Start menu shortcut")));
    // The upgrade over it, the service running.
    let second = install(&machine.env()).unwrap();
    // A build without a window over an install with one: the window stays,
    // as the design intends.
    std::fs::remove_file(machine.source_dir.join(WINDOW_EXE_NAME)).unwrap();
    let third = install(&machine.env()).unwrap();
    assert!(third.lines.iter().any(|line| line.contains("(from an earlier install")));
    // Uninstall from elsewhere, nothing in use: everything goes.
    let mut machine = machine;
    machine.own_exe = machine.source_dir.join(CLI_EXE_NAME);
    let removed = uninstall(&machine.env()).unwrap();
    assert!(!machine.program_dir.exists());
    for report in [first, second, third, removed] {
        assert_eq!(warnings(&report.lines), Vec::<Vec<String>>::new(), "{:#?}", report.lines);
    }
}

#[test]
fn a_fresh_install_runs_the_steps_in_order_and_sets_the_failure_actions_last() {
    let machine = Machine::new("fresh");
    let report = install(&machine.env()).unwrap();

    assert_eq!(
        machine.events(),
        [
            "probe",
            "create_or_rewrite",
            "register_for_safe_mode",
            "start",
            "connect",
            "hello",
            "gpus",
            "set_failure_actions(3 steps)",
            "write_installed_apps_entry",
        ]
    );
    assert_eq!(machine.ways_out.registered.get(), Some(true));
    // The programs are in place, byte for byte, and nothing else is.
    let installed = |name: &str| std::fs::read(machine.program_dir.join(name)).unwrap();
    assert_eq!(installed(SERVICE_EXE_NAME), NEW_SERVICE_BYTES);
    assert_eq!(installed(CLI_EXE_NAME), NEW_CLI_BYTES);
    assert_eq!(installed(REMOVE_EXE_NAME), super::NEW_REMOVE_BYTES);
    assert_eq!(Machine::names_in(&machine.program_dir), super::PROGRAMS_SORTED);
    // Both folders and the installed programs pass the checks they were
    // created to pass.
    secure_dir::check_dir(&machine.program_dir, &machine.trust).unwrap();
    secure_dir::check_dir(&machine.data_dir, &machine.trust).unwrap();
    for name in [SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME] {
        secure_dir::check_file(&machine.program_dir.join(name), &machine.trust).unwrap();
    }
    assert!(Machine::names_in(&machine.data_dir).is_empty());

    // The registration is exactly what install writes, failure actions set.
    let registration = machine.control.registration().unwrap();
    let wanted = desired(&machine.program_dir);
    assert_eq!(registration.differences(&wanted), Vec::<String>::new());
    assert_eq!(registration.failure_actions, Some(wanted_failure_actions()));
    assert_eq!(
        registration.binary_path,
        format!("\"{}\"", machine.program_dir.join(SERVICE_EXE_NAME).display())
    );
    assert_eq!(machine.control.state(), Some(State::Running));

    // One line per step, said as it happened, ending with what is now true.
    assert_eq!(report.lines, *machine.hooks.said.borrow());
    let lines = &report.lines;
    assert!(lines[0].starts_with("Checks passed."), "{lines:#?}");
    let said = machine.said();
    for part in [
        "Created the program folder",
        "Created the data folder",
        "No service is registered yet",
        "Copied gputuner-service.exe, gputuner.exe, gputuner-remove.exe, gputuner-load.exe and gputuner-overlay.exe",
        "Registered the service GPUTuner2Service",
        "Registered the service for Safe Mode: it also starts in Safe Mode, where it removes \
         GPUTuner's override values by itself.",
        &format!("process id {NEW_PID}, version 9.9.9"),
        "Hardware discovery finished: Example GPU",
        "Set the failure actions: restart after 5 s, then after 30 s, then every 5 minutes",
    ] {
        assert!(said.contains(part), "{part:?} missing from:\n{said}");
    }
    let end = &lines[lines.len() - 3..];
    assert_eq!(
        end[0],
        format!(
            "The GPUTuner service is installed and running (version 9.9.9, process id \
             {NEW_PID}). It starts with Windows."
        )
    );
    assert_eq!(end[1], format!("Programs: {}", machine.program_dir.display()));
    assert_eq!(end[2], format!("Data: {}", machine.data_dir.display()));
    // Everything went as intended: no line is a warning.
    assert!(!said.contains(WARNING_PREFIX), "{said}");
}

#[test]
fn an_upgrade_disables_stops_waits_replaces_rewrites_and_starts() {
    let machine = Machine::new("upgrade").with_old_install(State::Running);
    // The old registration was changed by hand: it points somewhere else.
    machine.control.service.borrow_mut().as_mut().unwrap().0.binary_path =
        r"D:\old\gputuner-service.exe --console".to_owned();
    std::fs::write(machine.data_dir.join("baselines.json"), b"{\"kept\":true}").unwrap();

    install(&machine.env()).unwrap();

    assert_eq!(
        machine.events(),
        [
            "probe",
            "set_start_type(disabled)",
            "set_failure_actions(none)",
            "request_stop",
            format!("wait_exit({OLD_PID})").as_str(),
            "create_or_rewrite",
            format!("start(--replaces={OLD_PID})").as_str(),
            "connect",
            "hello",
            "gpus",
            "set_failure_actions(3 steps)",
            "write_installed_apps_entry",
        ]
    );
    // The service's process was opened before the stop was sent: at that
    // moment three events had happened, and "request_stop" is the fourth.
    assert_eq!(machine.hooks.opened.borrow()[0], (OLD_PID, 3));
    let installed = |name: &str| std::fs::read(machine.program_dir.join(name)).unwrap();
    assert_eq!(installed(SERVICE_EXE_NAME), NEW_SERVICE_BYTES);
    assert_eq!(installed(CLI_EXE_NAME), NEW_CLI_BYTES);
    assert_eq!(Machine::names_in(&machine.program_dir), super::PROGRAMS_SORTED);
    // The data folder passed the check and was left alone.
    assert_eq!(std::fs::read(machine.data_dir.join("baselines.json")).unwrap(), b"{\"kept\":true}");
    let registration = machine.control.registration().unwrap();
    assert_eq!(registration.differences(&desired(&machine.program_dir)), Vec::<String>::new());
    assert_eq!(registration.start_type, StartType::Automatic);
    assert_eq!(registration.failure_actions, Some(wanted_failure_actions()));
    let said = machine.said();
    for part in [
        "is registered and running, process id 1000; this is an upgrade",
        "passes the trust check",
        "Stopped the old service (process id 1000); the pipe name is free.",
        "Rewrote the registration of GPUTuner2Service",
        "The service is already registered for Safe Mode: it also starts in Safe Mode",
        "is installed (the registration was rewritten) and running",
    ] {
        assert!(said.contains(part), "{part:?} missing from:\n{said}");
    }
    assert!(!said.contains(WARNING_PREFIX), "{said}");
}

#[test]
fn an_upgrade_registers_the_service_for_safe_mode_when_it_is_missing() {
    let machine = Machine::new("upgradesafe").with_old_install(State::Running);
    // Installed by a build that did not register it.
    machine.ways_out.registered.set(Some(false));
    install(&machine.env()).unwrap();
    let events = machine.events();
    let at = |event: &str| events.iter().position(|e| e == event).unwrap();
    // After the registration is rewritten and before the start.
    assert!(at("create_or_rewrite") < at("register_for_safe_mode"), "{events:?}");
    let start = format!("start(--replaces={OLD_PID})");
    assert!(at("register_for_safe_mode") < at(&start), "{events:?}");
    assert_eq!(machine.ways_out.registered.get(), Some(true));
    assert!(machine.said().contains("\nRegistered the service for Safe Mode: "));
}

#[test]
fn a_service_the_user_had_stopped_is_not_told_that_it_replaces_one() {
    // What was applied went with the user's own stop, and stays off.
    let machine = Machine::new("upgradestopped").with_old_install(State::Stopped);
    install(&machine.env()).unwrap();
    let events = machine.events();
    let starts: Vec<&String> = events.iter().filter(|event| event.starts_with("start")).collect();
    assert_eq!(starts, ["start"], "{events:?}");
}

#[test]
fn a_safe_mode_registration_that_cannot_be_read_is_made_all_the_same() {
    let machine = Machine::new("safeunread");
    machine.ways_out.registered.set(None);
    install(&machine.env()).unwrap();
    assert!(machine.events().contains(&"register_for_safe_mode".to_owned()));
    assert!(machine.said().contains("Registered the service for Safe Mode: "));
}

#[test]
fn a_stop_that_takes_a_while_is_waited_for_and_a_process_that_cannot_be_opened_is_polled() {
    let machine = Machine::new("slowstop").with_old_install(State::Running);
    machine.control.on_stop.set(super::OnStop::StopsAfter(5));
    machine.hooks.process_opens.set(false);
    install(&machine.env()).unwrap();
    let events = machine.events();
    assert_eq!(events.iter().filter(|e| *e == "request_stop").count(), 1, "{events:?}");
    assert!(!events.iter().any(|e| e.starts_with("wait_exit")), "{events:?}");
    assert!(
        events.ends_with(&[
            "set_failure_actions(3 steps)".to_owned(),
            "write_installed_apps_entry".to_owned()
        ]),
        "{events:?}"
    );
}

#[test]
fn a_disabled_service_is_started_again_and_install_says_so() {
    let machine = Machine::new("disabled").with_old_install(State::Stopped);
    machine.control.service.borrow_mut().as_mut().unwrap().0.start_type = StartType::Disabled;
    install(&machine.env()).unwrap();
    assert_eq!(machine.control.registration().unwrap().start_type, StartType::Automatic);
    let said = machine.said();
    assert!(said.contains("The old service was not running"), "{said}");
    assert!(said.contains("was disabled before; it now starts with Windows"), "{said}");
}

#[test]
fn install_run_from_the_program_folder_copies_nothing_and_still_checks_the_service_program() {
    let mut machine = Machine::new("inplace").with_old_install(State::Stopped);
    machine.own_exe = machine.program_dir.join(CLI_EXE_NAME);
    install(&machine.env()).unwrap();
    // The old build is still what is there: nothing was copied over it.
    assert_eq!(
        std::fs::read(machine.program_dir.join(SERVICE_EXE_NAME)).unwrap(),
        b"service program, old build"
    );
    let said = machine.said();
    assert!(said.contains("so nothing is copied"), "{said}");
    assert!(!said.contains("Copied"), "{said}");
    assert_eq!(machine.control.state(), Some(State::Running));

    // A service program that fails the file check is never registered, even
    // though nothing is copied: here it has a second name elsewhere. That
    // is found out by the checks, before the running service is stopped.
    let machine = {
        let mut machine = Machine::new("inplace-bad").with_old_install(State::Running);
        machine.own_exe = machine.program_dir.join(CLI_EXE_NAME);
        machine
    };
    let second_name = machine.source_dir.join("second-name.exe");
    std::fs::hard_link(machine.program_dir.join(SERVICE_EXE_NAME), &second_name).unwrap();
    let error = install(&machine.env()).unwrap_err().to_string();
    assert!(error.starts_with("Step 1 (checks) failed."), "{error}");
    assert!(error.contains("does not pass the file check: it has 2 names"), "{error}");
    assert!(error.ends_with("Nothing was changed."), "{error}");
    assert!(machine.events().is_empty(), "{:?}", machine.events());
    assert_eq!(machine.control.state(), Some(State::Running));

    // The same check stands in step 5, just before the registration, for a
    // file that changed in between and for programs that were copied.
    let env = machine.env();
    let problem = programs::check_installed_service(&env, &machine.program_dir).unwrap_err();
    assert!(problem.contains("does not pass the file check: it has 2 names"), "{problem}");
    assert!(
        problem.contains("Windows would run it as SYSTEM, so it is not registered"),
        "{problem}"
    );
    std::fs::remove_file(&second_name).unwrap();
    programs::check_installed_service(&env, &machine.program_dir).unwrap();
    std::fs::remove_file(machine.program_dir.join(SERVICE_EXE_NAME)).unwrap();
    let problem = programs::check_installed_service(&env, &machine.program_dir).unwrap_err();
    assert!(problem.contains("is not there, so there is nothing to register"), "{problem}");
    // With the service program gone, install from the program folder stops
    // at the checks too.
    let error = install(&env).unwrap_err().to_string();
    assert!(error.starts_with("Step 1 (checks) failed."), "{error}");
    assert!(machine.events().is_empty(), "{:?}", machine.events());
    Machine::let_users_write(&machine.program_dir);
    let problem = programs::check_installed_service(&env, &machine.program_dir).unwrap_err();
    assert!(problem.contains("is not trusted: it can be written by S-1-5-32-545"), "{problem}");
}

#[test]
fn leftovers_of_an_earlier_install_are_removed_at_the_start() {
    let machine = Machine::new("leftovers").with_old_install(State::Stopped);
    for name in ["gputuner-service.exe.new", "gputuner.exe.old.1794000000001", "GPUTUNER.EXE.NEW"] {
        // The last name is the same file as "gputuner.exe.new" on a file
        // system that ignores case; writing it twice is harmless.
        std::fs::write(machine.program_dir.join(name), b"left behind").unwrap();
    }
    install(&machine.env()).unwrap();
    assert_eq!(Machine::names_in(&machine.program_dir), super::PROGRAMS_SORTED);
    assert!(
        machine.said().contains("Removed leftovers of an earlier install"),
        "{}",
        machine.said()
    );
}

#[test]
fn a_program_file_that_is_in_use_is_renamed_aside() {
    let machine = Machine::new("inuse").with_old_install(State::Stopped);
    // A program that is running can be renamed and cannot be replaced. An
    // open handle that shares everything behaves the same way.
    let target = machine.program_dir.join(SERVICE_EXE_NAME);
    let held = std::fs::OpenOptions::new().read(true).share_mode(0x7).open(&target).unwrap();

    install(&machine.env()).unwrap();

    let aside = format!("{SERVICE_EXE_NAME}.old.{}", machine.hooks.now_ms.get());
    assert_eq!(std::fs::read(&target).unwrap(), NEW_SERVICE_BYTES);
    assert_eq!(std::fs::read(machine.program_dir.join(CLI_EXE_NAME)).unwrap(), NEW_CLI_BYTES);
    assert_eq!(
        std::fs::read(machine.program_dir.join(&aside)).unwrap(),
        b"service program, old build"
    );
    let said = machine.said();
    assert!(
        said.contains(&format!(
            "was renamed aside and is removed by a later install or uninstall: {aside}"
        )),
        "{said}"
    );
    // A file in use renamed aside is what the design intends.
    assert!(!said.contains(WARNING_PREFIX), "{said}");
    drop(held);
    // The next install removes it.
    let again = Machine::names_in(&machine.program_dir);
    assert!(again.contains(&aside), "{again:?}");
    machine.control.service.borrow_mut().as_mut().unwrap().1 = super::status(State::Stopped, None);
    install(&machine.env()).unwrap();
    assert_eq!(Machine::names_in(&machine.program_dir), super::PROGRAMS_SORTED);
}

#[test]
fn the_lock_file_keeps_a_second_command_out_and_disappears_when_released() {
    let machine = Machine::new("lock");
    secure_dir::ensure_dir(&machine.program_dir, &machine.trust, Kind::Program).unwrap();
    let env = machine.env();
    let path = machine.program_dir.join(LOCK_FILE_NAME);

    let lock = folders::take_lock(&env, &machine.program_dir).unwrap();
    assert!(path.exists());
    // Created with the protected descriptor of a file in the program folder.
    let error = folders::take_lock(&env, &machine.program_dir).unwrap_err();
    assert!(error.contains("Another 'gputuner service' command is running"), "{error}");
    assert!(error.contains(LOCK_FILE_NAME), "{error}");
    // Nobody else can open it either, not even for reading.
    assert!(std::fs::File::open(&path).is_err());
    // Install itself is kept out while the lock is held, before step 3.
    let error = install(&env).unwrap_err().to_string();
    assert!(error.starts_with("Step 2 (program folder) failed."), "{error}");
    assert!(!machine.data_dir.exists());

    drop(lock);
    assert!(!path.exists(), "the lock file is deleted when it is closed");
    drop(folders::take_lock(&env, &machine.program_dir).unwrap());
    assert!(!path.exists());
    // An install leaves no lock behind either.
    install(&env).unwrap();
    assert!(!path.exists());
}

#[test]
fn names_in_the_program_folder_are_sorted_into_programs_leftovers_and_the_rest() {
    for name in [
        "gputuner.exe",
        "gputuner-service.exe",
        "GPUTuner.EXE",
        "Gputuner-Service.exe",
        "gputuner-remove.exe",
        "GPUTuner-Remove.EXE",
    ] {
        assert_eq!(classify(name), Entry::Program, "{name}");
    }
    assert_eq!(classify("install.lock"), Entry::Lock);
    assert_eq!(classify("INSTALL.LOCK"), Entry::Lock);
    for name in [
        "gputuner.exe.new",
        "gputuner-service.exe.new",
        "gputuner.exe.old.1794000000123",
        "gputuner-service.exe.old.1",
        "GPUTUNER.EXE.OLD.42",
        "gputuner-remove.exe.new",
        "gputuner-remove.exe.old.1794000000123",
    ] {
        assert_eq!(classify(name), Entry::Leftover, "{name}");
    }
    for name in [
        "notes.txt",
        "gputuner.exe.bak",
        "gputuner.exe.old",
        "gputuner.exe.old.",
        "gputuner.exe.old.12a",
        "gputuner.exe.new.exe",
        "gputuner-service.exe.tmp",
        "powrprof.dll",
        "gputuner",
        "",
    ] {
        assert_eq!(classify(name), Entry::Unexpected, "{name}");
    }
}
