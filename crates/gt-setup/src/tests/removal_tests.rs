//! The remove program's steps in order, with a fake dialog, a fake
//! uninstall and real folders under the temporary directory.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gt_platform::secure_dir::Trust;
use gt_platform::CLI_EXE_NAME;

use super::{icacls, FakeClock, FakeDialog, FakeRunning, Plan, Shown, Temp, OUTSIDER};
use crate::removal::{run, Removal, RemoveExit, RemoveMachine, UNINSTALL_LIMIT};
use crate::steps::{Running, SetupLock, POLL};
use crate::words::{self, PageKind, PROCEED};

/// The fake machine of the remove program.
struct FakeRemover {
    rights: bool,
    lock: Result<SetupLock, String>,
    lock_taken: Cell<bool>,
    program_dir: Result<PathBuf, String>,
    trust: Trust,
    plan: Plan,
    /// The program uninstall was started as, once it was.
    started: RefCell<Option<PathBuf>>,
}

impl FakeRemover {
    /// An elevated administrator; GPUTuner installed in a trusted program
    /// folder with a trusted `gputuner.exe`; uninstall ends with 0.
    fn installed(temp: &Temp) -> Self {
        temp.dir("Program Files");
        let program_dir = temp.dir("Program Files/GPUTuner2");
        std::fs::write(program_dir.join(CLI_EXE_NAME), b"the installed command line").unwrap();
        Self::at(temp, program_dir)
    }

    /// As [`Self::installed`], with `program_dir` as the program folder,
    /// whatever is there.
    fn at(temp: &Temp, program_dir: PathBuf) -> Self {
        Self {
            rights: true,
            lock: Ok(SetupLock::Taken),
            lock_taken: Cell::new(false),
            program_dir: Ok(program_dir),
            trust: temp.trust.clone(),
            plan: Plan::Ends { code: 0, output: "uninstall: removed it all\n".into(), after: 2 },
            started: RefCell::new(None),
        }
    }

    fn program_dir(&self) -> PathBuf {
        self.program_dir.clone().unwrap()
    }
}

impl RemoveMachine for FakeRemover {
    fn has_administrator_rights(&self) -> bool {
        self.rights
    }

    fn take_setup_lock(&self) -> Result<SetupLock, String> {
        self.lock_taken.set(true);
        self.lock.clone()
    }

    fn program_dir(&self) -> Result<PathBuf, String> {
        self.program_dir.clone()
    }

    fn data_dir(&self) -> Result<PathBuf, String> {
        Ok(PathBuf::from(r"C:\ProgramData\GPUTuner2"))
    }

    fn start_uninstall(&self, cli: &Path) -> Result<Box<dyn Running>, String> {
        *self.started.borrow_mut() = Some(cli.to_path_buf());
        if let Plan::NotStarted(why) = &self.plan {
            return Err(why.clone());
        }
        Ok(Box::new(FakeRunning::new(self.plan.clone())))
    }
}

/// Runs the remove program's steps on `machine`, answering the question
/// with `answer`, without `--details`.
fn remove_with(machine: &FakeRemover, answer: bool, clock: &FakeClock) -> (RemoveExit, FakeDialog) {
    remove_with_option(machine, answer, clock, false)
}

/// [`remove_with`], with `--details` when `details`.
fn remove_with_option(
    machine: &FakeRemover,
    answer: bool,
    clock: &FakeClock,
    details: bool,
) -> (RemoveExit, FakeDialog) {
    let removal = Removal {
        machine,
        clock,
        trust: machine.trust.clone(),
        uninstall_limit: UNINSTALL_LIMIT,
        poll: POLL,
        details,
    };
    let mut dialog = FakeDialog::answering(answer);
    let exit = run(&removal, &mut dialog);
    (exit, dialog)
}

#[test]
fn the_exit_codes_are_0_1_and_2() {
    assert_eq!(RemoveExit::Removed.code(), 0);
    assert_eq!(RemoveExit::Failed.code(), 1);
    assert_eq!(RemoveExit::Cancelled.code(), 2);
    assert_eq!(UNINSTALL_LIMIT, Duration::from_secs(600));
}

