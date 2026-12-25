//! The remove program's steps in order, with a fake dialog, a fake
//! uninstall and real folders under the temporary directory.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gt_platform::secure_dir::Trust;
use gt_platform::{CLI_EXE_NAME, SERVICE_EXE_NAME};

use super::{icacls, FakeClock, FakeDialog, FakeRunning, Plan, Shown, Temp, OUTSIDER};
use crate::removal::{
    run, Reload, Removal, RemoveExit, RemoveMachine, UNINSTALLERS, UNINSTALL_ARGS, UNINSTALL_LIMIT,
    UNINSTALL_RELOAD_ARGS, WILL_RELOAD_ARGS, WILL_RELOAD_LIMIT,
};
use crate::steps::{Running, SetupLock, POLL};
use crate::words::{self, PageKind, PROCEED};

/// The fake machine of the remove program.
struct FakeRemover {
    rights: bool,
    lock: Result<SetupLock, String>,
    lock_taken: Cell<bool>,
    program_dir: Result<PathBuf, String>,
    trust: Trust,
    /// What the read of whether the driver would reload does.
    read_plan: Plan,
    /// What uninstall does.
    plan: Plan,
    /// Whether the service is registered.
    registered: bool,
    /// Every program started, with its arguments, in order.
    starts: RefCell<Vec<(PathBuf, Vec<String>)>>,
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
    /// whatever is there. The read answers 2, cannot be told, so that the
    /// question and uninstall are as they were before reloads.
    fn at(temp: &Temp, program_dir: PathBuf) -> Self {
        Self {
            rights: true,
            lock: Ok(SetupLock::Taken),
            lock_taken: Cell::new(false),
            program_dir: Ok(program_dir),
            trust: temp.trust.clone(),
            read_plan: Plan::Ends { code: 2, output: READ_OUTPUT.into(), after: 0 },
            plan: Plan::Ends { code: 0, output: "uninstall: removed it all\n".into(), after: 2 },
            registered: false,
            starts: RefCell::new(Vec::new()),
        }
    }

    fn program_dir(&self) -> PathBuf {
        self.program_dir.clone().unwrap()
    }

    /// The program and arguments uninstall was started with, if it was.
    fn uninstall(&self) -> Option<(PathBuf, Vec<String>)> {
        self.starts.borrow().iter().find(|(_, args)| args.as_slice() != WILL_RELOAD_ARGS).cloned()
    }

    /// The arguments uninstall was started with.
    fn uninstall_args(&self) -> Vec<String> {
        self.uninstall().expect("uninstall was started").1
    }

    /// How often the read was started.
    fn reads(&self) -> usize {
        self.starts.borrow().iter().filter(|(_, args)| args.as_slice() == WILL_RELOAD_ARGS).count()
    }
}

/// What the fake read writes.
const READ_OUTPUT: &str = "will-reload: what the read said\n";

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

    fn service_registered(&self) -> bool {
        self.registered
    }

    fn start_cli(&self, cli: &Path, args: &[&str]) -> Result<Box<dyn Running>, String> {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        let plan = if args.as_slice() == WILL_RELOAD_ARGS { &self.read_plan } else { &self.plan };
        self.starts.borrow_mut().push((cli.to_path_buf(), args));
        if let Plan::NotStarted(why) = plan {
            return Err(why.clone());
        }
        Ok(Box::new(FakeRunning::new(plan.clone())))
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
        will_reload_limit: WILL_RELOAD_LIMIT,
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
    assert_eq!(dialog.kinds(), vec![PageKind::Working, PageKind::Question, PageKind::Working, PageKind::End]);
    let cli = machine.program_dir().join(CLI_EXE_NAME);
    assert_eq!(machine.uninstall().map(|(started, _)| started), Some(cli));
    // A page is there from the start, then the question.
    assert_eq!(dialog.shown[0], Shown::Working(words::preparing()));
    let Shown::Asked(question) = &dialog.shown[1] else { panic!("{:?}", dialog.shown) };
    assert_eq!(question.title, "Remove GPUTuner?");
    assert_eq!(question.default_button, PROCEED);
    let asked = question.details.clone().unwrap();
    assert!(asked.contains(&machine.program_dir().display().to_string()), "{asked}");
    assert!(asked.contains(r"C:\ProgramData\GPUTuner2"), "{asked}");
    let Shown::Working(working) = &dialog.shown[2] else { panic!("{:?}", dialog.shown) };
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
    // The read's output and answer first, then uninstall's own output word
    // for word, then the remove program's.
    let details = page.details.clone().unwrap();
    let cli = machine.program_dir().join(CLI_EXE_NAME);
    let read = format!(
        "{}\n\n{} service uninstall --will-reload ended with exit code 2.\n\n",
        READ_OUTPUT.trim_end(),
        cli.display()
    );
    assert!(details.starts_with(&format!("{read}uninstall: removed it all\n\n")), "{details}");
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
    // The read first, then uninstall's whole output with the prefixes.
    let details = page.details.clone().unwrap();
    assert!(details.starts_with(READ_OUTPUT), "{details}");
    let whole =
        format!("exit code 2.\n\n{}\n\nUninstall ended with exit code 0.", WARNED.trim_end());
    assert!(details.ends_with(&whole), "{details}");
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
    assert_eq!(dialog.kinds(), vec![PageKind::Working, PageKind::Question]);
    // The read was started before the question; uninstall was not.
    assert_eq!(machine.reads(), 1);
    assert!(machine.uninstall().is_none());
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
    assert!(machine.starts.borrow().is_empty());
}

