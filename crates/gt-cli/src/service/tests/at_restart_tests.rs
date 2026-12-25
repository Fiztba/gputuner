//! `gputuner service uninstall --at-restart`: what cannot be deleted from
//! the program folder is renamed aside and registered for deletion at the
//! next restart, then the folder; only renamed-aside names are registered;
//! without the option nothing is. Real files under the temp directory; the
//! registration is the fake, which only records the paths.

use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;

use gt_platform::{CLI_EXE_NAME, REMOVE_EXE_NAME, SERVICE_EXE_NAME, SERVICE_NAME, WARNING_PREFIX};
use gt_svcctl::State;

use super::super::folders;
use super::super::uninstall::uninstall_with;
use super::library_tests::Mapped;
use super::{warnings, Machine};

/// No warnings at all.
const NONE: Vec<Vec<String>> = Vec::new();

/// The name `name` is renamed aside to on this machine's fake clock.
fn aside_of(machine: &Machine, name: &str) -> PathBuf {
    machine.program_dir.join(format!("{name}.old.{}", machine.hooks.now_ms.get()))
}

fn registered(machine: &Machine) -> Vec<PathBuf> {
    machine.at_restart.registered.borrow().clone()
}

#[test]
fn the_service_program_can_remove_everything_when_the_other_programs_are_gone() {
    // The service program, started a second time, runs the same uninstall:
    // it stops and deletes the service it is the program of.
    let mut machine = Machine::new("arservice").with_old_install(State::Running);
    for name in [CLI_EXE_NAME, REMOVE_EXE_NAME] {
        let _ = std::fs::remove_file(machine.program_dir.join(name));
    }
    machine.own_exe = machine.program_dir.join(SERVICE_EXE_NAME);
    let report = uninstall_with(&machine.env(), true).unwrap();
    let said = machine.said();
    assert!(said.contains(&format!("deleted the registration of {SERVICE_NAME}")), "{said}");
    let aside = aside_of(&machine, SERVICE_EXE_NAME);
    assert_eq!(registered(&machine), [aside, machine.program_dir.clone()]);
    assert!(said.contains("The GPUTuner service is removed;"), "{said}");
    assert_eq!(warnings(&report.lines), NONE);
}

#[test]
fn run_from_the_program_folder_it_renames_itself_aside_and_registers_that_then_the_folder() {
    let mut machine = Machine::new("arself").with_old_install(State::Stopped);
    machine.own_exe = machine.program_dir.join(CLI_EXE_NAME);
    let report = uninstall_with(&machine.env(), true).unwrap();
    let aside = aside_of(&machine, CLI_EXE_NAME);

    // Renamed aside, untouched, and the only entry left in the folder.
    assert_eq!(std::fs::read(&aside).unwrap(), b"command line program, old build");
    let aside_name = aside.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(Machine::names_in(&machine.program_dir), [aside_name]);
    // The renamed-aside name, then the folder; never the name in use.
    assert_eq!(registered(&machine), [aside.clone(), machine.program_dir.clone()]);

    let said = machine.said();
    for part in [
        format!(
            "gputuner.exe is in use and could not be deleted: renamed it aside as {} and \
             registered that with Windows for deletion at the next restart.",
            aside.display()
        ),
        format!(
            "Registered the program folder {} with Windows for deletion at the next restart; \
             Windows removes it then if it is empty.",
            machine.program_dir.display()
        ),
        "The GPUTuner service is removed; the installed programs are gone, apart from those that \
         go at the next restart of Windows."
            .to_owned(),
    ] {
        assert!(said.contains(&part), "{part:?} missing from:\n{said}");
    }
    // The final lines say what goes at the next restart, plainly, and give
    // no command for it.
    let lines = &report.lines;
    let at = lines
        .iter()
        .position(|line| line.starts_with("These files are in use and go at the next restart"))
        .expect("the restart lines");
    assert_eq!(
        lines[at..at + 3],
        [
            "These files are in use and go at the next restart of Windows, as registered above:"
                .to_owned(),
            format!("  {}", aside.display()),
            format!(
                "The program folder {} goes at the next restart of Windows too, after them \
                 (Windows removes it only if it is empty then).",
                machine.program_dir.display()
            ),
        ]
    );
    assert!(!said.contains("del \""), "{said}");
    assert!(!said.contains("rmdir"), "{said}");
    assert!(!said.contains("Left in place"), "{said}");
    // What goes at the restart is what the design intends: no warning.
    assert_eq!(warnings(lines), NONE);
    // The rest of uninstall went as usual.
    assert!(machine.control.registration().is_none());
    assert!(machine.events().contains(&"remove_installed_apps_entry".to_owned()));
}

