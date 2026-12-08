//! The setup's steps in order, with a fake dialog, a fake install and real
//! folders under the temporary directory.

use std::path::Path;
use std::time::Duration;

use gt_platform::{CLI_EXE_NAME, SERVICE_EXE_NAME, WINDOW_EXE_NAME};

use super::{
    cabinet, names_in, payload_of, raw_payload, sample_bytes, required_programs, FakeClock, FakeDialog,
    FakeMachine, Plan, Shown, Temp, DIGITS, VERSION,
};
use crate::codec::Cabinet;
use crate::payload::Payload;
use crate::steps::{run, Exit, Setup, SetupLock, INSTALL_LIMIT, POLL};
use crate::words::{self, PageKind};

/// Runs the steps with `payload` on `machine`, answering the question with
/// `answer`, without `--details`.
fn run_with(
    machine: &FakeMachine,
    payload: Option<&[u8]>,
    answer: bool,
    clock: &FakeClock,
    codec: &Cabinet,
) -> (Exit, FakeDialog) {
    run_with_option(machine, payload, answer, clock, codec, false)
}

/// [`run_with`], with `--details` when `details`.
fn run_with_option(
    machine: &FakeMachine,
    payload: Option<&[u8]>,
    answer: bool,
    clock: &FakeClock,
    codec: &Cabinet,
    details: bool,
) -> (Exit, FakeDialog) {
    let setup = Setup {
        machine,
        clock,
        codec,
        trust: machine.trust.clone(),
        payload,
        version: VERSION,
        install_limit: INSTALL_LIMIT,
        poll: POLL,
        details,
    };
    let mut dialog = FakeDialog::answering(answer);
    let exit = run(&setup, &mut dialog);
    (exit, dialog)
}

/// Whether `dir` holds nothing.
fn empty(dir: &Path) -> bool {
    names_in(dir).is_empty()
}

#[test]
fn the_exit_codes_are_0_1_and_2() {
    assert_eq!(Exit::Installed.code(), 0);
    assert_eq!(Exit::Failed.code(), 1);
    assert_eq!(Exit::Cancelled.code(), 2);
}

#[test]
fn cancel_changes_nothing() {
    let temp = Temp::new("cancel");
    let machine = FakeMachine::new(&temp);
    let payload = payload_of(&required_programs());
    let (exit, dialog) = run_with(&machine, Some(&payload), false, &FakeClock::default(), &cabinet());
    assert_eq!(exit, Exit::Cancelled);
    assert_eq!(exit.code(), 2);
    assert_eq!(dialog.kinds(), vec![PageKind::Question]);
    assert!(empty(&machine.parent()), "{:?}", names_in(&machine.parent()));
    assert!(machine.at_start.borrow().is_none());
}

#[test]
fn without_rights_nothing_is_changed_and_nothing_is_asked() {
    let temp = Temp::new("rights");
    let mut machine = FakeMachine::new(&temp);
    machine.rights = false;
    let payload = payload_of(&required_programs());
    let (exit, dialog) = run_with(&machine, Some(&payload), true, &FakeClock::default(), &cabinet());
    assert_eq!(exit, Exit::Failed);
    assert_eq!(dialog.shown, vec![Shown::End(words::no_rights())]);
    assert!(empty(&machine.parent()));
    assert!(machine.at_start.borrow().is_none());
}

#[test]
fn a_setup_without_a_payload_says_so_and_ends() {
    let temp = Temp::new("nopayload");
    let machine = FakeMachine::new(&temp);
    let (exit, dialog) = run_with(&machine, None, true, &FakeClock::default(), &cabinet());
    assert_eq!(exit, Exit::Failed);
    assert_eq!(dialog.shown, vec![Shown::End(words::nothing_to_install(VERSION))]);
    assert!(empty(&machine.parent()));
}

