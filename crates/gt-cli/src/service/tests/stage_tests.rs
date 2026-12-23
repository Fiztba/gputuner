//! `stage`, install from what it staged, and the staging folder in
//! `uninstall` and `status`, against the fake machine. Everything happens in
//! folders under the temp directory.

use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use gt_platform::hash::sha256_hex;
use gt_platform::secure_dir::{
    self, AccessEntry, Trust, ACCESS_ALLOWED_ACE_TYPE, USERS_DATA_DIR_RIGHTS, USERS_GROUP_SID,
};
use gt_platform::token::{ADMINISTRATORS_GROUP_SID, LOCAL_SYSTEM_SID};
use gt_platform::{CLI_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, REMOVE_EXE_NAME, SERVICE_EXE_NAME, WARNING_PREFIX};
use gt_svcctl::State;
use serde_json::json;

use super::super::install::install;
use super::super::programs::MAX_PROGRAM_BYTES;
use super::super::checks::{source_problem, stage_advice, StageAdvice};
use super::super::stage::{read_program, stage, stage_from, to_json, Staged};
use super::super::status::{status, Judged};
use super::super::status_text::to_text;
use super::super::text;
use super::super::uninstall::uninstall;
use super::{failure, Machine, NEW_CLI_BYTES, NEW_LOAD_BYTES, NEW_OVERLAY_BYTES, NEW_REMOVE_BYTES, NEW_SERVICE_BYTES};

/// `FILE_ALL_ACCESS`, what SDDL's `FA` stands for.
const FULL_CONTROL: u32 = 0x001f_01ff;
/// `OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE`, SDDL's `OICI`.
const INHERITED_BY_ALL: u8 = 0x03;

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

/// The message of a failed stage, which must have been the stage step.
fn refused(machine: &Machine) -> String {
    let (step, message, aftermath) = failure(stage(&machine.env()).unwrap_err());
    assert_eq!(step, "Stage");
    assert!(aftermath.is_empty());
    message
}

/// Makes `link` a junction to `target`. `mklink /J` needs no privilege.
fn junction(link: &Path, target: &Path) {
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
}

/// A protected folder of the fake machine that is none of the app's.
fn elsewhere(machine: &Machine, name: &str) -> PathBuf {
    let dir = machine.data_dir.parent().unwrap().join(name);
    assert!(secure_dir::create_protected_dir(&dir, &machine.trust, secure_dir::Kind::Program)
        .unwrap());
    dir
}

#[test]
fn a_source_the_caller_owns_is_refused_with_the_new_rule_and_the_stage_command() {
    // On a real machine the trust is the machine's: SYSTEM and Administrators
    // only. The folder the tests unpack to is the caller's own.
    let mut machine = Machine::new("callerowned");
    machine.trust = Trust::machine();
    let own = machine.token.as_ref().unwrap().user_sid.clone();
    let (step, message, _) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 1 (checks)");
    for line in text::command_lines(&machine.own_exe, "stage") {
        assert!(message.contains(&format!("\n  {line}\n")), "{line:?} missing from: {message}");
    }
    for part in [
        &format!(
            "{} is owned by {own}, your own account, not by SYSTEM or Administrators.",
            machine.source_dir.display()
        ),
        "Install takes the programs only from a folder that SYSTEM or Administrators own and \
         nobody else can write",
        "Whoever can change these files before install becomes SYSTEM, and a program running as \
         you without elevation can change files you own.",
        "Nothing was changed.",
        // Nothing is installed on this machine: a first install.
        "No GPUTuner is installed on this machine yet, so no program here can be trusted to \
         check these files for you: compare the SHA-256 of each with the published values \
         first, with Windows' own Get-FileHash.",
        "with 'gputuner service stage' from this folder in this administrator terminal:",
        "\nIt prints the command that installs from there.",
    ] {
        assert!(message.contains(part), "{part:?} missing from: {message}");
    }
    assert!(!message.to_lowercase().contains("repair"), "{message}");
    assert!(machine.events().is_empty());
    assert!(!machine.program_dir.exists() && !machine.data_dir.exists());
    assert!(!staging_of(&machine).exists());
}

