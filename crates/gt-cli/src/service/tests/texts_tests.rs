//! The license and the notices: what is in them, and what install, stage and
//! uninstall do with the two files.

use std::os::windows::fs::OpenOptionsExt;

use gt_platform::{CLI_EXE_NAME, LICENSE_NAME, NOTICES_NAME, WARNING_PREFIX, WINDOW_LIBRARY_NAMES};
use gt_svcctl::State;

use super::super::folders::{classify, Entry};
use super::super::install::install;
use super::super::stage::stage;
use super::super::staging;
use super::super::texts::TEXTS;
use super::super::uninstall::uninstall;
use super::{warnings, Machine};

/// What is in the program folder's `name`.
fn installed(machine: &Machine, name: &str) -> String {
    std::fs::read_to_string(machine.program_dir.join(name)).unwrap()
}

#[test]
fn the_notices_name_every_library_of_the_build() {
    let notices = TEXTS[1].1;
    let named: Vec<&str> = notices
        .lines()
        .filter_map(|line| line.strip_prefix("--- "))
        .flat_map(|names| names.split(", "))
        .collect();
    let lock = include_str!("../../../../../Cargo.lock");
    let others: Vec<&str> = lock
        .split("[[package]]")
        .filter(|package| package.contains("source = "))
        .map(|package| package.split('"').nth(1).unwrap())
        .collect();
    assert!(others.len() > 20, "{others:?}");
    for library in others {
        assert!(named.contains(&library), "{library}: run assets/make_notices.py");
    }
    // Four of the window's five libraries are under terms of Microsoft's;
    // the fifth is under the MIT License, as the rest of .NET is.
    for library in WINDOW_LIBRARY_NAMES {
        assert_eq!(notices.contains(library), library != "penimc_cor3.dll", "{library}");
    }
    for title in ["Microsoft .NET Library License", "The Rust standard library", "The MinGW-w64 and GCC runtimes"] {
        assert!(notices.contains(&format!("=\n{title}\n=")), "{title}");
    }
}

#[test]
fn the_license_is_version_3_of_the_gpl() {
    let license = TEXTS[0].1;
    assert!(license.contains("GNU GENERAL PUBLIC LICENSE\n                       Version 3, 29 June 2007"));
    assert!(license.contains("END OF TERMS AND CONDITIONS"));
    assert!(TEXTS[1].1.starts_with("GPUTuner is under the GNU General Public License, version 3 or later"));
}

#[test]
fn install_writes_both_once_and_uninstall_takes_them_away() {
    let mut machine = Machine::new("texts");
    let wrote = |lines: &[String]| lines.iter().any(|line| line.starts_with("Wrote license.txt and third-party"));
    let first = install(&machine.env()).unwrap();
    assert!(wrote(&first.lines), "{:#?}", first.lines);
    for (name, text) in TEXTS {
        assert_eq!(installed(&machine, name), text, "{name}");
        assert_ne!(classify(name), Entry::Unexpected);
        assert_eq!(classify(&format!("{name}.new")), Entry::Leftover);
    }
    // As they are: left alone. Another build's: replaced.
    let second = install(&machine.env()).unwrap();
    assert!(!wrote(&second.lines), "{:#?}", second.lines);
    std::fs::write(machine.program_dir.join(NOTICES_NAME), "older notices").unwrap();
    let third = install(&machine.env()).unwrap();
    assert!(third.lines.iter().any(|line| line.starts_with("Wrote third-party-notices.txt to ")));
    assert_eq!(installed(&machine, NOTICES_NAME), TEXTS[1].1);
    for report in [first, second, third] {
        assert_eq!(warnings(&report.lines), Vec::<Vec<String>>::new());
    }
    machine.own_exe = machine.source_dir.join(CLI_EXE_NAME);
    uninstall(&machine.env()).unwrap();
    assert!(!machine.program_dir.exists());
}

#[test]
fn a_text_that_cannot_be_replaced_is_a_warning_and_the_install_goes_on() {
    let machine = Machine::new("textsheld").with_old_install(State::Stopped);
    let path = machine.program_dir.join(LICENSE_NAME);
    std::fs::write(&path, "older license").unwrap();
    let held = std::fs::OpenOptions::new().read(true).share_mode(0x1).open(&path).unwrap();
    let report = install(&machine.env()).unwrap();
    drop(held);
    let warned = warnings(&report.lines);
    assert_eq!(warned.len(), 1, "{warned:#?}");
    assert!(warned[0][0].starts_with(WARNING_PREFIX) && warned[0][0].contains(LICENSE_NAME), "{warned:#?}");
    assert_eq!(installed(&machine, LICENSE_NAME), "older license");
    assert_eq!(installed(&machine, NOTICES_NAME), TEXTS[1].1);
    assert!(!machine.program_dir.join("license.txt.new").exists());
}

#[test]
fn stage_neither_copies_them_nor_knows_them() {
    let machine = Machine::new("textsstage");
    std::fs::write(machine.source_dir.join(LICENSE_NAME), "beside the build").unwrap();
    stage(&machine.env()).unwrap();
    assert_eq!(staging::classify(LICENSE_NAME), staging::Entry::Unexpected);
}