#[test]
fn a_payload_that_is_not_a_build_is_refused_before_the_question() {
    let temp = Temp::new("names");
    let machine = FakeMachine::new(&temp);
    let mut unknown: Vec<(&str, Vec<u8>)> = required_programs().into_iter().collect();
    unknown.push(("other.exe", vec![1, 2, 3]));
    let missing: Vec<(&str, Vec<u8>)> =
        required_programs().into_iter().filter(|(name, _)| *name != SERVICE_EXE_NAME).collect();
    for files in [unknown, missing] {
        let payload = raw_payload(&files);
        let (exit, dialog) = run_with(&machine, Some(&payload), true, &FakeClock::default(), &cabinet());
        assert_eq!(exit, Exit::Failed);
        assert_eq!(dialog.kinds(), vec![PageKind::End]);
        assert_eq!(dialog.end().title, "This setup is damaged");
        assert!(dialog.end().details.as_ref().unwrap().contains("Nothing was changed"));
        assert!(empty(&machine.parent()));
    }
}

#[test]
fn a_damaged_piece_is_refused_before_anything_is_changed() {
    let temp = Temp::new("damaged");
    let machine = FakeMachine::new(&temp);
    let mut payload = payload_of(&required_programs());
    // The last piece's bytes turned over.
    let last = payload.len() - 1;
    for byte in &mut payload[last - 20..last] {
        *byte ^= 0xff;
    }
    Payload::parse(&payload).expect("the layout is whole");
    let (exit, dialog) = run_with(&machine, Some(&payload), true, &FakeClock::default(), &cabinet());
    assert_eq!(exit, Exit::Failed);
    assert_eq!(dialog.kinds(), vec![PageKind::Question, PageKind::Working, PageKind::End]);
    // The damaged page, as for a layout error, not "was not installed".
    let page = dialog.end();
    assert_eq!(page.title, "This setup is damaged");
    assert_eq!(page.lines, ["Nothing was changed. Download the setup again."]);
    let details = page.details.clone().unwrap();
    assert!(details.contains("Nothing was changed"), "{details}");
    assert!(empty(&machine.parent()), "{:?}", names_in(&machine.parent()));
    assert!(machine.at_start.borrow().is_none());
}

#[test]
fn a_wrong_hash_gets_the_damaged_page_too() {
    let temp = Temp::new("badhash");
    let machine = FakeMachine::new(&temp);
    let mut payload = payload_of(&required_programs());
    payload[8 + 4 + 1 + SERVICE_EXE_NAME.len() + 8] ^= 1;
    let (exit, dialog) = run_with(&machine, Some(&payload), true, &FakeClock::default(), &cabinet());
    assert_eq!(exit, Exit::Failed);
    assert_eq!(dialog.end().title, "This setup is damaged");
    assert!(dialog.end().details.as_ref().unwrap().contains("SHA-256"));
    assert!(empty(&machine.parent()));
}

#[test]
fn a_second_setup_says_one_is_running_and_changes_nothing() {
    let temp = Temp::new("second");
    let mut machine = FakeMachine::new(&temp);
    machine.lock = Ok(SetupLock::HeldByAnother);
    let payload = payload_of(&required_programs());
    let (exit, dialog) = run_with(&machine, Some(&payload), true, &FakeClock::default(), &cabinet());
    assert_eq!(exit, Exit::Failed);
    assert_eq!(exit.code(), 1);
    assert_eq!(dialog.shown, vec![Shown::End(words::already_running())]);
    assert!(empty(&machine.parent()));
    assert!(machine.at_start.borrow().is_none());
}

#[test]
fn a_lock_that_cannot_be_taken_ends_the_setup_with_nothing_changed() {
    let temp = Temp::new("lockfail");
    let mut machine = FakeMachine::new(&temp);
    machine.lock = Err("access is denied".into());
    let payload = payload_of(&required_programs());
    let (exit, dialog) = run_with(&machine, Some(&payload), true, &FakeClock::default(), &cabinet());
    assert_eq!(exit, Exit::Failed);
    assert_eq!(dialog.kinds(), vec![PageKind::End]);
    assert!(dialog.end().details.as_ref().unwrap().contains("access is denied"));
    assert!(empty(&machine.parent()));
}

#[test]
fn the_lock_is_taken_before_the_question() {
    let temp = Temp::new("lockfirst");
    let machine = FakeMachine::new(&temp);
    let payload = payload_of(&required_programs());
    let _ = run_with(&machine, Some(&payload), false, &FakeClock::default(), &cabinet());
    assert!(machine.lock_taken.get());
}