#[test]
fn an_upgrade_is_sent_to_the_installed_program_which_only_reads_the_build() {
    // With a GPUTuner installed in a program folder that passes the trust
    // check, the advice names it first, with the build's folder as --from.
    let machine = Machine::new("advice").with_old_install(State::Running);
    let advice = stage_advice(&machine.env(), &machine.program_dir, &machine.source_dir);
    let installed = machine.program_dir.join(CLI_EXE_NAME);
    assert_eq!(advice.by_installed, Some(text::stage_from_lines(&installed, &machine.source_dir)));
    assert_eq!(advice.by_this, text::command_lines(&machine.own_exe, "stage"));
    let lines = text::stage_from_lines(Path::new(r"C:\Program Files\GPUTuner2\gputuner.exe"), Path::new(r"C:\My Builds\it's new"));
    assert_eq!(
        lines,
        [
            r"PowerShell:      & 'C:\Program Files\GPUTuner2\gputuner.exe' service stage --from 'C:\My Builds\it''s new'",
            "Command Prompt:  \"C:\\Program Files\\GPUTuner2\\gputuner.exe\" service stage --from \"C:\\My Builds\\it's new\"",
        ]
    );
    let message = source_problem(Path::new(r"C:\Builds\new"), "is owned by someone", &advice);
    for part in [
        "Nothing was changed. The GPUTuner that is installed can copy the build's files into a \
         staging folder that only administrators can change. It reads them as files and runs \
         nothing from this folder; in this administrator terminal:",
        "If the installed GPUTuner is an older one that does not know 'stage', compare the \
         SHA-256 of each file with the published values first, with Windows' own Get-FileHash, \
         and then run this program's own:",
    ] {
        assert!(message.contains(part), "{part:?} missing from: {message}");
    }
    for line in advice.by_installed.iter().flatten().chain(&advice.by_this) {
        assert!(message.contains(&format!("\n  {line}")), "{line:?} missing from: {message}");
    }
    // The installed program's lines come before this program's own.
    let first = message.find(&advice.by_installed.as_ref().unwrap()[0]).unwrap();
    assert!(first < message.find(&advice.by_this[0]).unwrap());
    // Nothing installed, or a program folder that fails the trust check:
    // only this program's own way is named.
    let fresh = Machine::new("advicefresh");
    let none = stage_advice(&fresh.env(), &fresh.program_dir, &fresh.source_dir);
    assert_eq!(none, StageAdvice { by_installed: None, by_this: text::command_lines(&fresh.own_exe, "stage") });
    Machine::let_users_write(&machine.program_dir);
    assert_eq!(stage_advice(&machine.env(), &machine.program_dir, &machine.source_dir).by_installed, None);
}

#[test]
fn stage_from_a_folder_copies_that_folders_programs_and_runs_nothing_of_them() {
    // The program that stages is elsewhere (the installed one, on a real
    // machine); the build is in the folder given.
    let mut machine = Machine::new("stagefrom");
    let build = machine.source_dir.clone();
    let trusted = elsewhere(&machine, "installed");
    machine.own_exe = trusted.join(CLI_EXE_NAME);
    let staged = stage_from(&machine.env(), Some(&build)).unwrap_or_else(|e| panic!("{e}"));
    let dir = staging_of(&machine);
    assert_eq!(staged.source_dir, build);
    assert_eq!(std::fs::read(dir.join(SERVICE_EXE_NAME)).unwrap(), NEW_SERVICE_BYTES);
    assert_eq!(std::fs::read(dir.join(CLI_EXE_NAME)).unwrap(), NEW_CLI_BYTES);
    assert!(staged.report.lines.contains(&format!("Copied from {}:", build.display())));
    assert!(!staged.report.lines.iter().any(|line| line.starts_with("Note:")), "{:?}", staged.report.lines);
    // The folder given must be there, and be neither the staging folder
    // nor the program folder.
    let missing = build.join("no such folder");
    let (_, message, _) = failure(stage_from(&machine.env(), Some(&missing)).unwrap_err());
    assert!(message.contains("is not a folder that is there. Nothing was changed."), "{message}");
    let (_, message, _) = failure(stage_from(&machine.env(), Some(&dir)).unwrap_err());
    assert!(message.starts_with("The folder given with --from is the staging folder"), "{message}");
    assert!(message.contains("Give the folder a build was unpacked to."), "{message}");
}