#[test]
fn removal_asks_then_runs_uninstall_at_restart_from_the_program_folder() {
    let temp = Temp::new("rm-ok");
    let machine = FakeRemover::installed(&temp);
    let clock = FakeClock::default();
    let (exit, dialog) = remove_with(&machine, true, &clock);
    assert_eq!(exit, RemoveExit::Removed);
    assert_eq!(exit.code(), 0);
    assert_eq!(dialog.kinds(), vec![PageKind::Question, PageKind::Working, PageKind::End]);
    assert_eq!(*machine.started.borrow(), Some(machine.program_dir().join(CLI_EXE_NAME)));
    let Shown::Asked(question) = &dialog.shown[0] else { panic!("{:?}", dialog.shown) };
    assert_eq!(question.title, "Remove GPUTuner?");
    assert_eq!(question.default_button, PROCEED);
    let asked = question.details.clone().unwrap();
    assert!(asked.contains(&machine.program_dir().display().to_string()), "{asked}");
    assert!(asked.contains(r"C:\ProgramData\GPUTuner2"), "{asked}");
    let Shown::Working(working) = &dialog.shown[1] else { panic!("{:?}", dialog.shown) };
    assert_eq!(*working, words::removing());
    let page = dialog.end();
    assert_eq!(page.title, "GPUTuner is removed");
    assert_eq!(page.lines, ["Restart Windows to finish."]);
    // A page that reports success: no log without --details.
    assert_eq!(page.details, None);
    assert_eq!(clock.now.get(), POLL * 2);
    // The remove program itself changes nothing in the folder.
    assert!(machine.program_dir().join(CLI_EXE_NAME).exists());
}

#[test]
fn with_the_option_the_removed_page_carries_uninstalls_output() {
    let temp = Temp::new("rm-details");
    let machine = FakeRemover::installed(&temp);
    let (exit, dialog) = remove_with_option(&machine, true, &FakeClock::default(), true);
    assert_eq!(exit, RemoveExit::Removed);
    let page = dialog.end();
    assert_eq!(page.title, "GPUTuner is removed");
    // Uninstall's own output word for word, then the remove program's.
    let details = page.details.clone().unwrap();
    assert!(details.starts_with("uninstall: removed it all\n\n"), "{details}");
    assert!(details.ends_with("Uninstall ended with exit code 0."), "{details}");
    let buttons: Vec<&str> = page.buttons.iter().map(|button| button.text.as_str()).collect();
    assert_eq!(buttons, ["Close"]);
}

/// Uninstall's output with two warnings among the progress, the second
/// carried on by an indented line.
const WARNED: &str = "Stopping the service.\n\
    Warning: The Start menu shortcut could not be removed: access is denied.\n\
    The service is deleted.\n\
    Warning: The entry under Installed apps could not be removed.\n\
    \x20 Windows offers to take it off the list.\n\
    Files in use go at the restart.\n";

/// The warnings of [`WARNED`] as the details hold them.
const WARNED_DETAILS: &str = "The Start menu shortcut could not be removed: access is denied.\n\
    \n\
    The entry under Installed apps could not be removed.\n\
    \x20 Windows offers to take it off the list.";

#[test]
fn a_removal_with_warnings_says_so_and_the_details_hold_the_warnings_alone() {
    let temp = Temp::new("rm-warned");
    let mut machine = FakeRemover::installed(&temp);
    machine.plan = Plan::Ends { code: 0, output: WARNED.into(), after: 0 };
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    // A warning is not a failure: the exit code is unchanged.
    assert_eq!(exit, RemoveExit::Removed);
    assert_eq!(exit.code(), 0);
    let page = dialog.end();
    assert_eq!(page.title, "GPUTuner is removed");
    assert_eq!(
        page.lines,
        ["Restart Windows to finish.", "Something did not go as intended. The details say what."]
    );
    assert_eq!(page.details.as_deref(), Some(WARNED_DETAILS));
    let buttons: Vec<&str> = page.buttons.iter().map(|button| button.text.as_str()).collect();
    assert_eq!(buttons, ["Copy details", "Close"]);
    assert!(!page.failure);
    // CRLF line ends in the captured output change nothing.
    machine.plan = Plan::Ends { code: 0, output: WARNED.replace('\n', "\r\n"), after: 0 };
    let (_, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(dialog.end().details.as_deref(), Some(WARNED_DETAILS));
}

#[test]
fn with_the_option_a_removal_with_warnings_has_the_whole_output_and_the_line() {
    let temp = Temp::new("rm-warned-details");
    let mut machine = FakeRemover::installed(&temp);
    machine.plan = Plan::Ends { code: 0, output: WARNED.into(), after: 0 };
    let (_, dialog) = remove_with_option(&machine, true, &FakeClock::default(), true);
    let page = dialog.end();
    assert_eq!(page.lines[1], words::WARNINGS_LINE);
    let details = page.details.clone().unwrap();
    assert!(details.starts_with(&format!("{}\n\n", WARNED.trim_end())), "{details}");
    assert!(details.ends_with("Uninstall ended with exit code 0."), "{details}");
}

#[test]
fn a_failed_uninstall_with_warnings_shows_the_whole_output_with_the_prefix() {
    let temp = Temp::new("rm-warned-failed");
    let mut machine = FakeRemover::installed(&temp);
    machine.plan = Plan::Ends { code: 2, output: WARNED.into(), after: 0 };
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Failed);
    assert_eq!(exit.code(), 1);
    let page = dialog.end();
    assert_eq!(page.title, "GPUTuner was not removed");
    assert_eq!(page.lines, ["The details say what was changed and what was not."]);
    let details = page.details.clone().unwrap();
    assert!(details.starts_with(&format!("{}\n\n", WARNED.trim_end())), "{details}");
    assert!(details.contains("Uninstall ended with exit code 2."), "{details}");
}