#[test]
fn a_file_held_by_a_running_program_is_renamed_aside_and_registered() {
    // The remove program mapped as an image, as Windows holds a running
    // program: it can be renamed and not deleted.
    let machine = Machine::new("arheld").with_old_install(State::Stopped);
    let mapped = Mapped::at(&machine.program_dir.join(REMOVE_EXE_NAME));
    let result = uninstall_with(&machine.env(), true);
    let names = Machine::names_in(&machine.program_dir);
    drop(mapped);
    let report = result.unwrap();
    assert_eq!(warnings(&report.lines), NONE);
    let aside = aside_of(&machine, REMOVE_EXE_NAME);
    let aside_name = aside.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(names, [aside_name]);
    assert_eq!(registered(&machine), [aside.clone(), machine.program_dir.clone()]);
    let said = machine.said();
    assert!(
        said.contains(&format!(
            "gputuner-remove.exe is in use and could not be deleted: renamed it aside as {} and \
             registered that with Windows for deletion at the next restart.",
            aside.display()
        )),
        "{said}"
    );
    assert!(
        said.contains("Removed from the program folder") && said.contains("gputuner-service.exe, gputuner.exe"),
        "{said}"
    );
    assert!(!said.contains("rmdir") && !said.contains("del \""), "{said}");
}

#[test]
fn registrations_go_files_first_in_the_order_met_then_the_folder() {
    // A leftover renamed aside by an earlier install that is still in use,
    // this program itself, and a program held by a running program.
    let mut machine = Machine::new("arorder").with_old_install(State::Stopped);
    machine.own_exe = machine.program_dir.join(CLI_EXE_NAME);
    let leftover = machine.program_dir.join(format!("{SERVICE_EXE_NAME}.old.5"));
    let held_leftover = Mapped::at(&leftover);
    let held_remove = Mapped::at(&machine.program_dir.join(REMOVE_EXE_NAME));
    let result = uninstall_with(&machine.env(), true);
    drop(held_remove);
    drop(held_leftover);
    let report = result.unwrap();
    let cli = aside_of(&machine, CLI_EXE_NAME);
    let remove = aside_of(&machine, REMOVE_EXE_NAME);
    assert_eq!(
        registered(&machine),
        [leftover.clone(), cli.clone(), remove.clone(), machine.program_dir.clone()]
    );
    // A leftover is such a name already: registered as it is, not renamed.
    assert!(leftover.exists());
    assert!(machine.said().contains(&format!(
        "{} is still in use: registered it with Windows for deletion at the next restart.",
        leftover.display()
    )));
    let lines = &report.lines;
    let at = lines.iter().position(|line| line.starts_with("These files are in use")).unwrap();
    assert_eq!(
        lines[at + 1..at + 4],
        [
            format!("  {}", leftover.display()),
            format!("  {}", cli.display()),
            format!("  {}", remove.display()),
        ]
    );
    assert!(lines[at + 4].starts_with("The program folder "), "{lines:#?}");
    assert_eq!(warnings(lines), NONE);
}

