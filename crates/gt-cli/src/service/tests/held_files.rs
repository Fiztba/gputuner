//! What an ordinary user can no longer do to the program folder, and what
//! install, uninstall and start say when another program holds a file or
//! the folder open: the access lists install writes and narrows, read back
//! through Windows; the look in step 2 before the service is stopped; the
//! order of the moves in step 5. Real files under the temp directory, the
//! service and its manager fake.

use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;

use gt_platform::secure_dir::{
    self, Security, Trust, USERS_GROUP_SID, USERS_PROGRAM_RIGHTS, USERS_SERVICE_PROGRAM_RIGHTS,
};
use gt_platform::{CLI_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, REMOVE_EXE_NAME, SERVICE_EXE_NAME};
use gt_svcctl::{State, SvcError};

use super::super::env::LOCK_FILE_NAME;
use super::super::folders;
use super::super::install::install;
use super::super::programs::{self, new_name, Build};
use super::super::uninstall::uninstall;
use super::super::{verify, Progress};
use super::{failure, Machine, NEW_CLI_BYTES, NEW_REMOVE_BYTES, NEW_SERVICE_BYTES};

/// A build of the three programs alone.
const NO_WINDOW: Build = Build::NoWindow;

/// `FILE_READ_DATA`, `FILE_EXECUTE` and every right that changes a file.
const OPEN_OR_WRITE: u32 = 0x0001 | 0x0020 | secure_dir::WRITE_RIGHTS;
/// `INHERITED_ACE`: the entry came down from the parent.
const INHERITED: u8 = 0x10;
/// `FILE_LIST_DIRECTORY | SYNCHRONIZE`.
const LIST: u32 = 0x0010_0001;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

/// Runs `icacls` on `path` with `args`. With SIDs it works in every
/// language.
fn icacls(path: &Path, args: &[&str]) {
    let done = std::process::Command::new("icacls").arg(path).args(args).output().unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stdout));
}

/// Gives the old install's folder and programs the lists an earlier build
/// wrote: Users read and run on the folder, inherited by everything in it,
/// and on each program as an entry of its own, in a protected list.
fn give_old_lists(machine: &Machine) {
    icacls(&machine.program_dir, &["/grant", "*S-1-5-32-545:(OI)(CI)(RX)"]);
    for name in [SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME] {
        icacls(&machine.program_dir.join(name), &["/inheritance:d"]);
    }
    // The folder now hands Users read and run down to what is inside (next
    // to the entry on the folder itself that the new rule writes).
    let folder = secure_dir::dir_security(&machine.program_dir).unwrap();
    assert!(users_entries(&folder).contains(&(USERS_PROGRAM_RIGHTS, 0x03)), "{folder:?}");
    let service = secure_dir::file_security(&machine.program_dir.join(SERVICE_EXE_NAME)).unwrap();
    assert!(service.dacl.as_ref().unwrap().iter().any(|e| {
        e.sid == USERS_GROUP_SID && e.mask == USERS_PROGRAM_RIGHTS && e.flags == 0
    }));
}

/// The entries for the local Users group, as (rights, flags).
fn users_entries(security: &Security) -> Vec<(u32, u8)> {
    let entries = security.dacl.as_ref().unwrap();
    entries.iter().filter(|e| e.sid == USERS_GROUP_SID).map(|e| (e.mask, e.flags)).collect()
}

/// No entry for an account outside `trust` lets it open the file at `path`
/// for reading or running or change it, and none came down from the folder.
fn closed_to_others(path: &Path, trust: &Trust) {
    let security = secure_dir::file_security(path).unwrap();
    for entry in security.dacl.unwrap() {
        if !trust.is_trusted(&entry.sid) {
            assert_eq!(entry.mask & OPEN_OR_WRITE, 0, "{}: {entry:?}", path.display());
            assert_eq!(entry.flags & INHERITED, 0, "{}: {entry:?}", path.display());
        }
    }
}