#[test]
fn a_failed_uninstall_has_its_details_without_the_option_too() {
    let temp = Temp::new("rm-fails-nooption");
    let mut machine = FakeRemover::installed(&temp);
    machine.plan = Plan::Ends { code: 2, output: "stuck\n".into(), after: 0 };
    let (_, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert!(dialog.end().details.as_ref().unwrap().starts_with("stuck"));
}

#[test]
fn cancel_starts_nothing() {
    let temp = Temp::new("rm-cancel");
    let machine = FakeRemover::installed(&temp);
    let (exit, dialog) = remove_with(&machine, false, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Cancelled);
    assert_eq!(exit.code(), 2);
    assert_eq!(dialog.kinds(), vec![PageKind::Question]);
    assert!(machine.started.borrow().is_none());
}

#[test]
fn without_rights_nothing_is_asked_or_started() {
    let temp = Temp::new("rm-rights");
    let mut machine = FakeRemover::installed(&temp);
    machine.rights = false;
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Failed);
    assert_eq!(dialog.shown, vec![Shown::End(words::remove_no_rights())]);
    assert!(!machine.lock_taken.get());
    assert!(machine.started.borrow().is_none());
}

#[test]
fn a_running_setup_or_removal_keeps_it_out() {
    let temp = Temp::new("rm-lock");
    let mut machine = FakeRemover::installed(&temp);
    machine.lock = Ok(SetupLock::HeldByAnother);
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Failed);
    assert_eq!(dialog.shown, vec![Shown::End(words::remove_already_running())]);
    assert!(machine.started.borrow().is_none());

    machine.lock = Err("access is denied".into());
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Failed);
    assert_eq!(dialog.end().title, "GPUTuner was not removed");
    assert!(dialog.end().details.as_ref().unwrap().contains("access is denied"));
    assert!(machine.started.borrow().is_none());
}

#[test]
fn the_lock_is_taken_before_the_program_folder_is_looked_at() {
    let temp = Temp::new("rm-lockfirst");
    let mut machine = FakeRemover::installed(&temp);
    machine.program_dir = Err("never asked".into());
    machine.lock = Ok(SetupLock::HeldByAnother);
    let (_, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert!(machine.lock_taken.get());
    assert_eq!(dialog.end().title, words::remove_already_running().title);
}

#[test]
fn no_program_folder_is_not_installed() {
    let temp = Temp::new("rm-nofolder");
    let parent = temp.dir("Program Files");
    let machine = FakeRemover::at(&temp, parent.join("GPUTuner2"));
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Failed);
    assert_eq!(dialog.kinds(), vec![PageKind::End]);
    let page = dialog.end();
    assert_eq!(page.title, "GPUTuner is not installed");
    assert_eq!(page.lines, ["There is nothing to remove."]);
    let details = page.details.clone().unwrap();
    assert!(details.contains(&machine.program_dir().display().to_string()), "{details}");
    assert!(details.ends_with(words::NOT_INSTALLED_NOTE), "{details}");
    assert!(machine.started.borrow().is_none());
}

#[test]
fn a_program_folder_without_the_command_line_program_is_not_installed() {
    let temp = Temp::new("rm-nocli");
    temp.dir("Program Files");
    let program_dir = temp.dir("Program Files/GPUTuner2");
    let machine = FakeRemover::at(&temp, program_dir);
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Failed);
    assert_eq!(dialog.end().title, "GPUTuner is not installed");
    assert!(dialog.end().details.as_ref().unwrap().contains(CLI_EXE_NAME));
    assert!(machine.started.borrow().is_none());
}

