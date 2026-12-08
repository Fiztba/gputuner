//! Step 9 of install, the Start menu's shortcut, with its removal by
//! uninstall and its line in `status`: against the fake Start menu, whose
//! programs folder is under the machine's temp folder. Nothing here writes
//! into the real Start menu.

use std::path::{Path, PathBuf};

use gt_platform::{CLI_EXE_NAME, WARNING_PREFIX, WINDOW_EXE_NAME};
use gt_svcctl::State;
use serde_json::{json, Value};

use super::super::install::install;
use super::super::status::status;
use super::super::status_json::to_json;
use super::super::status_text::to_text;
use super::super::uninstall::uninstall;
use super::Machine;

/// Where the fake Start menu's shortcut goes.
fn link_of(machine: &Machine) -> PathBuf {
    machine.start_menu.dir.join("GPUTuner.lnk")
}

/// Puts a window into the folder the build was unpacked to.
fn with_window_in_build(machine: Machine) -> Machine {
    std::fs::write(machine.source_dir.join(WINDOW_EXE_NAME), b"window, new build").unwrap();
    machine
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

#[test]
fn install_writes_the_shortcut_to_the_installed_window_anew_each_time() {
    let machine = with_window_in_build(Machine::new("lnkwrite"));
    let report = install(&machine.env()).unwrap();
    let link = link_of(&machine);
    let window = machine.program_dir.join(WINDOW_EXE_NAME);
    // Pointing to the installed window by its full path, with the program
    // folder as its working folder.
    assert_eq!(
        *machine.start_menu.written.borrow(),
        [(link.clone(), window.clone(), machine.program_dir.clone())]
    );
    assert_eq!(
        std::fs::read_to_string(&link).unwrap(),
        format!("{}\n{}", window.display(), machine.program_dir.display())
    );
    let line = format!(
        "Wrote the Start menu shortcut {}, which starts {}.",
        link.display(),
        window.display()
    );
    let lines = &report.lines;
    let at = lines.iter().position(|said| *said == line).expect("the shortcut's line");
    // After step 8, before step 10 and the summary.
    let actions = lines.iter().position(|said| said.starts_with("Set the failure actions")).unwrap();
    assert!(actions < at, "{lines:#?}");
    assert!(lines[at + 1].starts_with("Wrote the entry under Installed apps"), "{lines:#?}");
    assert!(lines[at + 2].starts_with("The GPUTuner service is installed"), "{lines:#?}");

    // Written anew by the next install, also one run from the program folder.
    let mut machine = machine;
    machine.own_exe = machine.program_dir.join(CLI_EXE_NAME);
    std::fs::write(&link, b"changed by hand").unwrap();
    install(&machine.env()).unwrap();
    assert_eq!(machine.start_menu.written.borrow().len(), 2);
    assert_eq!(
        std::fs::read_to_string(&link).unwrap(),
        format!("{}\n{}", window.display(), machine.program_dir.display())
    );
}

#[test]
fn without_a_window_no_shortcut_is_written_and_none_is_mentioned() {
    let machine = Machine::new("lnknone");
    install(&machine.env()).unwrap();
    assert!(machine.start_menu.written.borrow().is_empty());
    assert!(!link_of(&machine).exists());
    assert!(!machine.said().contains("Start menu"), "{}", machine.said());

    // A window an earlier install left is installed, so it gets one.
    let machine = Machine::new("lnkearlier").with_old_install(State::Running);
    let window = machine.program_dir.join(WINDOW_EXE_NAME);
    std::fs::write(&window, b"window, old build").unwrap();
    install(&machine.env()).unwrap();
    assert_eq!(machine.start_menu.written.borrow()[0].1, window);
}

#[test]
fn a_shortcut_that_cannot_be_written_is_said_and_the_install_stands() {
    let machine = with_window_in_build(Machine::new("lnkfails"));
    *machine.start_menu.write_fails.borrow_mut() = Some("access is denied".to_owned());
    let report = install(&machine.env()).unwrap();
    let line = format!(
        "{WARNING_PREFIX}The Start menu shortcut {} could not be written: access is denied. The \
         install is complete without it.",
        link_of(&machine).display()
    );
    assert_eq!(report.lines.iter().filter(|said| **said == line).count(), 1, "{:#?}", report.lines);
    assert_eq!(machine.control.state(), Some(State::Running));
    assert!(report.lines.last().unwrap().starts_with("Data: "), "{:#?}", report.lines);

    // The folder cannot be located.
    let machine = with_window_in_build(Machine::new("lnknopath"));
    // As the real one says a level that fails its judgment.
    let level = concat!(
        r"the folder C:\ProgramData\Microsoft\Windows\Start Menu\Programs cannot be used ",
        "(is a junction or link, not a real directory)"
    );
    *machine.start_menu.path_fails.borrow_mut() = Some(level.to_owned());
    let report = install(&machine.env()).unwrap();
    assert!(
        report.lines.contains(&format!(
            "{WARNING_PREFIX}The Start menu shortcut was not written: the Start menu's programs \
             folder for all users cannot be located ({level}). The install is complete without it."
        )),
        "{:#?}",
        report.lines
    );

    // Something that is not a plain file stands under its name: nothing is
    // written through it.
    let machine = with_window_in_build(Machine::new("lnkfolder"));
    let link = link_of(&machine);
    std::fs::create_dir(&link).unwrap();
    let report = install(&machine.env()).unwrap();
    assert!(machine.start_menu.written.borrow().is_empty());
    assert!(
        report.lines.contains(&format!(
            "{WARNING_PREFIX}The Start menu shortcut {} was not written: what stands under its \
             name is not a plain file (a folder or a link), and install writes through nothing. \
             The install is complete without it.",
            link.display()
        )),
        "{:#?}",
        report.lines
    );
    assert!(link.is_dir() && Machine::names_in(&link).is_empty());

    // A junction under its name: install does not write through it.
    let machine = with_window_in_build(Machine::new("lnkjunctionwrite"));
    let elsewhere = machine.data_dir.with_file_name("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    let link = link_of(&machine);
    junction(&link, &elsewhere);
    install(&machine.env()).unwrap();
    assert!(machine.start_menu.written.borrow().is_empty());
    assert!(Machine::names_in(&elsewhere).is_empty());
    assert!(machine.said().contains("install writes through nothing"), "{}", machine.said());
    std::fs::remove_dir(&link).unwrap();

    // A folder under its name: uninstall leaves it, with what is in it.
    let machine = Machine::new("lnkfolderkept");
    let link = link_of(&machine);
    std::fs::create_dir(&link).unwrap();
    std::fs::write(link.join("keep.txt"), b"kept").unwrap();
    uninstall(&machine.env()).unwrap();
    assert_eq!(std::fs::read(link.join("keep.txt")).unwrap(), b"kept");
    assert!(machine.said().contains("is not a plain file (a folder or a link)"), "{}", machine.said());
}

#[test]
fn uninstall_removes_a_plain_shortcut_and_follows_nothing_else() {
    let machine = with_window_in_build(Machine::new("lnkremove"));
    install(&machine.env()).unwrap();
    let link = link_of(&machine);
    assert!(link.is_file());
    machine.hooks.said.borrow_mut().clear();
    uninstall(&machine.env()).unwrap();
    assert!(!link.exists());
    let said = machine.said();
    assert!(said.contains(&format!("Removed the Start menu shortcut {}.", link.display())), "{said}");

    // Again: nothing there, nothing said about it.
    machine.hooks.said.borrow_mut().clear();
    uninstall(&machine.env()).unwrap();
    assert!(!machine.said().contains("Start menu"), "{}", machine.said());

    // A junction under its name: left, and what it points to untouched.
    let machine = Machine::new("lnkjunction");
    let elsewhere = machine.data_dir.with_file_name("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("keep.txt"), b"kept").unwrap();
    let link = link_of(&machine);
    junction(&link, &elsewhere);
    uninstall(&machine.env()).unwrap();
    assert!(std::fs::symlink_metadata(&link).is_ok(), "the junction was removed");
    assert_eq!(std::fs::read(elsewhere.join("keep.txt")).unwrap(), b"kept");
    let said = machine.said();
    assert!(
        said.contains(&format!(
            "{WARNING_PREFIX}{} is not a plain file (a folder or a link), so it was left as it is \
             and nothing it points to was touched.",
            link.display()
        )),
        "{said}"
    );
    // The summary points to the warning above and is not one itself.
    let summary = "\nSomething is still there under the Start menu shortcut's name";
    assert!(said.contains(summary), "{said}");
    std::fs::remove_dir(&link).unwrap();

    // A shortcut that cannot be removed is said, and uninstall finishes.
    let machine = with_window_in_build(Machine::new("lnkheld"));
    install(&machine.env()).unwrap();
    let link = link_of(&machine);
    let held = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).share_mode(0).open(&link).unwrap()
    };
    machine.hooks.said.borrow_mut().clear();
    uninstall(&machine.env()).unwrap();
    drop(held);
    let said = machine.said();
    assert!(
        said.contains(&format!(
            "{WARNING_PREFIX}The Start menu shortcut {} could not be removed (",
            link.display()
        )),
        "{said}"
    );
    assert!(said.contains("the installed programs are gone"), "{said}");
    assert!(link.is_file());
}

#[test]
fn status_says_in_one_line_whether_the_shortcut_is_there() {
    let machine = with_window_in_build(Machine::new("lnkstatus"));
    let link = link_of(&machine);
    let report = status(&machine.env());
    let text = to_text(&report);
    assert!(text.contains(&format!("\nStart menu shortcut {}: not there\n", link.display())), "{text}");
    let value = to_json(&report);
    assert_eq!(value["start_menu_shortcut"]["path"], link.display().to_string());
    assert_eq!(value["start_menu_shortcut"]["exists"], json!(false));

    install(&machine.env()).unwrap();
    let report = status(&machine.env());
    let text = to_text(&report);
    assert!(text.contains(&format!("\nStart menu shortcut {}: there\n", link.display())), "{text}");
    let value = to_json(&report);
    assert_eq!(value["start_menu_shortcut"]["exists"], json!(true));
    assert_eq!(value["start_menu_shortcut"]["plain_file"], json!(true));
    assert_eq!(value["start_menu_shortcut"]["path_problem"], Value::Null);

    // Not a plain file; a path that cannot be worked out.
    std::fs::remove_file(&link).unwrap();
    std::fs::create_dir(&link).unwrap();
    let text = to_text(&status(&machine.env()));
    assert!(
        text.contains(&format!(
            "Start menu shortcut {}: NOT a plain file: a folder or a link stands under its name\n",
            link.display()
        )),
        "{text}"
    );
    *machine.start_menu.path_fails.borrow_mut() = Some("no known folder".to_owned());
    let report = status(&machine.env());
    assert!(to_text(&report).contains("Start menu shortcut: cannot be located (no known folder)\n"));
    let value = to_json(&report);
    assert_eq!(value["start_menu_shortcut"]["path"], Value::Null);
    assert_eq!(value["start_menu_shortcut"]["path_problem"], "no known folder");
}
