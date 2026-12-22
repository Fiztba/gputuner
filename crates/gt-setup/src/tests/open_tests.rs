//! "Open GPUTuner" at the end of the setup: offered only when install
//! succeeded and the build holds the window; the steps ask the machine
//! (the desktop's shell) to open the installed window and never start it
//! themselves; a failure gets one more end page. An app that was open is
//! asked to close before install and opened again after it.

use gt_platform::WINDOW_EXE_NAME;

use super::{
    cabinet, payload_of, required_programs, sample_bytes, FakeClock, FakeDialog, FakeMachine, Plan,
    Shown, Temp, VERSION,
};
use crate::steps::{run, Ending, Exit, Setup, INSTALL_LIMIT, POLL};
use crate::words::{self, CLOSE, OPEN};

/// Runs the setup with an Install answer, the end page left as `ending`,
/// and a build with the window when `window`; without `--details`.
fn run_open(machine: &FakeMachine, window: bool, ending: Ending) -> (Exit, FakeDialog) {
    run_open_with(machine, window, ending, false)
}

/// [`run_open`], with `--details` when `details`.
fn run_open_with(machine: &FakeMachine, window: bool, ending: Ending, details: bool) -> (Exit, FakeDialog) {
    let mut files = required_programs();
    if window {
        files.push((WINDOW_EXE_NAME, sample_bytes(5, 1500)));
    }
    let payload = payload_of(&files);
    let codec = cabinet();
    let clock = FakeClock::default();
    let setup = Setup {
        machine,
        clock: &clock,
        codec: &codec,
        trust: machine.trust.clone(),
        payload: Some(&payload[..]),
        version: VERSION,
        install_limit: INSTALL_LIMIT,
        poll: POLL,
        details,
    };
    let mut dialog = FakeDialog::answering(true);
    dialog.ending = ending;
    let exit = run(&setup, &mut dialog);
    (exit, dialog)
}

/// The texts on a page's buttons.
fn buttons(page: &words::Page) -> Vec<&str> {
    page.buttons.iter().map(|button| button.text.as_str()).collect()
}

#[test]
fn the_done_page_of_a_build_with_the_window_offers_open_as_the_default() {
    let temp = Temp::new("open-offered");
    let machine = FakeMachine::new(&temp);
    let (exit, dialog) = run_open(&machine, true, Ending::Closed);
    assert_eq!(exit, Exit::Installed);
    let page = dialog.end();
    assert_eq!(page.title, "GPUTuner is installed");
    assert_eq!(buttons(page), ["Open GPUTuner", "Close"]);
    assert_eq!(page.default_button, OPEN);
    // Closed: nothing is opened.
    assert!(machine.opened.borrow().is_empty());
}

#[test]
fn open_asks_the_shell_for_the_installed_window_and_shows_nothing_more() {
    let temp = Temp::new("open-ok");
    let machine = FakeMachine::new(&temp);
    let (exit, dialog) = run_open(&machine, true, Ending::Open);
    assert_eq!(exit, Exit::Installed);
    assert_eq!(exit.code(), 0);
    assert_eq!(*machine.opened.borrow(), vec![machine.program_dir().join(WINDOW_EXE_NAME)]);
    // The one end page; the window is the shell's to show.
    assert_eq!(dialog.ends().len(), 1);
}

#[test]
fn a_window_that_could_not_be_opened_gets_one_more_end_page_and_install_still_succeeded() {
    let temp = Temp::new("open-fails");
    let mut machine = FakeMachine::new(&temp);
    machine.open_result = Err("IShellWindows::FindWindowSW gave nothing".into());
    let (exit, dialog) = run_open(&machine, true, Ending::Open);
    assert_eq!(exit, Exit::Installed);
    assert_eq!(machine.opened.borrow().len(), 1);
    let ends = dialog.ends();
    assert_eq!(ends.len(), 2, "{:?}", dialog.shown);
    let page = ends[1];
    assert_eq!(page.title, "GPUTuner is installed");
    assert_eq!(page.lines, ["It could not be opened from here. Open it from the Start menu."]);
    assert_eq!(buttons(page), ["Close"]);
    assert_eq!(page.default_button, CLOSE);
    let details = page.details.clone().unwrap();
    assert!(details.contains("FindWindowSW gave nothing"), "{details}");
    assert!(details.contains(WINDOW_EXE_NAME), "{details}");
    // The reason alone: not install's output.
    assert!(!details.contains("install: line one"), "{details}");
}

