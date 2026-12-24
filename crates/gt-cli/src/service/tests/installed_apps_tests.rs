//! Step 10 of install, the entry under "Installed apps": what install writes
//! (every value, none kept), a write that fails, uninstall's deletion, and
//! what `status` says. The registry is the fake, which keeps the values in
//! memory.

use gt_platform::installed_apps::RegData;
use gt_platform::{CLI_EXE_NAME, REMOVE_EXE_NAME, WARNING_PREFIX, WINDOW_EXE_NAME};
use gt_svcctl::State;
use serde_json::{json, Value};

use super::super::install::install;
use super::super::status::status;
use super::super::status_json::to_json;
use super::super::status_text::to_text;
use super::super::texts::TEXTS;
use super::super::uninstall::uninstall;
use super::{
    failure, Machine, FAKE_ENTRY_KEY, NEW_CLI_BYTES, NEW_LOAD_BYTES, NEW_OVERLAY_BYTES, NEW_REMOVE_BYTES,
    NEW_SERVICE_BYTES,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn text(value: &str) -> RegData {
    RegData::Text(value.to_owned())
}

/// The values the fake holds, as (name, data).
fn values(machine: &Machine) -> Option<Vec<(String, RegData)>> {
    machine.installed_apps.values.borrow().clone()
}

/// The nine values install writes for `machine`'s program folder, with the
/// icon and the size given.
fn expected(machine: &Machine, icon: &str, size_kib: u32) -> Vec<(String, RegData)> {
    let remove = machine.program_dir.join(REMOVE_EXE_NAME);
    [
        ("DisplayName", text("GPUTuner")),
        ("DisplayVersion", text(VERSION)),
        ("Publisher", text("Fiztba")),
        ("UninstallString", text(&format!("\"{}\"", remove.display()))),
        ("InstallLocation", text(&machine.program_dir.display().to_string())),
        ("DisplayIcon", text(icon)),
        ("EstimatedSize", RegData::Number(size_kib)),
        ("NoModify", RegData::Number(1)),
        ("NoRepair", RegData::Number(1)),
    ]
    .into_iter()
    .map(|(name, data)| (name.to_owned(), data))
    .collect()
}

#[test]
fn install_writes_every_value_after_the_shortcut_and_keeps_none_that_was_there() {
    // Without a window: the remove program is the icon.
    let machine = Machine::new("appsnowindow");
    let report = install(&machine.env()).unwrap();
    let remove = machine.program_dir.join(REMOVE_EXE_NAME);
    let bytes = NEW_SERVICE_BYTES.len() + NEW_CLI_BYTES.len() + NEW_REMOVE_BYTES.len()
        + NEW_LOAD_BYTES.len() + NEW_OVERLAY_BYTES.len()
        + TEXTS.iter().map(|(_, text)| text.len()).sum::<usize>();
    let size = u32::try_from(bytes.div_ceil(1024)).unwrap();
    assert_eq!(values(&machine), Some(expected(&machine, &remove.display().to_string(), size)));
    let line = format!(
        "Wrote the entry under Installed apps ({FAKE_ENTRY_KEY}): GPUTuner {VERSION} by Fiztba, \
         removed by \"{}\".",
        remove.display()
    );
    let lines = &report.lines;
    let at = lines.iter().position(|said| *said == line).expect("the entry's line");
    assert!(lines[at + 1].starts_with("The GPUTuner service is installed"), "{lines:#?}");
    // After step 8.
    let events = machine.events();
    assert_eq!(events.last().unwrap(), "write_installed_apps_entry", "{events:?}");

    // With a window: the window is the icon, and its size counts, rounded
    // up to whole KiB. Values put there by hand, and a changed one, are
    // gone afterwards: every value is written and none kept.
    let machine = Machine::new("appswindow");
    // So long that one byte is over a whole KiB.
    let window_bytes = vec![b'w'; 5 * 1024 + 1 - bytes % 1024];
    std::fs::write(machine.source_dir.join(WINDOW_EXE_NAME), &window_bytes).unwrap();
    *machine.installed_apps.values.borrow_mut() = Some(vec![
        ("DisplayName".to_owned(), text("Something else")),
        ("Comments".to_owned(), text("added by hand")),
        ("SystemComponent".to_owned(), RegData::Number(1)),
    ]);
    install(&machine.env()).unwrap();
    let window = machine.program_dir.join(WINDOW_EXE_NAME);
    let size = u32::try_from((bytes + window_bytes.len()).div_ceil(1024)).unwrap();
    assert_eq!(size as usize, bytes / 1024 + 6);
    assert_eq!(values(&machine), Some(expected(&machine, &window.display().to_string(), size)));
}

#[test]
fn a_write_that_fails_is_said_and_the_install_stands() {
    let machine = Machine::new("appsfails");
    *machine.installed_apps.write_fails.borrow_mut() = Some("Access is denied".to_owned());
    let report = install(&machine.env()).unwrap();
    assert_eq!(values(&machine), None);
    let line = format!(
        "{WARNING_PREFIX}The entry under Installed apps ({FAKE_ENTRY_KEY}) could not be written: \
         Access is denied. The install is complete without it; 'gputuner service uninstall' from \
         an administrator terminal removes GPUTuner."
    );
    assert!(report.lines.contains(&line), "{:#?}", report.lines);
    assert_eq!(machine.control.state(), Some(State::Running));
    assert!(report.lines.iter().any(|said| said.starts_with("The GPUTuner service is installed")));
}

#[test]
fn an_install_that_fails_earlier_writes_no_entry_and_names_step_10_as_not_reached() {
    let machine = Machine::new("appsnotreached").with_old_install(State::Stopped);
    machine.control.start_refusals.set(u32::MAX);
    let (step, _, aftermath) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 7 (start and verify)");
    assert!(!machine.events().contains(&"write_installed_apps_entry".to_owned()));
    let aftermath = aftermath.join("\n");
    assert!(
        aftermath.contains("writing the entry under Installed apps (step 10)"),
        "{aftermath}"
    );
}

#[test]
fn without_the_remove_program_in_the_program_folder_no_entry_is_written() {
    // Run from a program folder an earlier build filled, without the remove
    // program: the entry would name a program that is not there.
    let mut machine = Machine::new("appsnoremove").with_old_install(State::Running);
    std::fs::remove_file(machine.program_dir.join(REMOVE_EXE_NAME)).unwrap();
    machine.own_exe = machine.program_dir.join(CLI_EXE_NAME);
    let report = install(&machine.env()).unwrap();
    assert!(!machine.events().contains(&"write_installed_apps_entry".to_owned()));
    let line = format!(
        "{WARNING_PREFIX}The entry under Installed apps ({FAKE_ENTRY_KEY}) was not written: the \
         remove program {}, which Windows would start to remove GPUTuner, is not there. The \
         install is complete without it; 'gputuner service uninstall' from an administrator \
         terminal removes GPUTuner.",
        machine.program_dir.join(REMOVE_EXE_NAME).display()
    );
    assert!(report.lines.contains(&line), "{:#?}", report.lines);
}

#[test]
fn uninstall_deletes_the_entry_and_says_nothing_of_one_that_is_not_there() {
    let mut machine = Machine::new("appsuninstall");
    install(&machine.env()).unwrap();
    assert!(values(&machine).is_some());
    machine.own_exe = machine.source_dir.join(CLI_EXE_NAME);
    machine.hooks.said.borrow_mut().clear();
    uninstall(&machine.env()).unwrap();
    assert_eq!(values(&machine), None);
    let said = machine.said();
    assert!(
        said.contains(&format!("Removed the entry under Installed apps ({FAKE_ENTRY_KEY}).")),
        "{said}"
    );
    // Removed after the shortcut's turn and before the staging folder's.
    let lines = machine.hooks.said.borrow().clone();
    let at = |part: &str| lines.iter().position(|line| line.contains(part));
    assert!(at("Removed the entry").unwrap() > at("Removed from the program folder").unwrap());

    // Again: the key is not there, which is success, and not mentioned.
    machine.hooks.said.borrow_mut().clear();
    uninstall(&machine.env()).unwrap();
    assert!(!machine.said().contains("Installed apps"), "{}", machine.said());
    assert_eq!(machine.events().last().unwrap(), "remove_installed_apps_entry");

    // One that cannot be removed is said, twice, and uninstall goes on.
    let machine = Machine::new("appsleft").with_old_install(State::Stopped);
    *machine.installed_apps.values.borrow_mut() = Some(vec![("DisplayName".to_owned(), text("GPUTuner"))]);
    *machine.installed_apps.remove_fails.borrow_mut() = Some("Access is denied.".to_owned());
    uninstall(&machine.env()).unwrap();
    let said = machine.said();
    for part in [
        format!(
            "{WARNING_PREFIX}The entry under Installed apps ({FAKE_ENTRY_KEY}) could not be \
             removed (Access is denied.); it was left in place."
        ),
        "The entry under Installed apps is still there (see above).".to_owned(),
    ] {
        assert!(said.contains(&part), "{part:?} missing from:\n{said}");
    }
    // The summary repeats the warning in other words and is not one itself.
    let summary = format!("{WARNING_PREFIX}The entry under Installed apps is still there");
    assert!(!said.contains(&summary), "{said}");
    assert!(!machine.program_dir.exists());
}

#[test]
fn uninstall_takes_the_overlay_out_of_the_programs_that_start_at_sign_in() {
    let on_the_list = "programs that start at sign-in";
    for (starts, says) in [
        (Ok(false), None),
        (Ok(true), Some(format!("Removed the overlay from the {on_the_list}."))),
        (
            Err("Access is denied.".to_owned()),
            Some(format!(
                "{WARNING_PREFIX}The overlay could not be taken out of the {on_the_list} (Access is \
                 denied.). It starts no more, but Windows still lists it."
            )),
        ),
    ] {
        let machine = Machine::new("appsoverlay").with_old_install(State::Stopped);
        *machine.installed_apps.overlay_starts.borrow_mut() = starts.clone();
        uninstall(&machine.env()).unwrap();
        assert!(!machine.program_dir.exists());
        let said = machine.said();
        match says {
            Some(line) => assert!(said.contains(&line), "{line:?} missing from:\n{said}"),
            None => assert!(!said.contains(on_the_list), "{said}"),
        }
        let left = machine.installed_apps.overlay_starts.borrow().clone();
        assert_eq!(left, starts.map(|_| false));
    }
}

#[test]
fn status_names_every_value_that_differs_and_a_read_that_fails() {
    let machine = Machine::new("appsstatus");
    install(&machine.env()).unwrap();
    // A changed value, a value added by hand, one taken away.
    {
        let mut values = machine.installed_apps.values.borrow_mut();
        let values = values.as_mut().unwrap();
        values[1].1 = text("0.0.1");
        values.retain(|(name, _)| name != "NoRepair");
        values.push(("Comments".to_owned(), text("added by hand")));
    }
    let report = status(&machine.env());
    let text_report = to_text(&report);
    let expected = format!(
        "Installed apps entry {FAKE_ENTRY_KEY}: there, and DIFFERS from what install writes:\n    \
         - DisplayVersion is \"0.0.1\"; install writes \"{VERSION}\".\n    \
         - NoRepair is missing; install writes 1.\n    \
         - Comments is there (\"added by hand\"); install writes no such value.\n    \
         'gputuner service install' from an administrator terminal rewrites it.\n"
    );
    assert!(text_report.contains(&expected), "{expected:?} missing from:\n{text_report}");
    let value = to_json(&report);
    let entry = &value["installed_apps_entry"];
    assert_eq!(entry["key"], FAKE_ENTRY_KEY);
    assert_eq!(entry["exists"], json!(true));
    assert_eq!(entry["as_install_writes"], json!(false));
    assert_eq!(entry["differences"].as_array().unwrap().len(), 3);
    assert_eq!(entry["differences"][2], "Comments is there (\"added by hand\"); install writes no such value.");
    assert_eq!(entry["problem"], Value::Null);

    // The next install rewrites it as install writes it.
    install(&machine.env()).unwrap();
    let text_report = to_text(&status(&machine.env()));
    assert!(
        text_report.contains(&format!("Installed apps entry {FAKE_ENTRY_KEY}: there, as install writes it\n")),
        "{text_report}"
    );

    // A read that fails is said as such, and not taken for a missing entry.
    *machine.installed_apps.read_fails.borrow_mut() = Some("Access is denied.".to_owned());
    let report = status(&machine.env());
    let text_report = to_text(&report);
    assert!(
        text_report.contains(&format!(
            "Installed apps entry {FAKE_ENTRY_KEY}: could not be read (Access is denied.)\n"
        )),
        "{text_report}"
    );
    let entry = &to_json(&report)["installed_apps_entry"];
    assert_eq!(entry["exists"], Value::Null);
    assert_eq!(entry["problem"], "Access is denied.");
    // Status wrote nothing.
    assert_eq!(machine.events().iter().filter(|e| *e == "write_installed_apps_entry").count(), 2);
}
