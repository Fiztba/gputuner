//! The window (`gputuner-window.exe`) in `stage`, install, `status` and
//! `uninstall`: treated as the command line program is where a build holds
//! one, left where it is (and said) where a build comes without one. Real
//! files under the temp directory, the service and its manager fake.

use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use gt_platform::hash::sha256_hex;
use gt_platform::secure_dir::{
    self, Security, Trust, USERS_GROUP_SID, USERS_PROGRAM_RIGHTS, USERS_SERVICE_PROGRAM_RIGHTS,
};
use gt_platform::{CLI_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, REMOVE_EXE_NAME, SERVICE_EXE_NAME, WINDOW_EXE_NAME};
use gt_svcctl::State;
use serde_json::json;

use super::super::folders::{classify, Entry};
use super::super::install::install;
use super::super::programs::{self, move_order, no_window_line, Build};
use super::super::stage::{stage, to_json as stage_json, Staged};
use super::super::status::{status, Judged};
use super::super::status_json::to_json as status_json;
use super::super::status_text::to_text;
use super::super::uninstall::uninstall;
use super::super::{winfile, Progress};
use super::{failure, Machine, NEW_CLI_BYTES, NEW_SERVICE_BYTES};

/// A build whose window comes without its libraries.
const ALONE: Build = Build::WindowAlone;

/// What the window in the folder a build was unpacked to holds.
const NEW_WINDOW_BYTES: &[u8] = b"window, new build";
/// What the window an earlier install put in the program folder holds.
const OLD_WINDOW_BYTES: &[u8] = b"window, old build";

/// `FILE_READ_DATA`, `FILE_EXECUTE` and every right that changes a file.
const OPEN_OR_WRITE: u32 = 0x0001 | 0x0020 | secure_dir::WRITE_RIGHTS;
/// `INHERITED_ACE`: the entry came down from the parent.
const INHERITED: u8 = 0x10;

/// The six programs as `names_in` sorts them.
const SIX_SORTED: [&str; 6] = [LOAD_EXE_NAME, OVERLAY_EXE_NAME, REMOVE_EXE_NAME, SERVICE_EXE_NAME, WINDOW_EXE_NAME, CLI_EXE_NAME];

/// Puts a window into the folder the build was unpacked to.
fn with_window_in_build(machine: Machine) -> Machine {
    std::fs::write(machine.source_dir.join(WINDOW_EXE_NAME), NEW_WINDOW_BYTES).unwrap();
    machine
}

/// Puts the window of an earlier install into the program folder, which
/// `with_old_install` has made.
fn with_old_window(machine: Machine) -> Machine {
    std::fs::write(machine.program_dir.join(WINDOW_EXE_NAME), OLD_WINDOW_BYTES).unwrap();
    machine
}

fn staging_of(machine: &Machine) -> PathBuf {
    let mut name = machine.program_dir.file_name().unwrap().to_os_string();
    name.push("-staged");
    machine.program_dir.with_file_name(name)
}

fn staged(machine: &Machine) -> Staged {
    match stage(&machine.env()) {
        Ok(staged) => staged,
        Err(error) => panic!("{error}"),
    }
}

fn installed(machine: &Machine, name: &str) -> Vec<u8> {
    std::fs::read(machine.program_dir.join(name)).unwrap()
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

/// The lists of the five installed programs: Users read and run the
/// window, the command line program and the remove program, entries of
/// their own and nothing inherited; of the service program only its
/// attributes and security.
fn four_lists_are_the_new_ones(machine: &Machine) {
    for (name, users) in [
        (SERVICE_EXE_NAME, USERS_SERVICE_PROGRAM_RIGHTS),
        (CLI_EXE_NAME, USERS_PROGRAM_RIGHTS),
        (REMOVE_EXE_NAME, USERS_PROGRAM_RIGHTS),
        (WINDOW_EXE_NAME, USERS_PROGRAM_RIGHTS),
    ] {
        let path = machine.program_dir.join(name);
        let found = secure_dir::file_security(&path).unwrap();
        assert_eq!(users_entries(&found), [(users, 0)], "{name}");
        assert_eq!(found.owner_sid, machine.token.as_ref().unwrap().user_sid, "{name}");
        secure_dir::check_file(&path, &machine.trust).unwrap();
    }
    closed_to_others(&machine.program_dir.join(SERVICE_EXE_NAME), &machine.trust);
}

/// Runs `icacls` on `path` with `args`. With SIDs it works in every
/// language.
fn icacls(path: &Path, args: &[&str]) {
    let done = std::process::Command::new("icacls").arg(path).args(args).output().unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stdout));
}