#[test]
fn stage_started_from_a_folder_others_can_change_says_that_it_cannot_vouch_for_it() {
    let machine = Machine::new("stagenote");
    Machine::let_users_write(&machine.source_dir);
    let staged = staged(&machine);
    let note = staged.report.lines.iter().find(|line| line.starts_with("Note:")).expect("a note");
    for part in [
        &format!("this program was itself started from {}, which is not a folder that only administrators can change", machine.source_dir.display()),
        "It ran with your administrator rights, and so did anything Windows loaded from that folder with it; it cannot check that for you.",
        "let the installed program stage a new build, which it only reads:",
    ] {
        assert!(note.contains(part), "{part:?} missing from: {note}");
    }
    let installed = machine.program_dir.join(CLI_EXE_NAME);
    for line in text::stage_from_lines(&installed, &machine.source_dir) {
        assert!(staged.report.lines.contains(&format!("  {line}")), "{line:?}");
    }
    // From a folder that passes the trust check there is no such note.
    let trusted = Machine::new("stagenonote");
    let staged = super::stage_tests::staged(&trusted);
    assert!(!staged.report.lines.iter().any(|line| line.starts_with("Note:")));
}

#[test]
fn stage_creates_the_folder_protected_copies_the_five_programs_and_reports_their_hashes() {
    let machine = Machine::new("stage");
    let staged = staged(&machine);
    let dir = staging_of(&machine);
    assert_eq!(staged.dir, dir);
    assert!(staged.created && !staged.replaced);
    assert_eq!(staged.source_dir, machine.source_dir);

    // The owner and the protected access list of the environment's trust:
    // full control for the trusted accounts, inherited; for Users only what
    // it takes to see the folder and judge it, on the folder itself.
    let security = secure_dir::dir_security(&dir).unwrap();
    let own = machine.token.as_ref().unwrap().user_sid.clone();
    assert_eq!(security.owner_sid, own);
    let entry = |flags: u8, mask: u32, sid: &str| AccessEntry {
        ace_type: ACCESS_ALLOWED_ACE_TYPE,
        flags,
        mask,
        sid: sid.to_owned(),
    };
    assert_eq!(
        security.dacl.unwrap(),
        [
            entry(INHERITED_BY_ALL, FULL_CONTROL, LOCAL_SYSTEM_SID),
            entry(INHERITED_BY_ALL, FULL_CONTROL, ADMINISTRATORS_GROUP_SID),
            entry(INHERITED_BY_ALL, FULL_CONTROL, &own),
            entry(0, USERS_DATA_DIR_RIGHTS, USERS_GROUP_SID),
        ]
    );
    secure_dir::check_dir(&dir, &machine.trust).unwrap();

    // The five programs, byte for byte, each passing the file check, and
    // nothing else: the lock is gone with its handle.
    assert_eq!(Machine::names_in(&dir), super::PROGRAMS_SORTED);
    let expected = [
        (SERVICE_EXE_NAME, NEW_SERVICE_BYTES),
        (CLI_EXE_NAME, NEW_CLI_BYTES),
        (REMOVE_EXE_NAME, NEW_REMOVE_BYTES),
        (LOAD_EXE_NAME, NEW_LOAD_BYTES),
        (OVERLAY_EXE_NAME, NEW_OVERLAY_BYTES),
    ];
    assert_eq!(staged.files.len(), expected.len());
    for ((name, bytes), file) in expected.iter().zip(&staged.files) {
        let path = dir.join(name);
        assert_eq!(std::fs::read(&path).unwrap(), *bytes);
        secure_dir::check_file(&path, &machine.trust).unwrap();
        assert_eq!((file.name, &file.path), (*name, &path));
        assert_eq!(file.size, bytes.len() as u64);
        assert_eq!(file.sha256, sha256_hex(bytes).unwrap());
        assert_eq!(file.sha256.len(), 64);
    }

    let said = machine.said();
    let install = text::command_lines(&dir.join(CLI_EXE_NAME), "install");
    for part in [
        format!("Created the staging folder {}.", dir.display()),
        format!("Copied from {}:", machine.source_dir.display()),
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
            "  gputuner-remove.exe: {} bytes, SHA-256 {}",
            NEW_REMOVE_BYTES.len(),
            sha256_hex(NEW_REMOVE_BYTES).unwrap()
        ),
        "These five files are what install will put in the program folder: \
         gputuner-service.exe, which it registers to run as SYSTEM, gputuner.exe, \
         gputuner-remove.exe, gputuner-load.exe and gputuner-overlay.exe, which administrators run with their rights."
            .to_owned(),
        "Staging checks nothing about where they came from, so this is the moment to compare the \
         five SHA-256 values with the ones published for the release, or with a build you trust."
            .to_owned(),
        format!(
            "When they match, install from the staging folder in this administrator terminal:\n  \
             {}\n  {}\n",
            install[0], install[1]
        ),
        "Nothing else was changed: no service, no registry, no program folder and no data folder."
            .to_owned(),
    ] {
        assert!(said.contains(&part), "{part:?} missing from:\n{said}");
    }
    let staged_cli = dir.join(CLI_EXE_NAME);
    assert!(install[1].ends_with(&format!("\"{}\" service install", staged_cli.display())));
    assert_eq!(staged.install_command, install);
    assert_eq!(staged.report.lines, *machine.hooks.said.borrow());

    // Nothing but the staging folder was touched.
    assert!(machine.events().is_empty(), "{:?}", machine.events());
    assert!(!machine.program_dir.exists() && !machine.data_dir.exists());
    assert_eq!(machine.ways_out.registered.get(), Some(false));

    // The same facts as JSON.
    let value = to_json(&staged);
    assert_eq!(value["staging_folder"], dir.display().to_string());
    assert_eq!(value["source_folder"], machine.source_dir.display().to_string());
    assert_eq!(value["created"], json!(true));
    assert_eq!(value["replaced_earlier_copies"], json!(false));
    assert_eq!(value["checked_origin"], json!(false));
    assert_eq!(value["files"][0]["name"], SERVICE_EXE_NAME);
    assert_eq!(value["files"][0]["path"], dir.join(SERVICE_EXE_NAME).display().to_string());
    assert_eq!(value["files"][0]["size_bytes"], json!(NEW_SERVICE_BYTES.len()));
    assert_eq!(value["files"][0]["sha256"], sha256_hex(NEW_SERVICE_BYTES).unwrap());
    assert_eq!(value["files"][1]["sha256"], sha256_hex(NEW_CLI_BYTES).unwrap());
    assert_eq!(value["files"][2]["name"], REMOVE_EXE_NAME);
    assert_eq!(value["files"][2]["sha256"], sha256_hex(NEW_REMOVE_BYTES).unwrap());
    assert_eq!(value["files"].as_array().unwrap().len(), 5);
    assert_eq!(value["install_command"], json!(install));
    assert!(value["note"].as_str().unwrap().contains("compare the SHA-256 values"));
}