#[test]
fn a_file_that_cannot_be_renamed_is_left_and_listed_and_never_registered() {
    // Held without sharing: neither deleted nor renamed.
    let machine = Machine::new("arstuck").with_old_install(State::Stopped);
    let cli = machine.program_dir.join(CLI_EXE_NAME);
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&cli).unwrap();
    let result = uninstall_with(&machine.env(), true);
    drop(held);
    let report = result.unwrap();
    assert_eq!(std::fs::read(&cli).unwrap(), b"command line program, old build");
    assert_eq!(Machine::names_in(&machine.program_dir), [CLI_EXE_NAME]);
    // Not the file: only the folder, which goes at the restart if the file
    // has gone by then.
    assert_eq!(registered(&machine), [machine.program_dir.clone()]);
    let said = machine.said();
    for part in [
        format!("{WARNING_PREFIX}gputuner.exe could not be deleted or renamed aside:"),
        format!("  del \"{}\"", cli.display()),
        "part of the program folder is still there (see above)".to_owned(),
        format!(
            "The program folder {} goes at the next restart of Windows too",
            machine.program_dir.display()
        ),
    ] {
        assert!(said.contains(&part), "{part:?} missing from:\n{said}");
    }
    // The folder is registered, so no command removes it.
    assert!(!said.contains("rmdir"), "{said}");
    // No file was registered, so no list of files at the restart.
    assert!(!report.lines.iter().any(|line| line.starts_with("These files are in use")));
    // Two warnings: the file, as it happened, and what is left with the
    // commands that finish the job, every line of it.
    let found = warnings(&report.lines);
    assert_eq!(found.len(), 2, "{found:#?}");
    let left = &found[1];
    assert!(left[0].starts_with(&format!("{WARNING_PREFIX}Left in place, because")), "{left:#?}");
    assert!(left.contains(&format!("  {}", cli.display())), "{left:#?}");
    let to_finish = "  To finish, close the programs";
    assert!(left.iter().any(|line| line.starts_with(to_finish)), "{left:#?}");
    assert_eq!(left.last().unwrap(), &format!("  del \"{}\"", cli.display()));
}

#[test]
fn a_registration_windows_refuses_is_said_and_the_renamed_file_is_listed() {
    let mut machine = Machine::new("arrefused").with_old_install(State::Stopped);
    machine.own_exe = machine.program_dir.join(CLI_EXE_NAME);
    *machine.at_restart.fails.borrow_mut() =
        Some((format!("{CLI_EXE_NAME}.old."), "Access is denied.".to_owned()));
    uninstall_with(&machine.env(), true).unwrap();
    let aside = aside_of(&machine, CLI_EXE_NAME);
    assert!(aside.exists());
    assert_eq!(registered(&machine), [machine.program_dir.clone()]);
    let said = machine.said();
    for part in [
        format!(
            "{WARNING_PREFIX}gputuner.exe is in use and was renamed aside as {}, but that could \
             not be registered with Windows for deletion at the next restart (Access is denied.). \
             A later install or uninstall removes it.",
            aside.display()
        ),
        format!("  del \"{}\"", aside.display()),
    ] {
        assert!(said.contains(&part), "{part:?} missing from:\n{said}");
    }
    assert!(!said.contains("rmdir"), "{said}");
}