#[test]
fn the_done_page_names_the_start_menu_only_when_the_build_has_the_window() {
    let temp = Temp::new("window");
    let machine = FakeMachine::new(&temp);
    let mut files = required_programs();
    files.push((WINDOW_EXE_NAME, sample_bytes(5, 1500)));
    let payload = payload_of(&files);
    let (exit, dialog) = run_with(&machine, Some(&payload), true, &FakeClock::default(), &cabinet());
    assert_eq!(exit, Exit::Installed);
    assert_eq!(dialog.end().lines, ["It is also in the Start menu."]);
    // Looked at once, after install; no log on the page.
    assert_eq!(machine.shortcut_looks.get(), 1);
    assert_eq!(dialog.end().details, None);
}

#[test]
fn a_missing_start_menu_entry_is_said_and_the_details_say_why_without_the_option() {
    let temp = Temp::new("noshortcut");
    let mut machine = FakeMachine::new(&temp);
    machine.shortcut = false;
    machine.plan = Plan::Ends {
        code: 0,
        output: "The Start menu shortcut could not be written: access is denied.\n".into(),
        after: 0,
    };
    let mut files = required_programs();
    files.push((WINDOW_EXE_NAME, sample_bytes(5, 1500)));
    let payload = payload_of(&files);
    let (exit, dialog) = run_with(&machine, Some(&payload), true, &FakeClock::default(), &cabinet());
    assert_eq!(exit, Exit::Installed);
    let page = dialog.end();
    assert_eq!(page.lines, ["No Start menu entry could be made. The details say why."]);
    let details = page.details.clone().unwrap();
    assert!(details.starts_with("The Start menu shortcut could not be written"), "{details}");
    let buttons: Vec<&str> = page.buttons.iter().map(|button| button.text.as_str()).collect();
    assert_eq!(buttons, ["Open GPUTuner", "Close"]);
}

#[test]
fn without_the_window_the_shortcut_is_not_looked_for() {
    let temp = Temp::new("noshortcut-nowindow");
    let mut machine = FakeMachine::new(&temp);
    machine.shortcut = false;
    let payload = payload_of(&required_programs());
    let (exit, dialog) = run_with(&machine, Some(&payload), true, &FakeClock::default(), &cabinet());
    assert_eq!(exit, Exit::Installed);
    assert_eq!(machine.shortcut_looks.get(), 0);
    assert_eq!(dialog.end().lines, ["The service and the command line are installed."]);
    assert_eq!(dialog.end().details, None);
}

#[test]
fn a_failed_install_does_not_look_for_the_shortcut() {
    let temp = Temp::new("noshortcut-failed");
    let mut machine = FakeMachine::new(&temp);
    machine.plan = Plan::Ends { code: 1, output: "no\n".into(), after: 0 };
    let mut files = required_programs();
    files.push((WINDOW_EXE_NAME, sample_bytes(5, 1500)));
    let payload = payload_of(&files);
    let (exit, _) = run_with(&machine, Some(&payload), true, &FakeClock::default(), &cabinet());
    assert_eq!(exit, Exit::Failed);
    assert_eq!(machine.shortcut_looks.get(), 0);
}

#[test]
fn install_runs_from_a_new_folder_whose_files_were_read_back_and_the_folder_is_removed() {
    let temp = Temp::new("installs");
    let machine = FakeMachine::new(&temp);
    let files = required_programs();
    let payload = payload_of(&files);
    let clock = FakeClock::default();
    // With --details, so that the success page carries install's output.
    let (exit, dialog) = run_with_option(&machine, Some(&payload), true, &clock, &cabinet(), true);
    assert_eq!(exit, Exit::Installed);
    assert_eq!(exit.code(), 0);
    assert_eq!(dialog.kinds(), vec![PageKind::Question, PageKind::Working, PageKind::End]);
    let at_start = machine.at_start.borrow().clone().expect("install was started");
    let dir = machine.unpack_dir();
    assert_eq!(at_start.cli, dir.join(CLI_EXE_NAME));
    assert!(at_start.folder_trusted && at_start.files_trusted, "{at_start:?}");
    let mut expected: Vec<(String, Vec<u8>)> =
        files.iter().map(|(name, bytes)| ((*name).to_owned(), bytes.clone())).collect();
    expected.sort();
    assert_eq!(at_start.files, expected);
    // Step 5: the folder is gone.
    assert!(!dir.exists());
    assert!(empty(&machine.parent()));
    // The details: install's own output word for word, then the setup's.
    let page = dialog.end();
    assert_eq!(page.title, "GPUTuner is installed");
    // A build without the window: no shortcut, so no Start menu.
    assert_eq!(page.lines, ["The service and the command line are installed."]);
    let details = page.details.clone().unwrap();
    assert!(details.starts_with("install: line one\ninstall: line two\n\n"), "{details}");
    assert!(details.contains("Install ended with exit code 0."), "{details}");
    assert!(details.contains(&format!("Removed the unpacked files and the folder {}.", dir.display())));
    // The wait looked three times and slept in between.
    assert_eq!(clock.now.get(), POLL * 3);
}