#[test]
fn a_second_stage_replaces_the_copies_and_what_an_interrupted_one_left() {
    let machine = Machine::new("restage");
    staged(&machine);
    let dir = staging_of(&machine);
    // A newer build is unpacked over the old one; an interrupted stage left
    // a `.new` file and its lock.
    std::fs::write(machine.source_dir.join(SERVICE_EXE_NAME), b"service program, newer").unwrap();
    std::fs::write(machine.source_dir.join(CLI_EXE_NAME), b"command line program, newer").unwrap();
    std::fs::write(dir.join("gputuner.exe.new"), b"half written").unwrap();
    std::fs::write(dir.join("stage.lock"), b"").unwrap();
    machine.hooks.said.borrow_mut().clear();

    let staged = staged(&machine);
    assert!(!staged.created && staged.replaced);
    assert_eq!(Machine::names_in(&dir), super::PROGRAMS_SORTED);
    assert_eq!(std::fs::read(dir.join(SERVICE_EXE_NAME)).unwrap(), b"service program, newer");
    assert_eq!(std::fs::read(dir.join(CLI_EXE_NAME)).unwrap(), b"command line program, newer");
    assert_eq!(staged.files[0].sha256, sha256_hex(b"service program, newer").unwrap());
    let said = machine.said();
    assert!(
        said.contains(&format!(
            "The staging folder {} passes the trust check; the earlier copies in it were replaced.",
            dir.display()
        )),
        "{said}"
    );
    assert!(to_json(&staged)["replaced_earlier_copies"] == json!(true));
}

/// The entries beside the staging folder that it was set aside as, sorted.
fn set_aside_beside(machine: &Machine) -> Vec<PathBuf> {
    let dir = staging_of(machine);
    let name = dir.file_name().unwrap().to_string_lossy().into_owned();
    let prefix = format!("{name}.untrusted-{}-", machine.hooks.now_ms.get() / 1000);
    let parent = dir.parent().unwrap();
    let found: Vec<PathBuf> = Machine::names_in(parent)
        .into_iter()
        .filter(|entry| entry.starts_with(&prefix))
        .map(|entry| parent.join(entry))
        .collect();
    for path in &found {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(name.len(), prefix.len() + 16, "sixteen unpredictable digits: {name}");
    }
    found
}