#[test]
fn a_folder_windows_refuses_to_register_is_a_warning_and_left_with_its_command() {
    let mut machine = Machine::new("arfolderrefused").with_old_install(State::Stopped);
    machine.own_exe = machine.program_dir.join(CLI_EXE_NAME);
    let folder = machine.program_dir.file_name().unwrap().to_string_lossy().into_owned();
    *machine.at_restart.fails.borrow_mut() = Some((folder, "Access is denied.".to_owned()));
    let report = uninstall_with(&machine.env(), true).unwrap();
    let aside = aside_of(&machine, CLI_EXE_NAME);
    assert_eq!(registered(&machine), [aside.clone()]);
    let dir = machine.program_dir.display();
    let found = warnings(&report.lines);
    assert_eq!(found.len(), 2, "{found:#?}");
    assert_eq!(
        found[0],
        [format!(
            "{WARNING_PREFIX}The program folder {dir} could not be registered with Windows for \
             deletion at the next restart (Access is denied.)."
        )]
    );
    assert!(found[1][0].starts_with(&format!("{WARNING_PREFIX}Left in place")), "{found:#?}");
    assert_eq!(found[1].last().unwrap(), &format!("  rmdir \"{dir}\""));
    // The file that goes at the restart is still progress.
    assert!(report.lines.contains(&format!("  {}", aside.display())), "{:#?}", report.lines);
}

#[test]
fn with_nothing_installed_nothing_is_registered() {
    let machine = Machine::new("arnothing");
    uninstall_with(&machine.env(), true).unwrap();
    assert!(registered(&machine).is_empty());
    assert!(!machine.program_dir.exists());
    let said = machine.said();
    assert!(said.contains(&format!("There is no program folder at {}.", machine.program_dir.display())));
    assert!(said.contains("The GPUTuner service is removed; the installed programs are gone."), "{said}");
    assert!(!said.contains("next restart"), "{said}");
}

#[test]
fn a_second_uninstall_before_the_restart_registers_what_is_still_held_again() {
    let mut machine = Machine::new("artwice").with_old_install(State::Stopped);
    machine.own_exe = machine.program_dir.join(CLI_EXE_NAME);
    uninstall_with(&machine.env(), true).unwrap();
    let aside = aside_of(&machine, CLI_EXE_NAME);
    assert_eq!(registered(&machine), [aside.clone(), machine.program_dir.clone()]);
    // Before the restart the renamed-aside program still runs; uninstall
    // is run again (the service is gone by now).
    let held = Mapped::at(&aside);
    let result = uninstall_with(&machine.env(), true);
    drop(held);
    let report = result.unwrap();
    // Registered again as it is, not renamed a second time, then the
    // folder again; registering a path twice does no harm.
    assert!(aside.exists());
    let aside_name = aside.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(Machine::names_in(&machine.program_dir), [aside_name]);
    assert_eq!(
        registered(&machine),
        [aside.clone(), machine.program_dir.clone(), aside.clone(), machine.program_dir.clone()]
    );
    let said = machine.said();
    assert!(said.contains(&format!("The service {SERVICE_NAME} is not registered.")), "{said}");
    assert!(said.contains(&format!(
        "{} is still in use: registered it with Windows for deletion at the next restart.",
        aside.display()
    )));
    let lines = &report.lines;
    assert!(lines.contains(&format!("  {}", aside.display())), "{lines:#?}");
    assert!(
        lines.iter().any(|line| line.ends_with("apart from those that go at the next restart of Windows.")),
        "{lines:#?}"
    );
}

#[test]
fn a_held_new_leftover_is_renamed_aside_to_a_name_install_knows_and_registered() {
    let machine = Machine::new("arnew").with_old_install(State::Stopped);
    let new = machine.program_dir.join(format!("{CLI_EXE_NAME}.new"));
    let held = Mapped::at(&new);
    let result = uninstall_with(&machine.env(), true);
    let names = Machine::names_in(&machine.program_dir);
    drop(held);
    let report = result.unwrap();
    // `gputuner.exe.new` becomes `gputuner.exe.old.<ms>`, not
    // `gputuner.exe.new.old.<ms>`, which install would refuse.
    let aside = aside_of(&machine, CLI_EXE_NAME);
    let aside_name = aside.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(names, [aside_name.clone()]);
    assert_eq!(folders::classify(&aside_name), folders::Entry::Leftover);
    assert!(!new.exists());
    assert_eq!(registered(&machine), [aside.clone(), machine.program_dir.clone()]);
    let said = machine.said();
    assert!(
        said.contains(&format!(
            "gputuner.exe.new is in use and could not be deleted: renamed it aside as {} and \
             registered that with Windows for deletion at the next restart.",
            aside.display()
        )),
        "{said}"
    );
    assert!(!said.contains("del \"") && !said.contains("Left in place"), "{said}");
    assert!(report.lines.contains(&format!("  {}", aside.display())));
    assert_eq!(warnings(&report.lines), NONE);
}

