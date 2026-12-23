//! The remove program (`gputuner-remove.exe`), the third program of every
//! build: required by install and `stage`, installed with the command line
//! program's list, removed by uninstall by name and judged by `status`. The
//! order of the moves is in `held_files` and `window_tests`.

use gt_platform::secure_dir::{self, Kind};
use gt_platform::{REMOVE_EXE_NAME, SERVICE_EXE_NAME};
use gt_svcctl::State;
use serde_json::json;

use super::super::folders::{classify, Entry};
use super::super::install::install;
use super::super::programs;
use super::super::stage::stage;
use super::super::status::{status, Judged};
use super::super::status_json::to_json;
use super::super::status_text::to_text;
use super::super::uninstall::uninstall;
use super::{failure, Machine, NEW_REMOVE_BYTES};

#[test]
fn a_build_without_the_remove_program_is_refused_by_install_and_by_stage_naming_it() {
    let machine = Machine::new("rmmissing");
    let missing = machine.source_dir.join(REMOVE_EXE_NAME);
    std::fs::remove_file(&missing).unwrap();

    let (step, message, aftermath) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 1 (checks)");
    assert_eq!(
        message,
        format!(
            "{} is missing. Install needs gputuner-service.exe, gputuner.exe, \
             gputuner-remove.exe, gputuner-load.exe and gputuner-overlay.exe side by side in the folder it runs from. Nothing was changed.",
            missing.display()
        )
    );
    assert!(aftermath.is_empty(), "{aftermath:?}");
    assert!(machine.events().is_empty(), "{:?}", machine.events());
    assert!(!machine.program_dir.exists());

    let (step, message, _) = failure(stage(&machine.env()).unwrap_err());
    assert_eq!(step, "Stage");
    assert!(
        message.starts_with(&format!(
            "{} is missing. Stage needs gputuner-service.exe, gputuner.exe, \
             gputuner-remove.exe, gputuner-load.exe and gputuner-overlay.exe side by side in the folder it runs from.",
            missing.display()
        )),
        "{message}"
    );
    assert!(machine.events().is_empty(), "{:?}", machine.events());
}

#[test]
fn the_remove_program_is_installed_as_the_command_line_program_is() {
    assert_eq!(programs::program_kind(REMOVE_EXE_NAME), Kind::CommandLineProgram);
    assert!(programs::REQUIRED_PROGRAM_NAMES.contains(&REMOVE_EXE_NAME));
    for name in ["gputuner-remove.exe", "GPUTuner-Remove.EXE"] {
        assert_eq!(classify(name), Entry::Program, "{name}");
    }
    for name in ["gputuner-remove.exe.new", "gputuner-remove.exe.old.1794000000123"] {
        assert_eq!(classify(name), Entry::Leftover, "{name}");
    }
    assert_eq!(classify("gputuner-remove.exe.bak"), Entry::Unexpected);

    let machine = Machine::new("rminstall");
    install(&machine.env()).unwrap();
    let installed = machine.program_dir.join(REMOVE_EXE_NAME);
    assert_eq!(std::fs::read(&installed).unwrap(), NEW_REMOVE_BYTES);
    secure_dir::check_file(&installed, &machine.trust).unwrap();
}

#[test]
fn uninstall_removes_the_remove_program_and_its_leftovers() {
    let machine = Machine::new("rmuninstall").with_old_install(State::Stopped);
    for name in ["gputuner-remove.exe.new", "gputuner-remove.exe.old.1794000000001"] {
        std::fs::write(machine.program_dir.join(name), b"left behind").unwrap();
    }
    uninstall(&machine.env()).unwrap();
    let said = machine.said();
    assert!(
        said.contains(&format!(
            "Removed from the program folder: gputuner-remove.exe.new, \
             gputuner-remove.exe.old.1794000000001, gputuner-service.exe, gputuner.exe, \
             gputuner-remove.exe; then the folder {} itself.",
            machine.program_dir.display()
        )),
        "{said}"
    );
    assert!(!machine.program_dir.exists());
}

#[test]
fn status_reports_the_remove_program_as_a_required_program() {
    let machine = Machine::new("rmstatus").with_old_install(State::Running);
    let report = status(&machine.env());
    let remove = &report.programs[2];
    assert_eq!(remove.name, REMOVE_EXE_NAME);
    assert_eq!(remove.check, Judged::Passes);
    assert!(!remove.optional);
    assert!(to_text(&report).contains("  gputuner-remove.exe: passes the file check\n"));
    let value = to_json(&report);
    assert_eq!(value["programs"][2]["name"], REMOVE_EXE_NAME);
    assert_eq!(value["programs"][2]["passes_file_check"], json!(true));
    assert_eq!(
        value["programs"][2]["path"],
        machine.program_dir.join(REMOVE_EXE_NAME).display().to_string()
    );

    // Missing: said as for the command line program, not as a window that
    // a build may come without.
    std::fs::remove_file(machine.program_dir.join(REMOVE_EXE_NAME)).unwrap();
    let report = status(&machine.env());
    assert_eq!(report.programs[2].check, Judged::Missing);
    assert!(to_text(&report).contains("  gputuner-remove.exe: not there\n"), "{}", to_text(&report));
    let value = to_json(&report);
    assert_eq!(value["programs"][2]["exists"], json!(false));
    assert_eq!(value["programs"][2]["optional"], json!(false));

    // Another account can write it: NOT TRUSTED, as the others would be.
    let machine = Machine::new("rmstatus2").with_old_install(State::Running);
    Machine::grant(&machine.program_dir.join(REMOVE_EXE_NAME), "*S-1-5-32-545:M");
    let report = status(&machine.env());
    assert!(matches!(report.programs[2].check, Judged::Fails(_)), "{:?}", report.programs);
    assert_eq!(report.programs[0].name, SERVICE_EXE_NAME);
    assert!(to_text(&report).contains("  gputuner-remove.exe: NOT TRUSTED: "), "{}", to_text(&report));
}