/// Checks that the staging folder now in place passes the check and holds
/// the three programs of the source folder.
fn freshly_staged(machine: &Machine, staged: &Staged) {
    let dir = staging_of(machine);
    secure_dir::check_dir(&dir, &machine.trust).unwrap();
    assert!(staged.created && !staged.replaced);
    assert_eq!(Machine::names_in(&dir), super::PROGRAMS_SORTED);
    for name in [SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME] {
        let source = std::fs::read(machine.source_dir.join(name)).unwrap();
        assert_eq!(std::fs::read(dir.join(name)).unwrap(), source);
        secure_dir::check_file(&dir.join(name), &machine.trust).unwrap();
    }
}

#[test]
fn a_staging_folder_that_is_a_junction_is_set_aside_and_nothing_is_written_where_it_points() {
    let machine = Machine::new("stagejunction");
    let target = elsewhere(&machine, "target");
    std::fs::write(target.join("theirs.txt"), b"not the app's").unwrap();
    let dir = staging_of(&machine);
    junction(&dir, &target);
    let staged = staged(&machine);
    freshly_staged(&machine, &staged);
    let aside = set_aside_beside(&machine);
    assert_eq!(staged.set_aside, aside);
    assert_eq!(aside.len(), 1, "{aside:?}");
    // What was set aside is the junction itself (a reparse point), and
    // nothing was written where it points.
    let attributes = std::fs::symlink_metadata(&aside[0]).unwrap().file_attributes();
    assert_ne!(attributes & 0x400, 0, "{attributes:#x}");
    assert_eq!(Machine::names_in(&target), ["theirs.txt"]);
    let said = machine.said();
    for part in [
        format!(
            "Set aside {} as {}: it is a junction or link, not a real directory.",
            dir.display(),
            aside[0].display()
        ),
        "Stage reads and uses nothing in it, and an administrator may delete it.".to_owned(),
        format!("Created the staging folder {}.", dir.display()),
    ] {
        assert!(said.contains(&part), "{part:?} missing from:\n{said}");
    }
    // No Explorer sentence: this is not an entry for the caller's account.
    assert!(!said.contains("File Explorer"), "{said}");
}

#[test]
fn a_staging_folder_another_account_can_change_is_set_aside_unread_and_the_stage_succeeds() {
    let machine = Machine::new("stageuntrusted");
    staged(&machine);
    let dir = staging_of(&machine);
    Machine::let_users_write(&dir);
    // What lies in the untrusted folder is not read or used: a newer build
    // is staged from the source, and the copies set aside stay as they were.
    std::fs::write(dir.join("planted.dll"), b"a stranger's file").unwrap();
    std::fs::write(machine.source_dir.join(SERVICE_EXE_NAME), b"service program, newer").unwrap();
    std::fs::write(machine.source_dir.join(CLI_EXE_NAME), b"command line program, newer").unwrap();
    machine.hooks.said.borrow_mut().clear();

    let staged = staged(&machine);
    freshly_staged(&machine, &staged);
    let aside = set_aside_beside(&machine);
    assert_eq!(staged.set_aside, aside);
    assert_eq!(aside.len(), 1, "{aside:?}");
    assert_eq!(
        Machine::names_in(&aside[0]),
        [LOAD_EXE_NAME, OVERLAY_EXE_NAME, REMOVE_EXE_NAME, SERVICE_EXE_NAME, CLI_EXE_NAME, "planted.dll"]
    );
    assert_eq!(std::fs::read(aside[0].join(SERVICE_EXE_NAME)).unwrap(), NEW_SERVICE_BYTES);
    assert_eq!(std::fs::read(aside[0].join(CLI_EXE_NAME)).unwrap(), NEW_CLI_BYTES);
    assert_eq!(staged.files[0].sha256, sha256_hex(b"service program, newer").unwrap());
    let said = machine.said();
    for part in [
        format!(
            "Set aside {} as {}: it can be written by S-1-5-32-545",
            dir.display(),
            aside[0].display()
        ),
        "Stage reads and uses nothing in it, and an administrator may delete it.".to_owned(),
        format!("Created the staging folder {}.", dir.display()),
    ] {
        assert!(said.contains(&part), "{part:?} missing from:\n{said}");
    }
    assert!(!said.contains("File Explorer"), "{said}");
    assert_eq!(staged.report.lines, *machine.hooks.said.borrow());
    let value = to_json(&staged);
    assert_eq!(value["set_aside"], json!([aside[0].display().to_string()]));
    assert_eq!(value["created"], json!(true));
    // Nothing but the staging folder was touched.
    assert!(machine.events().is_empty(), "{:?}", machine.events());
    assert!(!machine.program_dir.exists() && !machine.data_dir.exists());
}