#[test]
fn when_only_the_folder_is_registered_the_programs_are_said_to_be_gone() {
    // Every file is deleted, but the folder itself is held open (as a
    // terminal's current folder holds it), so it cannot be removed now.
    let machine = Machine::new("arfolder").with_old_install(State::Stopped);
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(&machine.program_dir)
        .unwrap();
    let result = uninstall_with(&machine.env(), true);
    drop(held);
    let report = result.unwrap();
    assert!(Machine::names_in(&machine.program_dir).is_empty());
    assert_eq!(registered(&machine), [machine.program_dir.clone()]);
    let said = machine.said();
    assert!(said.contains("The GPUTuner service is removed; the installed programs are gone."), "{said}");
    assert!(!said.contains("apart from those"), "{said}");
    assert!(!report.lines.iter().any(|line| line.starts_with("These files are in use")));
    assert!(
        said.contains(&format!(
            "The program folder {} goes at the next restart of Windows too",
            machine.program_dir.display()
        )),
        "{said}"
    );
    assert!(!said.contains("rmdir") && !said.contains("Left in place"), "{said}");
    assert_eq!(warnings(&report.lines), NONE);
}

#[test]
fn without_the_option_nothing_is_renamed_or_registered() {
    let mut machine = Machine::new("arnone").with_old_install(State::Stopped);
    machine.own_exe = machine.program_dir.join(CLI_EXE_NAME);
    let mapped = Mapped::at(&machine.program_dir.join(REMOVE_EXE_NAME));
    let result = uninstall_with(&machine.env(), false);
    let names = Machine::names_in(&machine.program_dir);
    drop(mapped);
    let report = result.unwrap();
    assert!(registered(&machine).is_empty());
    assert_eq!(names, [REMOVE_EXE_NAME, CLI_EXE_NAME]);
    let said = machine.said();
    assert!(said.contains(&format!("  rmdir \"{}\"", machine.program_dir.display())), "{said}");
    assert!(said.contains(&format!("  del \"{}\"", machine.program_dir.join(CLI_EXE_NAME).display())));
    assert!(!said.contains("next restart of Windows"), "{said}");
    // Without the option what is in use is left, and uninstall still ends
    // with exit code 0: one warning, which holds the paths and every
    // command, its later lines indented.
    let found = warnings(&report.lines);
    assert_eq!(found.len(), 1, "{found:#?}");
    let left = &found[0];
    assert!(left[0].starts_with(&format!("{WARNING_PREFIX}Left in place, because")), "{left:#?}");
    assert!(left[1..].iter().all(|line| line.starts_with("  ")), "{left:#?}");
    assert!(left.contains(
        &"  To finish, close the programs that use these files, change to another folder, and \
          run from an administrator terminal:"
            .to_owned()
    ));
    assert_eq!(left.last().unwrap(), &format!("  rmdir \"{}\"", machine.program_dir.display()));

    // With the option and nothing in use: everything is deleted at once and
    // nothing is registered either.
    let machine = Machine::new("arclean").with_old_install(State::Stopped);
    let report = uninstall_with(&machine.env(), true).unwrap();
    assert_eq!(warnings(&report.lines), NONE);
    assert!(registered(&machine).is_empty());
    assert!(!machine.program_dir.exists());
    let said = machine.said();
    assert!(said.contains("the installed programs are gone."), "{said}");
    assert!(!said.contains("next restart"), "{said}");
}
