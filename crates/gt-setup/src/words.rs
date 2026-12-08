//! The words of the setup's and the remove program's dialogs, as data: each
//! page's title, its lines, its buttons and what lies under "More details".
//! The pages of the design's tables ("The words", under "The setup
//! program", and "The remove program's own steps", under "The setup's
//! second slice", in docs/ARCHITECTURE.md) are given verbatim; the pages
//! the tables have no row for (no administrator rights, another setup
//! running, a setup built without a payload, a damaged payload, the end of
//! a build without the window, and the same for the removal) follow their
//! rules: the title is what happened or what is asked, at most three short
//! lines, verbs on the buttons.
//!
//! Nothing here touches the machine: [`crate::dialog`] draws a [`Page`],
//! and the tests read the words.

use std::path::Path;

use gt_platform::CLI_EXE_NAME;

/// The setup's dialog window's own title, in its title bar.
pub const WINDOW_TITLE: &str = "GPUTuner Setup";

/// The remove program's dialog window's own title: the description its
/// version resource gives Windows' prompt.
pub const REMOVE_WINDOW_TITLE: &str = "Remove GPUTuner";

/// The text of the control that shows "More details".
pub const MORE_DETAILS: &str = "More details";

/// The text of the same control while the details are shown.
pub const FEWER_DETAILS: &str = "Fewer details";

/// The id of the button that goes ahead (Install, Update or Remove).
pub const PROCEED: i32 = 100;

/// The id of the Cancel button: Windows' own `IDCANCEL`, so that Escape and
/// the title bar's close button count as Cancel.
pub const CANCEL: i32 = 2;

/// The id of a Close button.
pub const CLOSE: i32 = 101;

/// The id of the Copy details button.
pub const COPY_DETAILS: i32 = 102;

/// The id of the Open GPUTuner button on the setup's last page.
pub const OPEN: i32 = 103;

/// Which part of the setup a page belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageKind {
    /// The question: going ahead or cancelling.
    Question,
    /// While the setup works: a moving bar; the dialog cannot be closed.
    Working,
    /// The end: Close, Open GPUTuner (and Copy details) end the dialog.
    End,
}

/// One button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Button {
    /// Its id: [`PROCEED`], [`CANCEL`], [`CLOSE`], [`COPY_DETAILS`] or
    /// [`OPEN`].
    pub id: i32,
    /// The verb on it.
    pub text: String,
}

/// One page of the dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// Which part of the setup it belongs to.
    pub kind: PageKind,
    /// The dialog window's title, in its title bar: [`WINDOW_TITLE`] or
    /// [`REMOVE_WINDOW_TITLE`].
    pub window_title: &'static str,
    /// The title: the question, or what happened.
    pub title: String,
    /// At most three short lines under it.
    pub lines: Vec<String>,
    /// Its buttons, in order.
    pub buttons: Vec<Button>,
    /// The button that is the default.
    pub default_button: i32,
    /// What lies under "More details", when anything does.
    pub details: Option<String>,
    /// Whether it reports a failure (the dialog shows Windows' error icon).
    pub failure: bool,
}

fn button(id: i32, text: &str) -> Button {
    Button { id, text: text.to_owned() }
}

/// A Close button, the default, alone: the buttons of most end pages.
fn close_only() -> (Vec<Button>, i32) {
    (vec![button(CLOSE, "Close")], CLOSE)
}

/// An end page of the setup.
fn end(title: &str, lines: &[&str], details: Option<String>, failure: bool) -> Page {
    let (buttons, default_button) = if failure && details.is_some() {
        (vec![button(COPY_DETAILS, "Copy details"), button(CLOSE, "Close")], CLOSE)
    } else {
        close_only()
    };
    Page {
        kind: PageKind::End,
        window_title: WINDOW_TITLE,
        title: title.to_owned(),
        lines: lines.iter().map(|line| (*line).to_owned()).collect(),
        buttons,
        default_button,
        details,
        failure,
    }
}

/// The same end page as the remove program's.
fn removal(mut page: Page) -> Page {
    page.window_title = REMOVE_WINDOW_TITLE;
    page
}

/// The warranty line of the question.
pub const WARRANTY_LINE: &str =
    "It comes without warranty. Changing power limits is at your own risk.";

/// The question when nothing is installed, or (`update`) when a service
/// program is in the program folder. Install (or Update) is the default
/// button: the person has just started the setup and answered Windows'
/// prompt.
pub fn question(version: &str, update: bool, details: String) -> Page {
    let (title, first, verb) = if update {
        (
            format!("Update GPUTuner to {version}?"),
            "GPUTuner is already installed. Your settings and profiles are kept.",
            "Update",
        )
    } else {
        (
            format!("Install GPUTuner {version}?"),
            "Adds the GPUTuner app and a service that starts with Windows.",
            "Install",
        )
    };
    Page {
        kind: PageKind::Question,
        window_title: WINDOW_TITLE,
        title,
        lines: vec![first.to_owned(), WARRANTY_LINE.to_owned()],
        buttons: vec![button(PROCEED, verb), button(CANCEL, "Cancel")],
        default_button: PROCEED,
        details: Some(details),
        failure: false,
    }
}