#[test]
fn a_staging_folder_that_cannot_be_set_aside_stops_stage_after_three_attempts() {
    let machine = Machine::new("stagestuck");
    staged(&machine);
    let dir = staging_of(&machine);
    Machine::let_users_write(&dir);
    // Whoever made the folder keeps a file in it open: Windows then refuses
    // to rename the folder.
    std::fs::write(dir.join("held.txt"), b"x").unwrap();
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(dir.join("held.txt"))
        .unwrap();
    machine.hooks.said.borrow_mut().clear();
    let (step, message, aftermath) = failure(stage(&machine.env()).unwrap_err());
    drop(held);
    assert_eq!(step, "Stage");
    assert!(aftermath.is_empty());
    let me = machine.token.as_ref().unwrap().user_sid.clone();
    for part in [
        format!("The staging folder {} is still not trusted (it can be written by", dir.display()),
        "after 3 attempts to set it aside (the last rename failed: it MoveFileExW failed"
            .to_owned(),
        format!("It is owned by {me}"),
        "a process of that account may be holding it open".to_owned(),
        "then run stage again.".to_owned(),
    ] {
        assert!(message.contains(&part), "{part:?} missing from: {message}");
    }
    // Three renames, each after a pause but the first: the attempts are
    // bounded and nothing waited for long.
    assert_eq!(gt_svcctl::Clock::now(&machine.clock), std::time::Duration::from_millis(750));
    assert!(set_aside_beside(&machine).is_empty());
    assert_eq!(
        Machine::names_in(&dir),
        [LOAD_EXE_NAME, OVERLAY_EXE_NAME, REMOVE_EXE_NAME, SERVICE_EXE_NAME, CLI_EXE_NAME, "held.txt"]
    );
    assert!(machine.said().is_empty(), "{}", machine.said());
}

#[test]
fn a_trusted_staging_folder_that_holds_a_strangers_file_is_still_refused() {
    // A stranger's file, and a folder under a program's own name: refused
    // with the list, and the copies are not replaced.
    let machine = Machine::new("stagestranger");
    staged(&machine);
    let dir = staging_of(&machine);
    std::fs::write(dir.join("helper.dll"), b"a stranger's file").unwrap();
    std::fs::create_dir(dir.join("gputuner.exe.new")).unwrap();
    std::fs::write(machine.source_dir.join(CLI_EXE_NAME), b"command line program, newer").unwrap();
    let message = refused(&machine);
    for part in [
        format!(
            "The staging folder {} holds what stage did not put there: gputuner.exe.new, \
             helper.dll.",
            dir.display()
        ),
        "changed nothing in it".to_owned(),
        "Nothing was changed.".to_owned(),
    ] {
        assert!(message.contains(&part), "{part:?} missing from: {message}");
    }
    assert_eq!(std::fs::read(dir.join(CLI_EXE_NAME)).unwrap(), NEW_CLI_BYTES);
    assert_eq!(
        Machine::names_in(&dir),
        [LOAD_EXE_NAME, OVERLAY_EXE_NAME, REMOVE_EXE_NAME, SERVICE_EXE_NAME, "gputuner.exe", "gputuner.exe.new", "helper.dll"]
    );
    assert!(machine.events().is_empty());
}