/// The lists every install leaves: the folder's Users entry on the folder
/// only, the service program closed to others, the command line program
/// and the remove program readable and runnable.
fn lists_are_the_new_ones(machine: &Machine) {
    let folder = secure_dir::dir_security(&machine.program_dir).unwrap();
    assert_eq!(users_entries(&folder), [(USERS_PROGRAM_RIGHTS, 0)]);
    let service = machine.program_dir.join(SERVICE_EXE_NAME);
    closed_to_others(&service, &machine.trust);
    let found = secure_dir::file_security(&service).unwrap();
    assert_eq!(users_entries(&found), [(USERS_SERVICE_PROGRAM_RIGHTS, 0)]);
    assert_eq!(found.owner_sid, machine.token.as_ref().unwrap().user_sid);
    // A machine whose programs were left as they are may have no load and no
    // overlay.
    let later = [LOAD_EXE_NAME, OVERLAY_EXE_NAME]
        .into_iter()
        .filter(|name| machine.program_dir.join(name).exists());
    for name in [CLI_EXE_NAME, REMOVE_EXE_NAME].into_iter().chain(later) {
        let found = secure_dir::file_security(&machine.program_dir.join(name)).unwrap();
        assert_eq!(users_entries(&found), [(USERS_PROGRAM_RIGHTS, 0)], "{name}");
    }
    secure_dir::check_dir(&machine.program_dir, &machine.trust).unwrap();
}

#[test]
fn a_fresh_install_gives_users_nothing_they_could_hold_the_service_program_with() {
    let machine = Machine::new("heldfresh");
    install(&machine.env()).unwrap();
    lists_are_the_new_ones(&machine);
    // Nothing was there to narrow, and nothing is said about it.
    assert!(!machine.said().contains("Narrowed"), "{}", machine.said());
}