/// The settings folder as the details name it.
fn data_words(data_dir: Option<&Path>) -> String {
    match data_dir {
        Some(dir) => dir.display().to_string(),
        None => "the GPUTuner2 folder in ProgramData".to_owned(),
    }
}

/// What lies under "More details" of the question: where the programs and
/// the data go, that the service runs as SYSTEM and also starts in Safe
/// Mode, and how to remove it: under Windows' "Installed apps", or by the
/// command line. Pure.
pub fn question_details(program_dir: &Path, data_dir: Option<&Path>) -> String {
    let cli = program_dir.join(CLI_EXE_NAME);
    format!(
        "Programs: {}\nSettings, profiles and the service log: {}\n\nThe service runs as SYSTEM. It \
         starts with Windows, and also in Safe Mode, where it removes this app's power limit \
         changes.\n\nTo remove GPUTuner, find it under Installed apps in Windows' Settings and \
         choose Uninstall. The settings folder is kept.\nOr run in an administrator terminal:\n\
         PowerShell: & \"{}\" service uninstall\nCommand Prompt: \"{}\" service uninstall",
        program_dir.display(),
        data_words(data_dir),
        cli.display(),
        cli.display()
    )
}

/// While the setup works: no line, a moving bar. A task dialog always has
/// at least one button, so it carries one Close button, disabled for as
/// long as the page shows.
pub fn working() -> Page {
    let (buttons, default_button) = close_only();
    Page {
        kind: PageKind::Working,
        window_title: WINDOW_TITLE,
        title: "Installing GPUTuner".to_owned(),
        lines: Vec::new(),
        buttons,
        default_button,
        details: None,
        failure: false,
    }
}

/// What was installed, as the end page of a successful install tells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Installed {
    /// A build without the window: the service and the command line, and
    /// no Start menu shortcut.
    WithoutWindow,
    /// The window, and the setup found the Start menu's shortcut there.
    WithShortcut,
    /// The window, but the setup did not find the shortcut there.
    WithoutShortcut,
}

/// The end when install succeeded; `output` is install's own output and
/// the setup's notes. A page that reports success has no "More details"
/// (owner, 2026-12-08), unless `show_details` (the option `--details`) or
/// the Start menu's shortcut is missing: then the details say why. With the
/// window the page offers Open GPUTuner (the default) beside Close; without
/// it the line says what is installed, and Close is the only button.
pub fn done(output: String, installed: Installed, show_details: bool) -> Page {
    let (line, window) = match installed {
        Installed::WithoutWindow => ("The service and the command line are installed.", false),
        Installed::WithShortcut => ("It is also in the Start menu.", true),
        Installed::WithoutShortcut => ("No Start menu entry could be made. The details say why.", true),
    };
    let details = (show_details || installed == Installed::WithoutShortcut).then_some(output);
    let mut page = end("GPUTuner is installed", &[line], details, false);
    if window {
        page.buttons = vec![button(OPEN, "Open GPUTuner"), button(CLOSE, "Close")];
        page.default_button = OPEN;
    }
    page
}

/// The end after Open GPUTuner was clicked and the desktop's shell could
/// not open the window; the details are `reason` alone, or, with
/// `--details`, the reason and then install's output (`output`).
pub fn not_opened(reason: String, output: Option<&str>) -> Page {
    let details = match output {
        Some(output) if !output.is_empty() => format!("{reason}\n\n{output}"),
        _ => reason,
    };
    end(
        "GPUTuner is installed",
        &["It could not be opened from here. Open it from the Start menu."],
        Some(details),
        false,
    )
}

/// The end when install failed, or the setup could not run it; `details`
/// is install's own output and what the setup did.
pub fn failed(details: String) -> Page {
    end(
        "GPUTuner was not installed",
        &["The details say what was changed and what was not."],
        Some(details),
        true,
    )
}

/// The end when the setup runs without administrator rights (not in the
/// design's table: Windows' prompt normally gives them before it starts).
pub fn no_rights() -> Page {
    end(
        "GPUTuner Setup needs administrator rights",
        &["Nothing was changed.", "Start it again and choose Yes when Windows asks."],
        None,
        true,
    )
}

/// The end when another GPUTuner Setup is already running (not in the
/// design's table).
pub fn already_running() -> Page {
    end(
        "GPUTuner Setup is already running",
        &["Nothing was changed. Finish the other setup first."],
        None,
        true,
    )
}

/// The end of a setup built without a payload (not in the design's table).
pub fn nothing_to_install(version: &str) -> Page {
    end(
        "This setup has nothing to install",
        &[&format!(
            "This build of GPUTuner Setup {version} carries no GPUTuner. Nothing was changed."
        )],
        None,
        true,
    )
}

/// The end when the payload is damaged or is not a build (not in the
/// design's table); `details` says what is wrong with it.
pub fn damaged(details: String) -> Page {
    end("This setup is damaged", &["Nothing was changed. Download the setup again."], Some(details), true)
}