#[test]
fn a_source_program_that_is_a_link_a_folder_missing_empty_or_over_the_cap_is_refused() {
    let check = |name: &str, prepare: &dyn Fn(&Path), expected: &str| {
        let machine = Machine::new(name);
        let program = machine.source_dir.join(CLI_EXE_NAME);
        prepare(&program);
        let message = refused(&machine);
        let expected = format!("{} {expected}", program.display());
        assert!(message.contains(&expected), "{expected:?} missing from: {message}");
        assert!(message.ends_with("Nothing was changed."), "{message}");
        assert!(!staging_of(&machine).exists(), "{name}");
        assert!(machine.events().is_empty());
    };
    check(
        "srcjunction",
        &|program| {
            std::fs::remove_file(program).unwrap();
            let target = program.with_file_name("real-folder");
            std::fs::create_dir(&target).unwrap();
            junction(program, &target);
        },
        "is a junction or link, not a real file.",
    );
    check(
        "srcfolder",
        &|program| {
            std::fs::remove_file(program).unwrap();
            std::fs::create_dir(program).unwrap();
        },
        "is a folder, not a program.",
    );
    check("srcmissing", &|program| std::fs::remove_file(program).unwrap(), "is missing.");
    check("srcempty", &|program| std::fs::write(program, b"").unwrap(), "is empty");
    check(
        "srclarge",
        &|program| {
            let file = std::fs::OpenOptions::new().write(true).open(program).unwrap();
            file.set_len(MAX_PROGRAM_BYTES + 1).unwrap();
        },
        &format!(
            "is {} bytes long, more than the {MAX_PROGRAM_BYTES} bytes accepted.",
            MAX_PROGRAM_BYTES + 1
        ),
    );
    // A symbolic link to a file can be made only with a privilege or in
    // developer mode; where it can, it is refused too.
    let machine = Machine::new("srcsymlink");
    let program = machine.source_dir.join(SERVICE_EXE_NAME);
    let real = machine.source_dir.join("real-service.bin");
    std::fs::rename(&program, &real).unwrap();
    if std::os::windows::fs::symlink_file(&real, &program).is_ok() {
        let message = refused(&machine);
        assert!(message.contains("is a junction or link, not a real file."), "{message}");
        assert!(!staging_of(&machine).exists());
    }
}

#[test]
fn reading_a_program_that_is_running_works() {
    // The program a stage runs as is one of the two it reads. This test's
    // own program is running, so it shows that the read's share mode
    // (others may read, nobody may write) is compatible with that.
    let exe = std::env::current_exe().unwrap();
    let bytes = read_program(&exe).unwrap();
    assert_eq!(bytes.len() as u64, std::fs::metadata(&exe).unwrap().len());
}

#[test]
fn stage_without_rights_is_refused_as_install_is() {
    let machine = Machine::new("stagerights").without_rights();
    let error = stage(&machine.env()).unwrap_err();
    assert_eq!(error.exit_code(), 3);
    let text = error.to_string();
    assert!(text.contains("'gputuner service stage' needs administrator rights"), "{text}");
    assert!(text.contains("Nothing was changed."), "{text}");
    assert!(text.ends_with(" service stage"), "{text}");
    assert!(!staging_of(&machine).exists());
    assert!(machine.events().is_empty() && machine.hooks.said.borrow().is_empty());
}

#[test]
fn stage_refuses_to_run_from_the_staging_folder_or_the_program_folder() {
    let mut machine = Machine::new("stageself");
    staged(&machine);
    let dir = staging_of(&machine);
    machine.own_exe = dir.join(CLI_EXE_NAME);
    let message = refused(&machine);
    assert!(message.contains("Stage runs from the staging folder"), "{message}");
    assert_eq!(std::fs::read(dir.join(CLI_EXE_NAME)).unwrap(), NEW_CLI_BYTES);

    let mut machine = Machine::new("stageprogram").with_old_install(State::Running);
    machine.own_exe = machine.program_dir.join(CLI_EXE_NAME);
    let message = refused(&machine);
    assert!(message.contains("Stage runs from the program folder"), "{message}");
    assert!(!staging_of(&machine).exists());
}

#[test]
fn install_from_the_staged_folder_waits_for_a_stage_that_is_under_way() {
    let mut machine = Machine::new("stagedlocked");
    staged(&machine);
    let dir = staging_of(&machine);
    machine.own_exe = dir.join(CLI_EXE_NAME);
    // A stage holds its lock: install changes nothing and says who is in
    // the way.
    let lock = super::super::folders::take_named_lock(
        &machine.env(),
        &dir,
        super::super::staging::STAGE_LOCK_NAME,
        super::super::staging::STAGING_KIND,
    )
    .unwrap();
    let (step, message, aftermath) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 1 (checks)");
    assert!(message.contains("Another 'gputuner service' command is running"), "{message}");
    assert!(message.ends_with("Nothing was changed."), "{message}");
    assert!(aftermath.is_empty() && machine.events().is_empty());
    assert!(!machine.program_dir.exists());
    // Once the stage is done, install goes through, and its own lock is gone
    // again afterwards.
    drop(lock);
    install(&machine.env()).unwrap();
    assert_eq!(std::fs::read(machine.program_dir.join(SERVICE_EXE_NAME)).unwrap(), NEW_SERVICE_BYTES);
    assert_eq!(Machine::names_in(&dir), super::PROGRAMS_SORTED);
}