#[test]
fn a_program_folder_others_can_write_is_refused_and_nothing_is_started() {
    let temp = Temp::new("rm-untrusted");
    let machine = FakeRemover::installed(&temp);
    icacls(&machine.program_dir(), &["/grant", &format!("*{OUTSIDER}:(W)")]);
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Failed);
    assert_eq!(dialog.kinds(), vec![PageKind::End]);
    let page = dialog.end();
    assert_eq!(page.title, "GPUTuner was not removed");
    let details = page.details.clone().unwrap();
    assert!(details.contains("is not trusted"), "{details}");
    assert!(details.contains("Nothing was changed"), "{details}");
    assert!(machine.started.borrow().is_none());
}

#[test]
fn a_command_line_program_others_can_write_is_refused_and_not_started() {
    let temp = Temp::new("rm-untrusted-cli");
    let machine = FakeRemover::installed(&temp);
    icacls(&machine.program_dir().join(CLI_EXE_NAME), &["/grant", &format!("*{OUTSIDER}:(W)")]);
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Failed);
    let page = dialog.end();
    assert_eq!(page.title, "GPUTuner was not removed");
    let details = page.details.clone().unwrap();
    assert!(details.contains("does not pass the file check"), "{details}");
    assert!(machine.started.borrow().is_none());
}

#[test]
fn a_command_line_program_with_a_second_name_is_refused() {
    // The file check an installed program is held to allows one name only.
    let temp = Temp::new("rm-hardlink");
    let machine = FakeRemover::installed(&temp);
    let other = temp.dir("other");
    std::fs::hard_link(machine.program_dir().join(CLI_EXE_NAME), other.join("copy.exe")).unwrap();
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Failed);
    assert!(dialog.end().details.as_ref().unwrap().contains("does not pass the file check"));
    assert!(machine.started.borrow().is_none());
}

#[test]
fn a_program_folder_that_cannot_be_located_ends_it_with_nothing_changed() {
    let temp = Temp::new("rm-nodir");
    let mut machine = FakeRemover::installed(&temp);
    machine.program_dir = Err("Windows gave no Program Files folder".into());
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Failed);
    assert_eq!(dialog.end().title, "GPUTuner was not removed");
    let details = dialog.end().details.clone().unwrap();
    assert!(details.contains("no Program Files folder") && details.contains("Nothing was changed"));
}

#[test]
fn a_failed_uninstall_carries_its_output_and_exit_code() {
    let temp = Temp::new("rm-fails");
    let mut machine = FakeRemover::installed(&temp);
    machine.plan = Plan::Ends { code: 3, output: "The service could not be stopped.\n".into(), after: 0 };
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Failed);
    let page = dialog.end();
    assert_eq!(page.title, "GPUTuner was not removed");
    let buttons: Vec<&str> = page.buttons.iter().map(|button| button.text.as_str()).collect();
    assert_eq!(buttons, ["Copy details", "Close"]);
    let details = page.details.clone().unwrap();
    assert!(details.starts_with("The service could not be stopped.\n\n"), "{details}");
    assert!(details.contains("Uninstall ended with exit code 3."), "{details}");
}

#[test]
fn an_uninstall_that_cannot_be_started_is_said() {
    let temp = Temp::new("rm-nostart");
    let mut machine = FakeRemover::installed(&temp);
    machine.plan = Plan::NotStarted("access is denied".into());
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Failed);
    let details = dialog.end().details.clone().unwrap();
    assert!(details.contains("--at-restart could not be started: access is denied"), "{details}");
}

#[test]
fn past_ten_minutes_it_says_so_and_ends_no_process() {
    let temp = Temp::new("rm-slow");
    let mut machine = FakeRemover::installed(&temp);
    machine.plan = Plan::Never { output: "Stopping the service ...\n".into() };
    let clock = FakeClock::default();
    let (exit, dialog) = remove_with(&machine, true, &clock);
    assert_eq!(exit, RemoveExit::Failed);
    assert!(clock.now.get() >= UNINSTALL_LIMIT);
    assert!(clock.now.get() < UNINSTALL_LIMIT + Duration::from_secs(1));
    let details = dialog.end().details.clone().unwrap();
    assert!(details.starts_with("Stopping the service ..."), "{details}");
    assert!(details.contains("has not finished after 10 minutes"), "{details}");
    assert!(details.contains("process 4242") && details.contains("did not end it"), "{details}");
}