#[test]
fn a_successful_install_shows_no_log_without_the_option() {
    let temp = Temp::new("nolog");
    let machine = FakeMachine::new(&temp);
    let payload = payload_of(&required_programs());
    let (exit, dialog) = run_with(&machine, Some(&payload), true, &FakeClock::default(), &cabinet());
    assert_eq!(exit, Exit::Installed);
    assert_eq!(dialog.end().title, "GPUTuner is installed");
    assert_eq!(dialog.end().details, None);
}

#[test]
fn a_failed_install_carries_its_output_and_exit_code_into_the_result() {
    let temp = Temp::new("fails");
    let mut machine = FakeMachine::new(&temp);
    machine.plan =
        Plan::Ends { code: 3, output: "Install needs administrator rights.\n".into(), after: 0 };
    let payload = payload_of(&required_programs());
    let (exit, dialog) = run_with(&machine, Some(&payload), true, &FakeClock::default(), &cabinet());
    assert_eq!(exit, Exit::Failed);
    assert_eq!(exit.code(), 1);
    let page = dialog.end();
    assert_eq!(page.title, "GPUTuner was not installed");
    let details = page.details.clone().unwrap();
    assert!(details.starts_with("Install needs administrator rights.\n\n"), "{details}");
    assert!(details.contains("Install ended with exit code 3."), "{details}");
    assert!(!machine.unpack_dir().exists());
}

#[test]
fn an_install_that_cannot_be_started_is_said_and_the_folder_is_removed() {
    let temp = Temp::new("nostart");
    let mut machine = FakeMachine::new(&temp);
    machine.plan = Plan::NotStarted("access is denied".into());
    let payload = payload_of(&required_programs());
    let (exit, dialog) = run_with(&machine, Some(&payload), true, &FakeClock::default(), &cabinet());
    assert_eq!(exit, Exit::Failed);
    assert!(dialog.end().details.as_ref().unwrap().contains("access is denied"));
    assert!(empty(&machine.parent()));
}

#[test]
fn unpack_stops_when_a_folder_of_that_name_is_there() {
    let temp = Temp::new("taken");
    let machine = FakeMachine::new(&temp);
    let taken = machine.unpack_dir();
    std::fs::create_dir(&taken).unwrap();
    std::fs::write(taken.join("someone-elses.txt"), b"keep me").unwrap();
    let payload = payload_of(&required_programs());
    let (exit, dialog) = run_with(&machine, Some(&payload), true, &FakeClock::default(), &cabinet());
    assert_eq!(exit, Exit::Failed);
    let details = dialog.end().details.clone().unwrap();
    assert!(details.contains("is already there"), "{details}");
    // The folder that was there is as it was; it was also not taken for a
    // leftover, as it holds a stranger.
    assert_eq!(names_in(&taken), vec!["someone-elses.txt".to_owned()]);
    assert!(machine.at_start.borrow().is_none());
}