#[test]
fn the_window_moves_first_then_the_remove_program_the_load_the_command_line_program_and_the_service() {
    assert_eq!(
        move_order(true),
        [WINDOW_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, CLI_EXE_NAME, SERVICE_EXE_NAME]
    );
    assert_eq!(
        move_order(false),
        [REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, CLI_EXE_NAME, SERVICE_EXE_NAME]
    );
    assert_eq!(
        programs::build_programs(true),
        [SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, WINDOW_EXE_NAME]
    );
    assert_eq!(programs::build_programs(false), [SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME]);
    assert_eq!(programs::names_in_words(&["a"]), "a");
    assert_eq!(programs::names_in_words(&["a", "b"]), "a and b");
    assert_eq!(programs::names_in_words(&["a", "b", "c"]), "a, b and c");
    // The window's list is the command line program's, and so is the
    // remove program's.
    assert_eq!(programs::program_kind(WINDOW_EXE_NAME), programs::program_kind(CLI_EXE_NAME));
    assert_eq!(programs::program_kind(REMOVE_EXE_NAME), programs::program_kind(CLI_EXE_NAME));
    assert_eq!(programs::program_kind(LOAD_EXE_NAME), programs::program_kind(CLI_EXE_NAME));
}

#[test]
fn a_build_with_a_window_is_staged_installed_reported_and_uninstalled_as_six_files() {
    let mut machine = with_window_in_build(Machine::new("winall"));
    let staged = staged(&machine);
    let dir = staging_of(&machine);

    // Staged: six files, each byte for byte, passing the file check, and
    // closed to everyone outside the trust, as the other five are.
    assert!(staged.window);
    assert_eq!(Machine::names_in(&dir), SIX_SORTED);
    let names: Vec<&str> = staged.files.iter().map(|file| file.name).collect();
    assert_eq!(names, [SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, WINDOW_EXE_NAME]);
    let window = &staged.files[5];
    assert_eq!(window.path, dir.join(WINDOW_EXE_NAME));
    assert_eq!(window.size, NEW_WINDOW_BYTES.len() as u64);
    assert_eq!(window.sha256, sha256_hex(NEW_WINDOW_BYTES).unwrap());
    assert_eq!(std::fs::read(dir.join(WINDOW_EXE_NAME)).unwrap(), NEW_WINDOW_BYTES);
    for name in [SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, WINDOW_EXE_NAME] {
        secure_dir::check_file(&dir.join(name), &machine.trust).unwrap();
        closed_to_others(&dir.join(name), &machine.trust);
    }
    let said = machine.said();
    for part in [
        format!(
            "  gputuner-service.exe: {} bytes, SHA-256 {}",
            NEW_SERVICE_BYTES.len(),
            sha256_hex(NEW_SERVICE_BYTES).unwrap()
        ),
        format!(
            "  gputuner.exe: {} bytes, SHA-256 {}",
            NEW_CLI_BYTES.len(),
            sha256_hex(NEW_CLI_BYTES).unwrap()
        ),
        format!(
            "  gputuner-window.exe: {} bytes, SHA-256 {}",
            NEW_WINDOW_BYTES.len(),
            sha256_hex(NEW_WINDOW_BYTES).unwrap()
        ),
        "These six files are what install will put in the program folder".to_owned(),
        "compare the six SHA-256 values".to_owned(),
    ] {
        assert!(said.contains(&part), "{part:?} missing from:\n{said}");
    }
    assert!(!said.contains("No window in this build"), "{said}");
    let value = stage_json(&staged);
    assert_eq!(value["window_in_build"], json!(true));
    assert_eq!(value["files"][5]["name"], WINDOW_EXE_NAME);
    assert_eq!(value["files"][5]["sha256"], sha256_hex(NEW_WINDOW_BYTES).unwrap());
    assert!(value["note"].as_str().unwrap().contains("compare the SHA-256 values"));

    // Installed from the staging folder: the six, with their lists.
    machine.own_exe = dir.join(CLI_EXE_NAME);
    machine.hooks.said.borrow_mut().clear();
    let report = install(&machine.env()).unwrap();
    assert_eq!(Machine::names_in(&machine.program_dir), SIX_SORTED);
    assert_eq!(installed(&machine, SERVICE_EXE_NAME), NEW_SERVICE_BYTES);
    assert_eq!(installed(&machine, CLI_EXE_NAME), NEW_CLI_BYTES);
    assert_eq!(installed(&machine, WINDOW_EXE_NAME), NEW_WINDOW_BYTES);
    four_lists_are_the_new_ones(&machine);
    let said = machine.said();
    let copied = format!(
        "Copied gputuner-service.exe, gputuner.exe, gputuner-remove.exe, gputuner-load.exe, gputuner-overlay.exe and \
         gputuner-window.exe from {} to {}.",
        dir.display(),
        machine.program_dir.display()
    );
    assert!(said.contains(&copied), "{copied:?} missing from:\n{said}");
    assert!(!said.contains("No window in this build"), "{said}");
    // The last lines say where the window is, after the programs.
    let lines = &report.lines;
    assert_eq!(
        lines[lines.len() - 3..],
        [
            format!("Programs: {}", machine.program_dir.display()),
            format!("Window: {}", machine.program_dir.join(WINDOW_EXE_NAME).display()),
            format!("Data: {}", machine.data_dir.display()),
        ]
    );

    // Status shows it like the other five.
    let report = status(&machine.env());
    assert_eq!(report.programs.len(), 6);
    assert_eq!(report.programs[5].name, WINDOW_EXE_NAME);
    assert!(report.programs[5].optional && !report.programs[4].optional);
    assert!(report.programs.iter().all(|program| program.check == Judged::Passes));
    let text = to_text(&report);
    assert!(
        text.contains(
            "  gputuner.exe: passes the file check\n  gputuner-remove.exe: passes the file check\n  \
             gputuner-load.exe: passes the file check\n  gputuner-overlay.exe: passes the file check\n  gputuner-window.exe: passes the file check\n"
        ),
        "{text}"
    );
    let value = status_json(&report);
    assert_eq!(value["programs"][5]["name"], WINDOW_EXE_NAME);
    assert_eq!(value["programs"][5]["passes_file_check"], json!(true));
    assert_eq!(value["programs"][5]["optional"], json!(true));
    assert_eq!(value["programs"][0]["optional"], json!(false));
    assert_eq!(value["programs"][2]["optional"], json!(false));
    assert_eq!(
        value["programs"][5]["path"],
        machine.program_dir.join(WINDOW_EXE_NAME).display().to_string()
    );

    // Uninstall removes it with the others, and its leftovers.
    std::fs::write(machine.program_dir.join("gputuner-window.exe.old.5"), b"left behind").unwrap();
    machine.own_exe = machine.source_dir.join(CLI_EXE_NAME);
    machine.hooks.said.borrow_mut().clear();
    uninstall(&machine.env()).unwrap();
    let said = machine.said();
    assert!(said.contains("gputuner-window.exe"), "{said}");
    assert!(said.contains("the installed programs are gone"), "{said}");
    assert!(!machine.program_dir.exists(), "{said}");
    assert!(!dir.exists(), "{said}");
}