#[test]
fn the_lock_file_and_the_new_files_get_their_own_lists() {
    let machine = Machine::with_old_install(Machine::new("heldlists"), State::Stopped);
    let env = machine.env();
    let lock = folders::take_lock(&env, &machine.program_dir).unwrap();
    // Read while it is held with no sharing: reading the security does not
    // join sharing. Users have no entry at all.
    let path = machine.program_dir.join(LOCK_FILE_NAME);
    let found = secure_dir::file_security(&path).unwrap();
    assert!(users_entries(&found).is_empty(), "{found:?}");
    closed_to_others(&path, &machine.trust);
    drop(lock);
    // Each `.new` file takes the level of the program it becomes.
    for (name, users) in [
        (SERVICE_EXE_NAME, USERS_SERVICE_PROGRAM_RIGHTS),
        (CLI_EXE_NAME, USERS_PROGRAM_RIGHTS),
        (REMOVE_EXE_NAME, USERS_PROGRAM_RIGHTS),
        (LOAD_EXE_NAME, USERS_PROGRAM_RIGHTS),
        (OVERLAY_EXE_NAME, USERS_PROGRAM_RIGHTS),
    ] {
        programs::write_new(&env, &machine.program_dir, name, b"MZ new").unwrap();
        let path = machine.program_dir.join(new_name(name));
        let found = secure_dir::file_security(&path).unwrap();
        assert_eq!(users_entries(&found), [(users, 0)], "{name}");
        if name == SERVICE_EXE_NAME {
            closed_to_others(&path, &machine.trust);
        }
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn an_upgrade_narrows_the_lists_an_earlier_build_wrote_and_says_so_once() {
    // Run from the program folder: nothing is copied, so the old service
    // program would keep its old list if it were not narrowed.
    let mut machine = Machine::new("heldnarrow").with_old_install(State::Running);
    machine.own_exe = machine.program_dir.join(CLI_EXE_NAME);
    give_old_lists(&machine);
    // An ordinary user holds the service program open for reading, sharing
    // nothing, as the old list let them. Nothing is to be replaced, and the
    // narrowing asks for no right that joins sharing: install goes through.
    let service = machine.program_dir.join(SERVICE_EXE_NAME);
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&service).unwrap();
    install(&machine.env()).unwrap();
    drop(held);

    let said = machine.said();
    for part in [
        format!(
            "Narrowed the access list of the program folder {}: ordinary users may list and \
             enter it, and nothing in it inherits that.",
            machine.program_dir.display()
        ),
        format!(
            "Narrowed the access list of {}: ordinary users may read its attributes and \
             security, not open or run it.",
            service.display()
        ),
    ] {
        assert!(said.contains(&part), "{part:?} missing from:\n{said}");
    }
    // The old lists of the command line program and the remove program are
    // their rule: nothing is said.
    assert_eq!(said.matches("Narrowed").count(), 2, "{said}");
    lists_are_the_new_ones(&machine);
    assert_eq!(std::fs::read(&service).unwrap(), b"service program, old build");
    // The narrowing came before the registration was written.
    let lines = machine.hooks.said.borrow().clone();
    let at = |part: &str| lines.iter().position(|line| line.contains(part)).unwrap();
    assert!(at("Narrowed the access list of C") < at("Rewrote the registration"), "{lines:#?}");
    assert!(at("Narrowed the access list of the program folder") < at("data folder"));

    // A second install finds nothing to narrow and says nothing about it.
    machine.hooks.said.borrow_mut().clear();
    install(&machine.env()).unwrap();
    assert!(!machine.said().contains("Narrowed"), "{}", machine.said());
    lists_are_the_new_ones(&machine);
}

#[test]
fn an_upgrade_that_copies_narrows_the_folder_and_writes_new_lists_on_the_programs() {
    let machine = Machine::new("heldcopy").with_old_install(State::Running);
    give_old_lists(&machine);
    install(&machine.env()).unwrap();
    let said = machine.said();
    assert!(said.contains("Narrowed the access list of the program folder"), "{said}");
    // The programs are new files with the new lists: nothing to narrow.
    assert_eq!(said.matches("Narrowed").count(), 1, "{said}");
    lists_are_the_new_ones(&machine);
}

#[test]
fn step_5_moves_the_remove_program_then_the_command_line_program_then_the_service_program() {
    // The service program is held after step 2 looked: the remove program
    // and the command line program are replaced, the service program is
    // not, and that is said.
    let machine = Machine::new("orderservice").with_old_install(State::Stopped);
    let env = machine.env();
    let service = machine.program_dir.join(SERVICE_EXE_NAME);
    let held = std::fs::OpenOptions::new().read(true).share_mode(0x1).open(&service).unwrap();
    let mut progress = Progress::new(env.hooks);
    let message =
        programs::copy_programs(&env, &machine.source_dir, &machine.program_dir, NO_WINDOW, &mut progress)
            .unwrap_err();
    drop(held);
    for part in [
        format!(
            "Another program has {} open in a way that keeps it from being replaced or renamed. \
             It is free again when that program closes it or its user signs out. Then run \
             install again.",
            service.display()
        ),
        "Already replaced: gputuner-remove.exe, gputuner-load.exe, gputuner-overlay.exe, \
         gputuner.exe; not replaced: \
         gputuner-service.exe."
            .to_owned(),
    ] {
        assert!(message.contains(&part), "{part:?} missing from: {message}");
    }
    let installed = |name: &str| std::fs::read(machine.program_dir.join(name)).unwrap();
    assert_eq!(installed(REMOVE_EXE_NAME), NEW_REMOVE_BYTES);
    assert_eq!(installed(CLI_EXE_NAME), NEW_CLI_BYTES);
    assert_eq!(installed(SERVICE_EXE_NAME), b"service program, old build");
    assert_eq!(Machine::names_in(&machine.program_dir), super::PROGRAMS_SORTED);

    // The command line program held: the remove program, moved before it,
    // is replaced; the command line program and the service program are not.
    let machine = Machine::new("ordercli").with_old_install(State::Stopped);
    let env = machine.env();
    let cli = machine.program_dir.join(CLI_EXE_NAME);
    let held = std::fs::OpenOptions::new().read(true).share_mode(0x1).open(&cli).unwrap();
    let mut progress = Progress::new(env.hooks);
    let message =
        programs::copy_programs(&env, &machine.source_dir, &machine.program_dir, NO_WINDOW, &mut progress)
            .unwrap_err();
    drop(held);
    assert!(
        message.ends_with(
            "Already replaced: gputuner-remove.exe, gputuner-load.exe, \
             gputuner-overlay.exe; not replaced: gputuner.exe."
        ),
        "{message}"
    );
    let installed = |name: &str| std::fs::read(machine.program_dir.join(name)).unwrap();
    assert_eq!(installed(REMOVE_EXE_NAME), NEW_REMOVE_BYTES);
    assert_eq!(installed(CLI_EXE_NAME), b"command line program, old build");
    assert_eq!(installed(SERVICE_EXE_NAME), b"service program, old build");

    // The remove program held: it is the first to be moved, so nothing has
    // been replaced and the old set is intact.
    let machine = Machine::new("orderremove").with_old_install(State::Stopped);
    let env = machine.env();
    let remove = machine.program_dir.join(REMOVE_EXE_NAME);
    let held = std::fs::OpenOptions::new().read(true).share_mode(0x1).open(&remove).unwrap();
    let mut progress = Progress::new(env.hooks);
    let message =
        programs::copy_programs(&env, &machine.source_dir, &machine.program_dir, NO_WINDOW, &mut progress)
            .unwrap_err();
    drop(held);
    assert!(message.ends_with("The installed programs were not changed."), "{message}");
    assert!(message.contains("keeps it from being replaced or renamed"), "{message}");
    assert!(message.contains(&remove.display().to_string()), "{message}");
    machine.old_build_is_still_installed();

    // Free: every one is replaced and the line names them.
    programs::copy_programs(&env, &machine.source_dir, &machine.program_dir, NO_WINDOW, &mut progress)
        .unwrap();
    assert_eq!(std::fs::read(&remove).unwrap(), NEW_REMOVE_BYTES);
    assert_eq!(std::fs::read(machine.program_dir.join(CLI_EXE_NAME)).unwrap(), NEW_CLI_BYTES);
    assert_eq!(std::fs::read(machine.program_dir.join(SERVICE_EXE_NAME)).unwrap(), NEW_SERVICE_BYTES);
}

#[test]
fn a_program_folder_held_open_without_sharing_is_said_to_be_so() {
    let machine = Machine::new("helddir").with_old_install(State::Running);
    let dir = &machine.program_dir;
    let held = std::fs::OpenOptions::new()
        .access_mode(LIST)
        .share_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(dir)
        .unwrap();
    let words = format!(
        "The program folder could not be listed. Another program has {} open in a way that \
         keeps it from being listed. It is free again when that program closes it or its user \
         signs out.",
        dir.display()
    );
    assert_eq!(folders::unexpected_entries(dir).unwrap_err(), words);
    let (step, message, _) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 2 (program folder)");
    assert_eq!(message, words);
    assert_eq!(machine.events(), ["probe"]);
    assert_eq!(machine.control.state(), Some(State::Running));
    drop(held);
    machine.old_build_is_still_installed();
}

#[test]
fn a_lock_file_left_behind_and_held_by_another_program_names_both_possibilities() {
    let machine = Machine::new("heldlock").with_old_install(State::Stopped);
    // An earlier build's lock, left behind by a power failure, readable by
    // Users, and held open by one of them.
    let path = machine.program_dir.join(LOCK_FILE_NAME);
    std::fs::write(&path, b"").unwrap();
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
    let error = folders::take_lock(&machine.env(), &machine.program_dir).unwrap_err();
    assert!(error.contains("Another 'gputuner service' command is running, or another program"), "{error}");
    assert!(error.contains("its user signs out"), "{error}");
    drop(held);
    drop(folders::take_lock(&machine.env(), &machine.program_dir).unwrap());
    assert!(!path.exists());
}

#[test]
fn uninstall_says_which_files_another_program_holds_open() {
    let machine = Machine::new("helduninstall").with_old_install(State::Stopped);
    let cli = machine.program_dir.join(CLI_EXE_NAME);
    let held = std::fs::OpenOptions::new().read(true).share_mode(0x1).open(&cli).unwrap();
    uninstall(&machine.env()).unwrap();
    let said = machine.said();
    drop(held);
    for part in [
        format!("  {}", cli.display()),
        format!(
            "  Another program has {} open in a way that keeps it from being removed. It is \
             free again when that program closes it or its user signs out.",
            cli.display()
        ),
        format!("  del \"{}\"", cli.display()),
    ] {
        assert!(said.contains(&part), "{part:?} missing from:\n{said}");
    }
    // The service program, which nobody held, is gone.
    assert!(!machine.program_dir.join(SERVICE_EXE_NAME).exists());
}

#[test]
fn a_start_windows_refuses_with_a_sharing_violation_says_what_it_is() {
    let error = SvcError::Other { call: "StartServiceW", code: 32 };
    assert_eq!(
        verify::start_failure(&error),
        "The service could not be started: StartServiceW failed with Windows error 32. Another \
         program has the service program open in a way that keeps it from being run. It is \
         free again when that program closes it or its user signs out."
    );
}