#[test]
fn a_running_setup_or_removal_keeps_it_out() {
    let temp = Temp::new("rm-lock");
    let mut machine = FakeRemover::installed(&temp);
    machine.lock = Ok(SetupLock::HeldByAnother);
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Failed);
    assert_eq!(dialog.shown, vec![Shown::End(words::remove_already_running())]);
    assert!(machine.starts.borrow().is_empty());

    machine.lock = Err("access is denied".into());
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Failed);
    assert_eq!(dialog.end().title, "GPUTuner was not removed");
    assert!(dialog.end().details.as_ref().unwrap().contains("access is denied"));
    assert!(machine.starts.borrow().is_empty());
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
    assert!(machine.starts.borrow().is_empty());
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
    assert!(machine.starts.borrow().is_empty());
}

#[test]
fn without_the_command_line_program_the_service_program_removes_everything() {
    let temp = Temp::new("rm-service-only");
    let machine = FakeRemover::installed(&temp);
    let (dir, service) = (machine.program_dir(), machine.program_dir().join(SERVICE_EXE_NAME));
    std::fs::write(&service, b"the installed service program").unwrap();
    std::fs::remove_file(dir.join(CLI_EXE_NAME)).unwrap();
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Removed);
    assert_eq!(*asked(&dialog), question_as_before(&machine));
    assert_eq!(dialog.end().title, "GPUTuner is removed");
    // The same two starts, with the same arguments.
    assert_eq!(
        *machine.starts.borrow(),
        vec![(service.clone(), owned(WILL_RELOAD_ARGS)), (service, owned(UNINSTALL_ARGS))]
    );
}

#[test]
fn a_command_line_program_that_fails_the_check_is_passed_over_for_the_service_program() {
    let temp = Temp::new("rm-service-instead");
    let machine = FakeRemover::installed(&temp);
    let service = machine.program_dir().join(SERVICE_EXE_NAME);
    std::fs::write(&service, b"the installed service program").unwrap();
    let writable = ["/grant", &format!("*{OUTSIDER}:(W)")];
    icacls(&machine.program_dir().join(CLI_EXE_NAME), &writable);
    let (exit, _) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Removed);
    assert!(machine.starts.borrow().iter().all(|(started, _)| *started == service));
    assert_eq!(UNINSTALLERS, [CLI_EXE_NAME, SERVICE_EXE_NAME]);

    // Neither passes: nothing is started, and both are named.
    icacls(&service, &writable);
    machine.starts.borrow_mut().clear();
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Failed);
    let details = dialog.end().details.clone().unwrap();
    assert!(details.contains(CLI_EXE_NAME) && details.contains(SERVICE_EXE_NAME), "{details}");
    assert!(machine.starts.borrow().is_empty());
}