#[test]
fn with_the_option_the_could_not_be_opened_page_has_installs_output_after_the_reason() {
    let temp = Temp::new("open-fails-details");
    let mut machine = FakeMachine::new(&temp);
    machine.open_result = Err("IShellWindows::FindWindowSW gave nothing".into());
    let (_, dialog) = run_open_with(&machine, true, Ending::Open, true);
    let ends = dialog.ends();
    assert_eq!(ends.len(), 2, "{:?}", dialog.shown);
    // The done page has the output too, with the option.
    assert!(ends[0].details.as_ref().unwrap().starts_with("install: line one"));
    let details = ends[1].details.clone().unwrap();
    let reason = details.find("FindWindowSW gave nothing").expect(&details);
    let output = details.find("install: line one").expect(&details);
    assert!(reason < output, "{details}");
}

#[test]
fn the_could_not_be_opened_page_has_installs_warnings_after_the_reason() {
    let temp = Temp::new("open-fails-warned");
    let mut machine = FakeMachine::new(&temp);
    machine.open_result = Err("IShellWindows::FindWindowSW gave nothing".into());
    machine.plan = Plan::Ends {
        code: 0,
        output: "install: line one\nWarning: The staging folder could not be removed.\n".into(),
        after: 0,
    };
    let (exit, dialog) = run_open(&machine, true, Ending::Open);
    assert_eq!(exit, Exit::Installed);
    let ends = dialog.ends();
    assert_eq!(ends.len(), 2, "{:?}", dialog.shown);
    assert_eq!(ends[0].lines[1], words::WARNINGS_LINE);
    let page = ends[1];
    assert_eq!(page.lines, ["It could not be opened from here. Open it from the Start menu."]);
    let details = page.details.clone().unwrap();
    assert!(details.contains("FindWindowSW gave nothing"), "{details}");
    assert!(details.ends_with(".\n\nThe staging folder could not be removed."), "{details}");
    assert!(!details.contains("install: line one"), "{details}");
    assert!(!details.contains("Warning: "), "{details}");
    assert_eq!(buttons(page), ["Copy details", "Close"]);
}

#[test]
fn without_the_window_there_is_nothing_to_open() {
    let temp = Temp::new("open-nowindow");
    let machine = FakeMachine::new(&temp);
    // The fake would choose Open if the page had it; it has not.
    let (exit, dialog) = run_open(&machine, false, Ending::Open);
    assert_eq!(exit, Exit::Installed);
    assert_eq!(buttons(dialog.end()), ["Close"]);
    assert!(machine.opened.borrow().is_empty());
}

#[test]
fn a_failed_install_offers_nothing_to_open() {
    let temp = Temp::new("open-failed");
    let mut machine = FakeMachine::new(&temp);
    machine.plan = Plan::Ends { code: 1, output: "no\n".into(), after: 0 };
    let (exit, dialog) = run_open(&machine, true, Ending::Open);
    assert_eq!(exit, Exit::Failed);
    assert_eq!(dialog.end().title, "GPUTuner was not installed");
    assert!(!dialog.end().buttons.iter().any(|button| button.id == OPEN));
    assert!(machine.opened.borrow().is_empty());
}

#[test]
fn an_open_app_is_closed_before_install_and_comes_back_without_a_page() {
    let temp = Temp::new("reopen");
    let mut machine = FakeMachine::new(&temp);
    // Two programs open: one closes at once, the other a look later.
    machine.open = vec![(2, 2), (1, 1), (0, 0)];
    let (exit, dialog) = run_open(&machine, true, Ending::Closed);
    assert_eq!(exit, Exit::Installed);
    assert_eq!(machine.asked_at_start.get(), 3, "closed before install is started");
    assert_eq!(*machine.opened.borrow(), vec![machine.program_dir().join(WINDOW_EXE_NAME)]);
    // Nothing to say: the dialog ends by itself.
    assert!(dialog.ends().is_empty(), "{:?}", dialog.shown);
    assert_eq!(dialog.shown.last(), Some(&Shown::Finished));
}

#[test]
fn an_app_that_was_not_open_is_not_opened() {
    let temp = Temp::new("reopen-none");
    let machine = FakeMachine::new(&temp);
    let (_, dialog) = run_open(&machine, true, Ending::Closed);
    assert_eq!(machine.asked.get(), 1);
    assert!(machine.opened.borrow().is_empty());
    assert_eq!(buttons(dialog.end()), ["Open GPUTuner", "Close"]);
}