#[test]
fn past_ten_minutes_the_setup_says_so_ends_no_process_and_leaves_the_folder() {
    let temp = Temp::new("slow");
    let mut machine = FakeMachine::new(&temp);
    machine.plan = Plan::Never { output: "Waiting for the service ...\n".into() };
    let payload = payload_of(&required_programs());
    let clock = FakeClock::default();
    let (exit, dialog) = run_with(&machine, Some(&payload), true, &clock, &cabinet());
    assert_eq!(exit, Exit::Failed);
    assert!(clock.now.get() >= INSTALL_LIMIT);
    assert!(clock.now.get() < INSTALL_LIMIT + Duration::from_secs(1));
    let details = dialog.end().details.clone().unwrap();
    assert!(details.starts_with("Waiting for the service ..."), "{details}");
    assert!(details.contains("has not finished after 10 minutes"), "{details}");
    assert!(details.contains("process 4242"), "{details}");
    assert!(details.contains("did not end it"), "{details}");
    // The program still running from the folder needs it.
    assert!(machine.unpack_dir().join(CLI_EXE_NAME).exists());
}

#[test]
fn update_is_offered_when_a_service_program_is_in_the_program_folder() {
    let temp = Temp::new("update");
    let machine = FakeMachine::new(&temp);
    let program_dir = machine.program_dir();
    std::fs::create_dir(&program_dir).unwrap();
    std::fs::write(program_dir.join(SERVICE_EXE_NAME), b"installed service").unwrap();
    let payload = payload_of(&required_programs());
    let (exit, dialog) = run_with(&machine, Some(&payload), false, &FakeClock::default(), &cabinet());
    assert_eq!(exit, Exit::Cancelled);
    let Shown::Asked(question) = &dialog.shown[0] else { panic!("{:?}", dialog.shown) };
    assert_eq!(question.title, format!("Update GPUTuner to {VERSION}?"));
    assert_eq!(question.buttons[0].text, "Update");
    // Only looked at.
    assert_eq!(names_in(&program_dir), vec![SERVICE_EXE_NAME.to_owned()]);
    assert_eq!(std::fs::read(program_dir.join(SERVICE_EXE_NAME)).unwrap(), b"installed service");
}

#[test]
fn install_is_offered_when_nothing_is_installed() {
    let temp = Temp::new("fresh");
    let machine = FakeMachine::new(&temp);
    let payload = payload_of(&required_programs());
    let (_, dialog) = run_with(&machine, Some(&payload), false, &FakeClock::default(), &cabinet());
    let Shown::Asked(question) = &dialog.shown[0] else { panic!("{:?}", dialog.shown) };
    assert_eq!(question.title, format!("Install GPUTuner {VERSION}?"));
    let details = question.details.clone().unwrap();
    assert!(details.contains(&machine.program_dir().display().to_string()), "{details}");
    assert!(details.contains("SYSTEM") && details.contains("Safe Mode"), "{details}");
    assert!(details.contains("service uninstall"), "{details}");
}

#[test]
fn a_program_folder_that_cannot_be_located_ends_the_setup_with_nothing_changed() {
    let temp = Temp::new("nodir");
    let mut machine = FakeMachine::new(&temp);
    machine.program_dir = Err("Windows gave no Program Files folder".into());
    let payload = payload_of(&required_programs());
    let (exit, dialog) = run_with(&machine, Some(&payload), true, &FakeClock::default(), &cabinet());
    assert_eq!(exit, Exit::Failed);
    assert_eq!(dialog.kinds(), vec![PageKind::End]);
    assert!(dialog.end().details.as_ref().unwrap().contains("Nothing was changed"));
}

#[test]
fn a_leftover_folder_is_cleared_before_the_new_one_is_made() {
    let temp = Temp::new("leftover");
    let machine = FakeMachine::new(&temp);
    let old = machine.parent().join("GPUTuner2-setup.aaaaaaaaaaaaaaaa");
    std::fs::create_dir(&old).unwrap();
    std::fs::write(old.join(CLI_EXE_NAME), b"old").unwrap();
    let payload = payload_of(&required_programs());
    let (exit, dialog) =
        run_with_option(&machine, Some(&payload), true, &FakeClock::default(), &cabinet(), true);
    assert_eq!(exit, Exit::Installed);
    assert!(!old.exists());
    let details = dialog.end().details.clone().unwrap();
    assert!(details.contains(&format!("Removed {}", old.display())), "{details}");
    assert_eq!(DIGITS.len(), 16);
}