#[test]
fn a_service_that_is_still_registered_is_never_called_not_installed() {
    let temp = Temp::new("rm-registered");
    let parent = temp.dir("Program Files");
    let empty = temp.dir("Program Files/GPUTuner2");
    for dir in [empty, parent.join("none")] {
        let mut machine = FakeRemover::at(&temp, dir.clone());
        machine.registered = true;
        let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
        assert_eq!(exit, RemoveExit::Failed);
        let page = dialog.end();
        assert_eq!(page.title, "GPUTuner was not removed");
        assert_eq!(page.lines, ["Some of its files are missing. Install GPUTuner again, then remove it."]);
        let details = page.details.clone().unwrap();
        assert!(details.contains(&dir.display().to_string()), "{details}");
        assert!(details.contains("still registered") && details.contains("Nothing was changed"), "{details}");
        assert!(machine.starts.borrow().is_empty());
    }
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
    assert!(machine.starts.borrow().is_empty());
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
    assert!(machine.starts.borrow().is_empty());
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
    assert!(machine.starts.borrow().is_empty());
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

/// The question shown, right after the page that is there from the start.
fn asked(dialog: &FakeDialog) -> &words::Page {
    let Shown::Asked(question) = &dialog.shown[1] else { panic!("{:?}", dialog.shown) };
    question
}

/// The question as it was before reloads, for `machine`'s program folder.
fn question_as_before(machine: &FakeRemover) -> words::Page {
    let details = words::remove_question_details(
        &machine.program_dir(),
        Some(Path::new(r"C:\ProgramData\GPUTuner2")),
    );
    words::remove_question(details, false)
}

/// `args` as the fake records them.
fn owned(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

/// The read answering with exit code `code`.
fn read_answers(code: i32) -> Plan {
    Plan::Ends { code, output: READ_OUTPUT.into(), after: 0 }
}

#[test]
fn the_read_comes_first_with_its_arguments_and_thirty_seconds() {
    assert_eq!(WILL_RELOAD_LIMIT, Duration::from_secs(30));
    assert_eq!(WILL_RELOAD_ARGS, ["service", "uninstall", "--will-reload"]);
    assert_eq!(UNINSTALL_ARGS, ["service", "uninstall", "--at-restart"]);
    assert_eq!(UNINSTALL_RELOAD_ARGS, ["service", "uninstall", "--at-restart", "--reload-driver"]);
    assert_eq!(Reload::from_code(0), Reload::WillReload);
    assert_eq!(Reload::from_code(1), Reload::NothingHeld);
    for code in [2, 3, -1, 259, i32::MIN] {
        assert_eq!(Reload::from_code(code), Reload::CannotTell, "{code}");
    }
    let temp = Temp::new("rm-read-first");
    let machine = FakeRemover::installed(&temp);
    let (exit, _) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Removed);
    let cli = machine.program_dir().join(CLI_EXE_NAME);
    // The same program, the read first, then uninstall; nothing else.
    assert_eq!(
        *machine.starts.borrow(),
        vec![(cli.clone(), owned(WILL_RELOAD_ARGS)), (cli, owned(UNINSTALL_ARGS))]
    );
}

#[test]
fn answer_0_asks_with_the_reload_line_and_the_warning_sign_and_reloads() {
    let temp = Temp::new("rm-reload");
    let mut machine = FakeRemover::installed(&temp);
    machine.read_plan = read_answers(0);
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Removed);
    assert_eq!(exit.code(), 0);
    assert_eq!(dialog.kinds(), vec![PageKind::Working, PageKind::Question, PageKind::Working, PageKind::End]);
    let question = asked(&dialog);
    let before = question_as_before(&machine);
    assert_eq!(question.title, "Remove GPUTuner?");
    assert_eq!(
        question.lines,
        [
            "Removes the GPUTuner app and its service.",
            "Your settings and profiles are kept.",
            "The graphics driver reloads: the screen may go black for a few seconds, and a running \
             game may close.",
        ]
    );
    assert!(question.warning);
    assert!(!question.failure);
    // Remove stays the default; the buttons and details are as before.
    assert_eq!(question.default_button, PROCEED);
    assert_eq!(question.buttons, before.buttons);
    assert_eq!(question.details, before.details);
    assert_eq!(machine.reads(), 1);
    assert_eq!(machine.uninstall_args(), owned(UNINSTALL_RELOAD_ARGS));
    // No warning: the driver holds nothing, only files in use are left.
    let page = dialog.end();
    assert_eq!(page.title, "GPUTuner is removed");
    assert_eq!(page.lines, ["Its last files are deleted when Windows next restarts."]);
    assert_eq!(page.details, None);
    let buttons: Vec<&str> = page.buttons.iter().map(|button| button.text.as_str()).collect();
    assert_eq!(buttons, ["Close"]);
    assert!(!page.warning && !page.failure);
}