/// The remove program's question. Remove is the default button: the person
/// has just asked Windows for the removal and answered its prompt.
pub fn remove_question(details: String) -> Page {
    Page {
        kind: PageKind::Question,
        window_title: REMOVE_WINDOW_TITLE,
        title: "Remove GPUTuner?".to_owned(),
        lines: vec![
            "Removes the GPUTuner app and its service.".to_owned(),
            "Your settings and profiles are kept.".to_owned(),
        ],
        buttons: vec![button(PROCEED, "Remove"), button(CANCEL, "Cancel")],
        default_button: PROCEED,
        details: Some(details),
        failure: false,
    }
}

/// What lies under "More details" of the removal's question: what is
/// removed, and that the data folder stays and where it is. Pure.
pub fn remove_question_details(program_dir: &Path, data_dir: Option<&Path>) -> String {
    format!(
        "Removed: the service, the programs in {}, the Start menu shortcut and the entry under \
         Installed apps. Files that are in use, this program among them, are removed when Windows \
         restarts.\n\nKept: settings, profiles and the service log, in {}. Delete that folder \
         yourself if you no longer want them.",
        program_dir.display(),
        data_words(data_dir)
    )
}

/// While the removal works: a moving bar and one disabled Close button, as
/// the setup's.
pub fn removing() -> Page {
    let mut page = working();
    page.window_title = REMOVE_WINDOW_TITLE;
    page.title = "Removing GPUTuner".to_owned();
    page
}

/// The end when uninstall succeeded; `output` is uninstall's own output.
/// A page that reports success has no "More details" unless `show_details`
/// (the option `--details`).
pub fn removed(output: String, show_details: bool) -> Page {
    let details = show_details.then_some(output);
    removal(end("GPUTuner is removed", &["Restart Windows to finish."], details, false))
}

/// The end when uninstall failed, or the remove program could not run it,
/// or the program folder is not as it must be; `details` says what.
pub fn not_removed(details: String) -> Page {
    removal(end(
        "GPUTuner was not removed",
        &["The details say what was changed and what was not."],
        Some(details),
        true,
    ))
}

/// What the details of "GPUTuner is not installed" add to where the remove
/// program looked: the entry under Installed apps, and how to clear all.
pub const NOT_INSTALLED_NOTE: &str =
    "GPUTuner may still be listed under Installed apps in Windows' Settings. When its remove \
     program is gone, Windows offers to take the entry off the list when you choose Uninstall \
     there.\nInstalling GPUTuner again and then removing it clears everything.";

/// The end when there is no program folder, or no `gputuner.exe` in it;
/// `looked` says where the remove program looked, and the details add
/// [`NOT_INSTALLED_NOTE`].
pub fn not_installed(looked: String) -> Page {
    let details = format!("{looked}\n\n{NOT_INSTALLED_NOTE}");
    removal(end("GPUTuner is not installed", &["There is nothing to remove."], Some(details), false))
}

/// The end when the remove program runs without administrator rights (not
/// in the design's table).
pub fn remove_no_rights() -> Page {
    removal(end(
        "Removing GPUTuner needs administrator rights",
        &["Nothing was changed.", "Start the removal again and choose Yes when Windows asks."],
        None,
        true,
    ))
}

/// The end when a setup or another removal holds the setup's lock (not in
/// the design's table).
pub fn remove_already_running() -> Page {
    removal(end(
        "GPUTuner Setup or a removal is already running",
        &["Nothing was changed. Let it finish first."],
        None,
        true,
    ))
}

/// Every page with sample text, in the order the setup and then the remove
/// program can show them, each success page both without and with
/// `--details`: for the preview and the tests of the words.
pub fn sample_pages(version: &str) -> Vec<Page> {
    let program_dir = Path::new(r"C:\Program Files\GPUTuner2");
    let data_dir = Path::new(r"C:\ProgramData\GPUTuner2");
    let details = question_details(program_dir, Some(data_dir));
    let output = "(Sample) This is where install's own output is shown, word for word.".to_owned();
    let removal_output =
        "(Sample) This is where uninstall's own output is shown, word for word.".to_owned();
    let reason = "(Sample) Why the desktop's shell could not open it.";
    vec![
        question(version, false, details.clone()),
        question(version, true, details),
        working(),
        done(output.clone(), Installed::WithShortcut, false),
        done(output.clone(), Installed::WithShortcut, true),
        done(output.clone(), Installed::WithoutShortcut, false),
        not_opened(reason.to_owned(), None),
        not_opened(reason.to_owned(), Some(&output)),
        done(output.clone(), Installed::WithoutWindow, false),
        done(output.clone(), Installed::WithoutWindow, true),
        failed(output),
        no_rights(),
        already_running(),
        nothing_to_install(version),
        damaged("(Sample) What is wrong with the payload.".to_owned()),
        remove_question(remove_question_details(program_dir, Some(data_dir))),
        removing(),
        removed(removal_output.clone(), false),
        removed(removal_output.clone(), true),
        not_removed(removal_output),
        not_installed(format!(
            "(Sample) There is no {} in {}.",
            CLI_EXE_NAME,
            program_dir.display()
        )),
        remove_no_rights(),
        remove_already_running(),
    ]
}