#[test]
fn step_5_moves_the_window_first() {
    // The service program held after step 2 looked: the window, the remove
    // program and the command line program are replaced, in that order,
    // the service program is not.
    let machine = with_window_in_build(with_old_window(
        Machine::new("winorderservice").with_old_install(State::Stopped),
    ));
    let env = machine.env();
    let copy = |progress: &mut Progress<'_>| {
        programs::copy_programs(&env, &machine.source_dir, &machine.program_dir, ALONE, progress)
    };
    let mut progress = Progress::new(env.hooks);
    let service = machine.program_dir.join(SERVICE_EXE_NAME);
    let held = std::fs::OpenOptions::new().read(true).share_mode(0x1).open(&service).unwrap();
    let message = copy(&mut progress).unwrap_err();
    drop(held);
    assert!(
        message.ends_with(
            "Already replaced: gputuner-window.exe, gputuner-remove.exe, gputuner-load.exe, gputuner-overlay.exe, \
             gputuner.exe; not replaced: gputuner-service.exe."
        ),
        "{message}"
    );
    assert_eq!(installed(&machine, WINDOW_EXE_NAME), NEW_WINDOW_BYTES);
    assert_eq!(installed(&machine, CLI_EXE_NAME), NEW_CLI_BYTES);
    assert_eq!(installed(&machine, SERVICE_EXE_NAME), b"service program, old build");
    assert_eq!(Machine::names_in(&machine.program_dir), SIX_SORTED);

    // The command line program held: the window, the remove program and
    // the load were replaced.
    let machine = with_window_in_build(with_old_window(
        Machine::new("winordercli").with_old_install(State::Stopped),
    ));
    let env = machine.env();
    let mut progress = Progress::new(env.hooks);
    let cli = machine.program_dir.join(CLI_EXE_NAME);
    let held = std::fs::OpenOptions::new().read(true).share_mode(0x1).open(&cli).unwrap();
    let message =
        programs::copy_programs(&env, &machine.source_dir, &machine.program_dir, ALONE, &mut progress)
            .unwrap_err();
    drop(held);
    assert!(
        message.ends_with(
            "Already replaced: gputuner-window.exe, gputuner-remove.exe, gputuner-load.exe, gputuner-overlay.exe; not \
             replaced: gputuner.exe."
        ),
        "{message}"
    );
    assert_eq!(installed(&machine, CLI_EXE_NAME), b"command line program, old build");
    assert_eq!(installed(&machine, REMOVE_EXE_NAME), super::NEW_REMOVE_BYTES);

    // The window held: it is the first to be moved, so nothing has been
    // replaced and the old set is intact.
    let machine = with_window_in_build(with_old_window(
        Machine::new("winorderwindow").with_old_install(State::Stopped),
    ));
    let env = machine.env();
    let mut progress = Progress::new(env.hooks);
    let window = machine.program_dir.join(WINDOW_EXE_NAME);
    let held = std::fs::OpenOptions::new().read(true).share_mode(0x1).open(&window).unwrap();
    let message =
        programs::copy_programs(&env, &machine.source_dir, &machine.program_dir, ALONE, &mut progress)
            .unwrap_err();
    drop(held);
    assert!(message.contains("keeps it from being replaced or renamed"), "{message}");
    assert!(message.ends_with("The installed programs were not changed."), "{message}");
    assert_eq!(installed(&machine, WINDOW_EXE_NAME), OLD_WINDOW_BYTES);
    assert_eq!(installed(&machine, CLI_EXE_NAME), b"command line program, old build");
    assert_eq!(installed(&machine, SERVICE_EXE_NAME), b"service program, old build");
    assert_eq!(Machine::names_in(&machine.program_dir), SIX_SORTED[2..]);
}