#[test]
fn answer_0_with_any_warning_asks_for_a_restart_with_the_warnings() {
    let temp = Temp::new("rm-reload-warned");
    let mut machine = FakeRemover::installed(&temp);
    machine.read_plan = read_answers(0);
    machine.plan = Plan::Ends { code: 0, output: WARNED.into(), after: 0 };
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Removed);
    assert_eq!(machine.uninstall_args(), owned(UNINSTALL_RELOAD_ARGS));
    let page = dialog.end();
    assert_eq!(
        page.lines,
        ["Restart Windows to finish.", "Something did not go as intended. The details say what."]
    );
    assert_eq!(page.details.as_deref(), Some(WARNED_DETAILS));
    let buttons: Vec<&str> = page.buttons.iter().map(|button| button.text.as_str()).collect();
    assert_eq!(buttons, ["Copy details", "Close"]);
}

#[test]
fn cancel_after_answer_0_starts_no_uninstall_and_changes_nothing() {
    let temp = Temp::new("rm-reload-cancel");
    let mut machine = FakeRemover::installed(&temp);
    machine.read_plan = read_answers(0);
    let (exit, dialog) = remove_with(&machine, false, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Cancelled);
    assert_eq!(exit.code(), 2);
    assert_eq!(dialog.kinds(), vec![PageKind::Working, PageKind::Question]);
    assert!(asked(&dialog).warning);
    assert_eq!(machine.reads(), 1);
    assert!(machine.uninstall().is_none());
    assert_eq!(super::names_in(&machine.program_dir()), [CLI_EXE_NAME]);
}

#[test]
fn answer_1_asks_as_before_and_names_only_the_last_files() {
    let temp = Temp::new("rm-nothing-held");
    let mut machine = FakeRemover::installed(&temp);
    machine.read_plan = read_answers(1);
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Removed);
    assert_eq!(*asked(&dialog), question_as_before(&machine));
    assert!(!asked(&dialog).warning);
    assert_eq!(machine.uninstall_args(), owned(UNINSTALL_ARGS));
    let page = dialog.end();
    assert_eq!(page.lines, ["Its last files are deleted when Windows next restarts."]);
    assert_eq!(page.details, None);

    // With warnings the line is the restart's: a warning may be that a file
    // or the folder could not be registered for deletion, after which "its
    // last files are deleted" would be false. Then the warnings' line and
    // details.
    machine.plan = Plan::Ends { code: 0, output: WARNED.into(), after: 0 };
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Removed);
    let page = dialog.end();
    assert_eq!(
        page.lines,
        ["Restart Windows to finish.", "Something did not go as intended. The details say what."]
    );
    assert_eq!(page.details.as_deref(), Some(WARNED_DETAILS));
    assert_eq!(page.buttons[0].id, words::COPY_DETAILS);
}

#[test]
fn every_other_answer_counts_as_2_and_the_removal_is_as_before() {
    let temp = Temp::new("rm-cannot-tell");
    let mut machine = FakeRemover::installed(&temp);
    let reads = [
        ("exit code 2", read_answers(2)),
        ("exit code 3", read_answers(3)),
        ("exit code -1", read_answers(-1)),
        ("a failed start", Plan::NotStarted("access is denied".into())),
        ("a timeout", Plan::Never { output: "waiting for the service\n".into() }),
    ];
    for (what, plan) in reads {
        machine.read_plan = plan;
        let output = "uninstall: removed it all\n".into();
        machine.plan = Plan::Ends { code: 0, output, after: 2 };
        machine.starts.borrow_mut().clear();
        let clock = FakeClock::default();
        let (exit, dialog) = remove_with(&machine, true, &clock);
        assert_eq!(exit, RemoveExit::Removed, "{what}");
        assert_eq!(*asked(&dialog), question_as_before(&machine), "{what}");
        assert_eq!(machine.reads(), 1, "{what}");
        assert_eq!(machine.uninstall_args(), owned(UNINSTALL_ARGS), "{what}");
        let page = dialog.end();
        assert_eq!(page.lines, ["Restart Windows to finish."], "{what}");
        assert_eq!(page.details, None, "{what}");
        // The read is waited for thirty seconds at most, then uninstall's
        // two looks.
        let read_wait = if what == "a timeout" { WILL_RELOAD_LIMIT } else { Duration::ZERO };
        assert_eq!(clock.now.get(), read_wait + POLL * 2, "{what}");

        // With warnings: the restart's line, the warnings' line, details.
        machine.plan = Plan::Ends { code: 0, output: WARNED.into(), after: 0 };
        let (_, dialog) = remove_with(&machine, true, &FakeClock::default());
        let page = dialog.end();
        assert_eq!(page.lines, ["Restart Windows to finish.", words::WARNINGS_LINE], "{what}");
        assert_eq!(page.details.as_deref(), Some(WARNED_DETAILS), "{what}");
    }
}