#[test]
fn an_app_that_does_not_close_holds_nothing_up_and_is_not_opened_twice() {
    let temp = Temp::new("reopen-stays");
    let mut machine = FakeMachine::new(&temp);
    machine.open = vec![(1, 1)];
    let (exit, dialog) = run_open_with(&machine, true, Ending::Closed, true);
    assert_eq!(exit, Exit::Installed);
    // Ten seconds of looks, four a second, and the first asking.
    assert_eq!(machine.asked_at_start.get(), 41);
    // Its window says itself that it is from before; the page is as ever.
    assert!(machine.opened.borrow().is_empty());
    let page = dialog.end();
    assert_eq!(buttons(page), ["Open GPUTuner", "Close"]);
    let details = page.details.clone().unwrap();
    assert!(details.contains("had not closed after 10 seconds"), "{details}");
}

#[test]
fn a_program_left_without_its_window_counts_as_closed_after_three_seconds() {
    let temp = Temp::new("reopen-ghost");
    let mut machine = FakeMachine::new(&temp);
    // The window goes at the third look; its program stays.
    machine.open = vec![(1, 1), (1, 1), (0, 1)];
    let (exit, dialog) = run_open(&machine, true, Ending::Closed);
    assert_eq!(exit, Exit::Installed);
    // Two looks with the window, then three seconds of four looks each and the last.
    assert_eq!(machine.asked_at_start.get(), 2 + 12 + 1);
    assert_eq!(machine.opened.borrow().len(), 1);
    assert!(dialog.ends().is_empty(), "{:?}", dialog.shown);
}

#[test]
fn what_did_not_go_as_intended_is_said_before_the_app_comes_back() {
    let temp = Temp::new("reopen-warned");
    let mut machine = FakeMachine::new(&temp);
    machine.open = vec![(1, 1), (0, 0)];
    machine.plan = Plan::Ends {
        code: 0,
        output: "Warning: The staging folder could not be removed.\n".into(),
        after: 0,
    };
    let (exit, dialog) = run_open(&machine, true, Ending::Closed);
    assert_eq!(exit, Exit::Installed);
    let page = dialog.end();
    assert_eq!(page.lines[1], words::WARNINGS_LINE);
    // It comes back by itself: nothing to offer.
    assert_eq!(buttons(page), ["Copy details", "Close"]);
    assert_eq!(page.default_button, CLOSE);
    assert_eq!(machine.opened.borrow().len(), 1);
}

#[test]
fn an_app_that_does_not_come_back_is_said() {
    let temp = Temp::new("reopen-fails");
    let mut machine = FakeMachine::new(&temp);
    machine.open = vec![(1, 1), (0, 0)];
    machine.open_result = Err("IShellWindows::FindWindowSW gave nothing".into());
    let (exit, dialog) = run_open(&machine, true, Ending::Closed);
    assert_eq!(exit, Exit::Installed);
    assert_eq!(dialog.end().lines, ["It could not be opened from here. Open it from the Start menu."]);
}

#[test]
fn after_a_failed_install_the_app_stays_closed_and_the_page_says_so_in_its_details() {
    let temp = Temp::new("reopen-failed");
    let mut machine = FakeMachine::new(&temp);
    machine.open = vec![(1, 1), (0, 0)];
    machine.plan = Plan::Ends { code: 1, output: "no\n".into(), after: 0 };
    let (exit, dialog) = run_open(&machine, true, Ending::Closed);
    assert_eq!(exit, Exit::Failed);
    assert!(machine.opened.borrow().is_empty());
    assert!(dialog.end().details.as_ref().unwrap().contains("Closed GPUTuner, which was open."));
}

#[test]
fn a_payload_that_fails_its_check_closes_nothing() {
    let temp = Temp::new("reopen-damaged");
    let mut machine = FakeMachine::new(&temp);
    machine.open = vec![(1, 1), (0, 0)];
    let mut payload = payload_of(&required_programs());
    let last = payload.len() - 1;
    payload[last - 10] ^= 0xff;
    let codec = cabinet();
    let clock = FakeClock::default();
    let setup = Setup {
        machine: &machine,
        clock: &clock,
        codec: &codec,
        trust: machine.trust.clone(),
        payload: Some(&payload[..]),
        version: VERSION,
        install_limit: INSTALL_LIMIT,
        poll: POLL,
        details: false,
    };
    let mut dialog = FakeDialog::answering(true);
    assert_eq!(run(&setup, &mut dialog), Exit::Failed);
    assert_eq!(machine.asked.get(), 0);
}