#[test]
fn a_window_held_open_without_sharing_stops_install_in_step_2_with_nothing_changed() {
    let machine = with_window_in_build(with_old_window(
        Machine::new("winheld").with_old_install(State::Running),
    ));
    let window = machine.program_dir.join(WINDOW_EXE_NAME);
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&window).unwrap();
    let (step, message, aftermath) = failure(install(&machine.env()).unwrap_err());
    drop(held);
    assert_eq!(step, "Step 2 (program folder)");
    assert_eq!(message, format!("{} Nothing was changed.", winfile::held_open(&window, "replaced")));
    assert!(
        aftermath.iter().any(|line| line.contains("the installed programs are as they were")),
        "{aftermath:?}"
    );
    // Before the service was touched: only the probe of step 1.
    assert_eq!(machine.events(), ["probe"]);
    assert_eq!(machine.control.state(), Some(State::Running));
    assert_eq!(installed(&machine, WINDOW_EXE_NAME), OLD_WINDOW_BYTES);
    assert_eq!(installed(&machine, CLI_EXE_NAME), b"command line program, old build");
    assert_eq!(installed(&machine, SERVICE_EXE_NAME), b"service program, old build");
    // The earlier install, which had no load and no overlay, as it was.
    assert_eq!(Machine::names_in(&machine.program_dir), SIX_SORTED[2..]);

    // A build without a window does not replace it, so a window held open
    // does not stand in its way.
    let machine = with_old_window(Machine::new("winheldkept").with_old_install(State::Running));
    let window = machine.program_dir.join(WINDOW_EXE_NAME);
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&window).unwrap();
    install(&machine.env()).unwrap();
    drop(held);
    assert_eq!(installed(&machine, WINDOW_EXE_NAME), OLD_WINDOW_BYTES);
    assert_eq!(installed(&machine, SERVICE_EXE_NAME), NEW_SERVICE_BYTES);
}