#[test]
fn a_page_is_shown_while_the_read_runs() {
    // A read that takes its whole thirty seconds must not look as if the
    // removal were over, or had never begun.
    let temp = Temp::new("rm-read-page");
    let mut machine = FakeRemover::installed(&temp);
    machine.read_plan = Plan::Never { output: String::new() };
    let (_, dialog) = remove_with(&machine, false, &FakeClock::default());
    assert_eq!(dialog.shown[0], Shown::Working(words::preparing()));
    assert_eq!(dialog.kinds(), vec![PageKind::Working, PageKind::Question]);
}

#[test]
fn with_the_option_the_reads_output_and_answer_come_first() {
    let temp = Temp::new("rm-read-details");
    let mut machine = FakeRemover::installed(&temp);
    machine.read_plan = read_answers(0);
    let (exit, dialog) = remove_with_option(&machine, true, &FakeClock::default(), true);
    assert_eq!(exit, RemoveExit::Removed);
    let page = dialog.end();
    assert_eq!(page.lines, ["Its last files are deleted when Windows next restarts."]);
    let cli = machine.program_dir().join(CLI_EXE_NAME);
    let details = page.details.clone().unwrap();
    let expected = format!(
        "{}\n\n{} service uninstall --will-reload ended with exit code 0.\n\n\
         uninstall: removed it all\n\nUninstall ended with exit code 0.",
        READ_OUTPUT.trim_end(),
        cli.display()
    );
    assert_eq!(details, expected);

    // A read that could not be started, and one that did not end in time.
    machine.read_plan = Plan::NotStarted("access is denied".into());
    let (_, dialog) = remove_with_option(&machine, true, &FakeClock::default(), true);
    let details = dialog.end().details.clone().unwrap();
    let start = format!(
        "{} service uninstall --will-reload could not be started: access is denied.\n\n\
         uninstall: removed it all",
        cli.display()
    );
    assert!(details.starts_with(&start), "{details}");
    machine.read_plan = Plan::Never { output: "waiting\n".into() };
    let (_, dialog) = remove_with_option(&machine, true, &FakeClock::default(), true);
    let details = dialog.end().details.clone().unwrap();
    assert!(details.starts_with("waiting\n\n"), "{details}");
    assert!(details.contains("has not ended after 30 seconds"), "{details}");
    assert!(details.contains("process 4242") && details.contains("did not end it"), "{details}");

    // Without the option the read is shown nowhere, on a failure either.
    machine.read_plan = read_answers(0);
    machine.plan = Plan::Ends { code: 3, output: "stuck\n".into(), after: 0 };
    let (_, dialog) = remove_with(&machine, true, &FakeClock::default());
    let details = dialog.end().details.clone().unwrap();
    assert!(details.starts_with("stuck\n\n"), "{details}");
    assert!(!details.contains("will-reload"), "{details}");
}

#[test]
fn a_failed_uninstall_after_answer_0_keeps_its_exit_code_and_names_the_command() {
    let temp = Temp::new("rm-reload-fails");
    let mut machine = FakeRemover::installed(&temp);
    machine.read_plan = read_answers(0);
    machine.plan =
        Plan::Ends { code: 3, output: "The service could not be stopped.\n".into(), after: 0 };
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Failed);
    assert_eq!(exit.code(), 1);
    assert_eq!(dialog.end().title, "GPUTuner was not removed");
    assert!(dialog.end().failure);

    machine.plan = Plan::NotStarted("access is denied".into());
    let (exit, dialog) = remove_with(&machine, true, &FakeClock::default());
    assert_eq!(exit, RemoveExit::Failed);
    let details = dialog.end().details.clone().unwrap();
    let expected = "service uninstall --at-restart --reload-driver could not be started: access \
                    is denied. Nothing was changed.";
    assert!(details.contains(expected), "{details}");
}
