use std::fs;
use std::process::{Command, Stdio};

use super::*;

/// Full name of the helper below, as the test harness filters by it.
const CHILD_TEST: &str = "dirs::tests::child_prints_the_folders";
/// Marks the one line of the child's output that the parent reads.
const MARK: &str = "GT-PLATFORM-DIRS ";

fn all_dirs() -> String {
    format!("{:?} {:?} {:?}", machine_data_dir(), legacy_data_dirs(), program_dir())
}

#[test]
fn a_volume_root_needs_a_letter_a_colon_and_a_backslash() {
    assert_eq!(volume_root(r"C:\WINDOWS").as_deref(), Some(r"C:\"));
    assert_eq!(volume_root(r"d:\").as_deref(), Some(r"d:\"));
    let bad = [
        "",
        "C",
        "C:",
        "C:Windows",
        r"\\server\share\x",
        r"\\?\C:\Windows",
        r"\Windows",
        r"1:\x",
        "C:/x",
    ];
    for bad in bad {
        assert_eq!(volume_root(bad), None, "{bad:?}");
    }
}

#[test]
fn only_plain_paths_on_a_drive_letter_are_accepted() {
    for good in [r"C:\", r"C:\Program Files", r"D:\Program Files\", r"C:\a\b.c\d e"] {
        assert!(is_drive_path(good), "{good:?}");
    }
    let bad = [
        r"\\server\share\Program Files",
        r"\\?\C:\Program Files",
        r"\\.\C:\Program Files",
        r"C:Program Files",
        r"C:\Program Files\..\Users",
        r"C:\.\x",
        r"C:\a\\b",
        r"C:\a:stream",
        r"C:\a/b",
        r"C:\a*",
        "C:\\a\0b",
        r"Program Files",
        "",
    ];
    for path in bad {
        assert!(!is_drive_path(path), "{path:?}");
    }
}

#[test]
fn the_folders_are_on_the_windows_volume_and_never_the_old_apps() {
    let volume = windows_volume().unwrap();
    let machine = machine_data_dir().unwrap();
    assert_eq!(machine, PathBuf::from(format!("{volume}ProgramData")).join(DATA_DIR_NAME));
    let legacy = legacy_data_dirs().unwrap();
    assert_eq!(legacy.len(), LEGACY_DIR_NAMES.len());
    for (dir, name) in legacy.iter().zip(LEGACY_DIR_NAMES) {
        assert_eq!(dir.parent(), machine.parent());
        assert!(dir.ends_with(name));
        assert_ne!(dir, &machine);
    }
    let program = program_dir().unwrap();
    assert!(program.ends_with(PROGRAM_DIR_NAME));
    assert!(is_drive_path(program.to_str().unwrap()));
    assert_ne!(program, machine);
}

/// The contract's rule for the folders the app's own folders sit in must
/// hold for the real ones on this machine, read as an ordinary user.
#[test]
fn program_data_and_program_files_pass_the_parent_check() {
    let machine = machine_data_dir().unwrap();
    secure_dir::check_parent(machine.parent().unwrap()).unwrap();
    let program = program_dir().unwrap();
    secure_dir::check_parent(program.parent().unwrap()).unwrap();
    // A folder this user owns, such as the temporary folder, does not.
    let refused = secure_dir::check_parent(&std::env::temp_dir());
    if crate::elevation::is_elevated() == Some(false) {
        assert!(matches!(refused, Err(SecureDirError::ParentOwner { .. })), "{refused:?}");
    }
}

/// Not a test of its own: the next test runs it in a child process whose
/// environment points everywhere else.
#[test]
#[ignore = "run by the_environment_does_not_move_the_folders"]
fn child_prints_the_folders() {
    println!("{MARK}{}", all_dirs());
}

#[test]
fn the_environment_does_not_move_the_folders() {
    let elsewhere = std::env::temp_dir().join("gt-platform-not-a-root");
    let mut child = Command::new(std::env::current_exe().unwrap());
    child.args(["--exact", CHILD_TEST, "--ignored", "--nocapture"]);
    let moved = [
        "ProgramData",
        "ALLUSERSPROFILE",
        "ProgramFiles",
        "ProgramW6432",
        "ProgramFiles(x86)",
        "LOCALAPPDATA",
        "windir",
    ];
    for var in moved {
        child.env(var, &elsewhere);
    }
    child.env("SystemDrive", "Q:");
    let output = child.stdin(Stdio::null()).stderr(Stdio::null()).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let seen = stdout.lines().find_map(|line| line.split_once(MARK).map(|(_, dirs)| dirs.trim()));
    assert_eq!(seen, Some(all_dirs().as_str()), "{stdout}");
    assert!(machine_data_dir().is_ok(), "the comparison above was not between two errors");
}

#[test]
fn files_are_compared_by_identity_not_by_spelling() {
    let dir = std::env::temp_dir().join(format!("gt-platform-dirs-{}-same", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("Sub Folder")).unwrap();
    let file = dir.join("Sub Folder").join("one.txt");
    let other = dir.join("two.txt");
    fs::write(&file, b"1").unwrap();
    fs::write(&other, b"1").unwrap();

    assert!(same_file(&file, &file).unwrap());
    assert!(same_file(&file, &dir.join("SUB FOLDER").join("ONE.TXT")).unwrap());
    let detour = dir.join("Sub Folder").join("..").join("sub folder").join("one.txt");
    assert!(same_file(&file, &detour).unwrap());
    assert!(!same_file(&file, &other).unwrap(), "equal contents are not the same file");
    assert!(same_file(&dir, &dir.join("Sub Folder").join("..")).unwrap());
    assert!(!same_file(&dir, &dir.join("Sub Folder")).unwrap());
    assert!(!same_file(&dir, &file).unwrap());
    // A second name for a file is the same file.
    let linked = dir.join("linked.txt");
    fs::hard_link(&file, &linked).unwrap();
    assert!(same_file(&file, &linked).unwrap());
    // Something that is not there cannot be compared.
    let missing = same_file(&file, &dir.join("absent.txt")).unwrap_err();
    assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);

    // A path through a junction leads to the same file; the junction itself
    // is its own entry, not the folder it points at.
    let link = dir.join("link");
    let made = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(dir.join("Sub Folder"))
        .output()
        .unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    assert!(same_file(&file, &link.join("one.txt")).unwrap());
    assert!(!same_file(&link, &dir.join("Sub Folder")).unwrap());
    fs::remove_dir(&link).unwrap();
    fs::remove_dir_all(&dir).unwrap();
}

/// Full name of the Start menu helper below, as the harness filters by it.
const START_MENU_CHILD_TEST: &str = "dirs::tests::child_prints_the_start_menu_folder";

/// The real all-users Start menu's programs folder on this machine passes
/// every level's judgment, read as an ordinary user. Only reads.
#[test]
fn the_real_start_menu_programs_folder_passes_and_is_under_program_data() {
    let programs = common_start_menu_programs().unwrap();
    let shown = programs.display().to_string();
    assert!(shown.ends_with(r"\ProgramData\Microsoft\Windows\Start Menu\Programs"), "{shown}");
    // On the Windows volume, beside the data folder.
    let data = machine_data_dir().unwrap();
    assert_eq!(programs.ancestors().nth(4), data.parent(), "{shown}");
}

/// Not a test of its own: the next test runs it in a child process whose
/// environment points everywhere else.
#[test]
#[ignore = "run by the_environment_does_not_move_the_start_menu_folder"]
fn child_prints_the_start_menu_folder() {
    println!("{MARK}{:?}", common_start_menu_programs());
}

#[test]
fn the_environment_does_not_move_the_start_menu_folder() {
    let elsewhere = std::env::temp_dir().join("gt-platform-not-a-start-menu");
    let mut child = Command::new(std::env::current_exe().unwrap());
    child.args(["--exact", START_MENU_CHILD_TEST, "--ignored", "--nocapture"]);
    for var in ["ProgramData", "ALLUSERSPROFILE", "SystemDrive"] {
        child.env(var, &elsewhere);
    }
    let output = child.stdin(Stdio::null()).stderr(Stdio::null()).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let seen = stdout.lines().find_map(|line| line.split_once(MARK).map(|(_, dir)| dir.trim()));
    let here = format!("{:?}", common_start_menu_programs());
    assert_eq!(seen, Some(here.as_str()), "{stdout}");
    assert!(here.starts_with("Ok("), "the comparison above was not between two errors: {here}");
}