#[test]
fn a_window_that_is_running_is_renamed_aside_and_removed_by_the_next_install() {
    let machine = with_window_in_build(with_old_window(
        Machine::new("winrunning").with_old_install(State::Stopped),
    ));
    // A program that is running can be renamed and cannot be replaced. An
    // open handle that shares everything behaves the same way.
    let window = machine.program_dir.join(WINDOW_EXE_NAME);
    let held = std::fs::OpenOptions::new().read(true).share_mode(0x7).open(&window).unwrap();
    install(&machine.env()).unwrap();
    let aside = format!("{WINDOW_EXE_NAME}.old.{}", machine.hooks.now_ms.get());
    assert_eq!(std::fs::read(&window).unwrap(), NEW_WINDOW_BYTES);
    assert_eq!(installed(&machine, &aside), OLD_WINDOW_BYTES);
    assert_eq!(installed(&machine, CLI_EXE_NAME), NEW_CLI_BYTES);
    assert_eq!(installed(&machine, SERVICE_EXE_NAME), NEW_SERVICE_BYTES);
    let said = machine.said();
    assert!(
        said.contains(&format!(
            "was renamed aside and is removed by a later install or uninstall: {aside}"
        )),
        "{said}"
    );
    drop(held);
    machine.control.service.borrow_mut().as_mut().unwrap().1 = super::status(State::Stopped, None);
    install(&machine.env()).unwrap();
    assert_eq!(Machine::names_in(&machine.program_dir), SIX_SORTED);
}

#[test]
fn a_build_without_a_window_leaves_the_window_of_an_earlier_install_and_says_so() {
    let machine = with_old_window(Machine::new("winkept").with_old_install(State::Running));
    let report = install(&machine.env()).unwrap();
    let window = machine.program_dir.join(WINDOW_EXE_NAME);
    assert_eq!(installed(&machine, WINDOW_EXE_NAME), OLD_WINDOW_BYTES);
    assert_eq!(installed(&machine, SERVICE_EXE_NAME), NEW_SERVICE_BYTES);
    assert_eq!(installed(&machine, CLI_EXE_NAME), NEW_CLI_BYTES);
    assert_eq!(Machine::names_in(&machine.program_dir), SIX_SORTED);
    let line = format!(
        "No window in this build: {} holds no gputuner-window.exe; the window {} is from an \
         earlier install and was left where it is, and it may not match the service.",
        machine.source_dir.display(),
        window.display()
    );
    assert_eq!(line, no_window_line(&machine.source_dir, Some((&window, true))));
    let lines = &report.lines;
    assert_eq!(lines.iter().filter(|said| **said == line).count(), 1, "{lines:#?}");
    assert!(lines
        .iter()
        .any(|said| said.starts_with("Copied gputuner-service.exe, gputuner.exe, gputuner-remove.exe, gputuner-load.exe and gputuner-overlay.exe")));
    assert_eq!(
        lines[lines.len() - 2],
        format!(
            "Window: {} (from an earlier install; it may not match the service)",
            window.display()
        )
    );
    // Status shows it as installed, passing the file check.
    let report = status(&machine.env());
    assert_eq!(report.programs[3].check, Judged::Passes);

    // Over an install without one: said, and no line for a window.
    let machine = Machine::new("winnone").with_old_install(State::Running);
    let report = install(&machine.env()).unwrap();
    let line = format!(
        "No window in this build: {} holds no gputuner-window.exe.",
        machine.source_dir.display()
    );
    assert!(report.lines.contains(&line), "{:#?}", report.lines);
    assert!(!report.lines.iter().any(|said| said.starts_with("Window:")), "{:#?}", report.lines);
    assert_eq!(Machine::names_in(&machine.program_dir), super::PROGRAMS_SORTED);
}