#[test]
fn install_from_the_staged_folder_succeeds_and_uninstall_removes_that_folder() {
    let mut machine = Machine::new("stagedinstall");
    staged(&machine);
    let dir = staging_of(&machine);
    // The command stage printed: the staged gputuner.exe, service install.
    machine.own_exe = dir.join(CLI_EXE_NAME);
    install(&machine.env()).unwrap();
    let installed = |name: &str| std::fs::read(machine.program_dir.join(name)).unwrap();
    assert_eq!(installed(SERVICE_EXE_NAME), NEW_SERVICE_BYTES);
    assert_eq!(installed(CLI_EXE_NAME), NEW_CLI_BYTES);
    let said = machine.said();
    assert!(
        said.contains(&format!(
            "Copied gputuner-service.exe, gputuner.exe, gputuner-remove.exe, gputuner-load.exe and gputuner-overlay.exe from {} to {}.",
            dir.display(),
            machine.program_dir.display()
        )),
        "{said}"
    );
    assert_eq!(machine.control.state(), Some(State::Running));

    // Status says the staging folder is there.
    let report = status(&machine.env());
    assert_eq!(report.staging_folder.check, Judged::Passes);
    assert_eq!(report.staging_folder.path.as_ref().unwrap(), &dir);
    let text = to_text(&report);
    assert!(
        text.contains(&format!("\nStaging folder {}: passes the trust check\n", dir.display())),
        "{text}"
    );

    // Uninstall from another folder: the staging folder goes with the rest.
    machine.own_exe = machine.source_dir.join(CLI_EXE_NAME);
    machine.hooks.said.borrow_mut().clear();
    uninstall(&machine.env()).unwrap();
    let said = machine.said();
    let removed = format!("Removed the staging folder {} and the copies in it.", dir.display());
    assert!(said.contains(&removed), "{said}");
    assert!(!said.contains(WARNING_PREFIX), "{said}");
    assert!(!said.contains("The staging folder is still there"), "{said}");
    assert!(!dir.exists() && !machine.program_dir.exists());
}

#[test]
fn uninstall_leaves_a_staging_folder_it_cannot_vouch_for_and_says_so() {
    // A stranger's file in it.
    let machine = Machine::new("unstagestranger").with_old_install(State::Stopped);
    staged(&machine);
    let dir = staging_of(&machine);
    std::fs::write(dir.join("notes.txt"), b"a stranger's file").unwrap();
    uninstall(&machine.env()).unwrap();
    let said = machine.said();
    for part in [
        format!(
            "{WARNING_PREFIX}The staging folder {} holds what stage did not put there \
             (notes.txt), so it was left as it is.",
            dir.display()
        ),
        "The staging folder is still there (see above).".to_owned(),
    ] {
        assert!(said.contains(&part), "{part:?} missing from:\n{said}");
    }
    assert_eq!(
        Machine::names_in(&dir),
        [LOAD_EXE_NAME, OVERLAY_EXE_NAME, REMOVE_EXE_NAME, SERVICE_EXE_NAME, CLI_EXE_NAME, "notes.txt"]
    );

    // One another account can change: nothing in it is deleted.
    let machine = Machine::new("unstageuntrusted").with_old_install(State::Stopped);
    staged(&machine);
    let dir = staging_of(&machine);
    Machine::let_users_write(&dir);
    uninstall(&machine.env()).unwrap();
    let said = machine.said();
    let untrusted = format!("{WARNING_PREFIX}The staging folder {} is not trusted", dir.display());
    assert!(said.contains(&untrusted), "{said}");
    assert_eq!(Machine::names_in(&dir), super::PROGRAMS_SORTED);

    // Run from the staging folder: the program it runs from stays, and so
    // does the folder.
    let mut machine = Machine::new("unstageself").with_old_install(State::Stopped);
    staged(&machine);
    let dir = staging_of(&machine);
    machine.own_exe = dir.join(CLI_EXE_NAME);
    uninstall(&machine.env()).unwrap();
    let said = machine.said();
    let left = format!(
        "{WARNING_PREFIX}From the staging folder {}, these are still in use and were left in \
         place: gputuner.exe.",
        dir.display()
    );
    assert!(said.contains(&left), "{said}");
    assert_eq!(Machine::names_in(&dir), [CLI_EXE_NAME]);
}