#[test]
fn a_build_without_a_window_is_staged_without_one_and_an_earlier_staged_window_goes() {
    // First a build with a window is staged.
    let machine = with_window_in_build(Machine::new("winrestage"));
    staged(&machine);
    let dir = staging_of(&machine);
    assert_eq!(Machine::names_in(&dir), SIX_SORTED);
    // Then a build without one: the staging folder holds one build.
    std::fs::remove_file(machine.source_dir.join(WINDOW_EXE_NAME)).unwrap();
    machine.hooks.said.borrow_mut().clear();
    let staged = staged(&machine);
    assert!(!staged.window && staged.replaced);
    assert_eq!(staged.files.len(), 5);
    assert_eq!(Machine::names_in(&dir), super::PROGRAMS_SORTED);
    let window = dir.join(WINDOW_EXE_NAME);
    let line = format!(
        "No window in this build: {} holds no gputuner-window.exe; the window an earlier stage \
         put there, {}, was removed.",
        machine.source_dir.display(),
        window.display()
    );
    let lines = &staged.report.lines;
    assert_eq!(lines.iter().filter(|said| **said == line).count(), 1, "{lines:#?}");
    assert!(machine.said().contains("These five files are what install will put in the program folder"));
    assert_eq!(stage_json(&staged)["window_in_build"], json!(false));

    // Staged again without one: nothing to remove, the plain line.
    machine.hooks.said.borrow_mut().clear();
    let staged = super::super::stage::stage(&machine.env()).unwrap();
    let line = format!(
        "No window in this build: {} holds no gputuner-window.exe.",
        machine.source_dir.display()
    );
    assert!(staged.report.lines.contains(&line), "{:#?}", staged.report.lines);
}

#[test]
fn a_window_in_the_build_is_judged_as_the_other_two_are() {
    // A folder under the window's name: stage refuses it.
    let machine = Machine::new("winfolder");
    std::fs::create_dir(machine.source_dir.join(WINDOW_EXE_NAME)).unwrap();
    let (step, message, _) = failure(stage(&machine.env()).unwrap_err());
    assert_eq!(step, "Stage");
    assert!(message.contains("is a folder, not a program. Nothing was changed."), "{message}");
    assert!(!staging_of(&machine).exists());

    // Empty: no program is.
    let machine = Machine::new("winempty");
    std::fs::write(machine.source_dir.join(WINDOW_EXE_NAME), b"").unwrap();
    let (_, message, _) = failure(stage(&machine.env()).unwrap_err());
    assert!(message.contains("is empty, which no program is"), "{message}");

    // One another account can write: install refuses the build, before
    // anything is changed, as it would the command line program.
    let machine = with_window_in_build(Machine::new("winwritable"));
    Machine::grant(&machine.source_dir.join(WINDOW_EXE_NAME), "*S-1-5-32-545:M");
    let (step, message, _) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 1 (checks)");
    assert!(message.contains(&machine.source_dir.join(WINDOW_EXE_NAME).display().to_string()));
    assert!(message.contains("can be written by"), "{message}");
    assert!(machine.events().is_empty(), "{:?}", machine.events());
    assert!(!machine.program_dir.exists());
}

#[test]
fn the_program_folder_knows_the_window_and_its_leftovers_and_still_refuses_a_stranger() {
    for name in ["gputuner-window.exe", "GPUTuner-Window.EXE"] {
        assert_eq!(classify(name), Entry::Program, "{name}");
    }
    for name in ["gputuner-window.exe.new", "gputuner-window.exe.old.1794000000123"] {
        assert_eq!(classify(name), Entry::Leftover, "{name}");
    }
    for name in ["gputuner-window.exe.bak", "gputuner-window.exe.old.", "gputuner-window", "GPUTuner.dll"] {
        assert_eq!(classify(name), Entry::Unexpected, "{name}");
    }

    // The window's leftovers are removed at the start of install.
    let machine = with_window_in_build(with_old_window(
        Machine::new("winleftovers").with_old_install(State::Stopped),
    ));
    for name in ["gputuner-window.exe.new", "gputuner-window.exe.old.1794000000001"] {
        std::fs::write(machine.program_dir.join(name), b"left behind").unwrap();
    }
    install(&machine.env()).unwrap();
    assert_eq!(Machine::names_in(&machine.program_dir), SIX_SORTED);
    assert!(machine.said().contains("Removed leftovers of an earlier install"));

    // An entry beside the five is still refused, with nothing changed.
    let machine = with_window_in_build(with_old_window(
        Machine::new("winstranger").with_old_install(State::Running),
    ));
    std::fs::write(machine.program_dir.join("notes.txt"), b"a stranger's file").unwrap();
    let (step, message, _) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 2 (program folder)");
    assert!(message.contains("holds what install did not put there: notes.txt."), "{message}");
    assert_eq!(machine.events(), ["probe"]);
    assert_eq!(installed(&machine, WINDOW_EXE_NAME), OLD_WINDOW_BYTES);
}

#[test]
fn status_without_a_window_says_none_is_installed_and_that_this_is_not_a_fault() {
    let machine = Machine::new("winstatusnone");
    install(&machine.env()).unwrap();
    let report = status(&machine.env());
    assert_eq!(report.programs[5].name, WINDOW_EXE_NAME);
    assert_eq!(report.programs[5].check, Judged::Missing);
    let text = to_text(&report);
    assert!(
        text.contains(
            "  gputuner-window.exe: no window is installed (not a fault: a build may come \
             without one)\n"
        ),
        "{text}"
    );
    let value = status_json(&report);
    assert_eq!(value["programs"][5]["exists"], json!(false));
    assert_eq!(value["programs"][5]["optional"], json!(true));
    assert_eq!(value["programs"][5]["problem"], serde_json::Value::Null);
}

#[test]
fn an_upgrade_from_an_install_before_the_window_installs_it_with_the_new_list() {
    // Installed by an earlier build: its programs, with the lists it wrote
    // (Users read and run on the folder, inherited by all in it).
    let machine = with_window_in_build(Machine::new("winupgrade").with_old_install(State::Running));
    icacls(&machine.program_dir, &["/grant", "*S-1-5-32-545:(OI)(CI)(RX)"]);
    for name in [SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME] {
        icacls(&machine.program_dir.join(name), &["/inheritance:d"]);
    }
    install(&machine.env()).unwrap();
    assert_eq!(Machine::names_in(&machine.program_dir), SIX_SORTED);
    assert_eq!(installed(&machine, WINDOW_EXE_NAME), NEW_WINDOW_BYTES);
    four_lists_are_the_new_ones(&machine);
    let said = machine.said();
    // The folder is narrowed; the six programs are new files with the new
    // lists, so nothing else is.
    assert_eq!(said.matches("Narrowed").count(), 1, "{said}");
    assert!(said.contains("Narrowed the access list of the program folder"), "{said}");
    assert!(said.contains(
        "Copied gputuner-service.exe, gputuner.exe, gputuner-remove.exe, gputuner-load.exe, gputuner-overlay.exe and \
         gputuner-window.exe"
    ));
    assert_eq!(machine.control.state(), Some(State::Running));

    // Run from the program folder afterwards: nothing is copied, the window
    // is still said to be there.
    let mut machine = machine;
    machine.own_exe = machine.program_dir.join(CLI_EXE_NAME);
    let report = install(&machine.env()).unwrap();
    let lines = &report.lines;
    assert_eq!(
        lines[lines.len() - 2],
        format!("Window: {}", machine.program_dir.join(WINDOW_EXE_NAME).display())
    );
}
