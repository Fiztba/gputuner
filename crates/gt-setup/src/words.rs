//! The words of the setup's dialog, as data: each page's title, its lines,
//! its buttons and what lies under "More details". The pages of the
//! design's table ("The words", under "The setup program" in
//! docs/ARCHITECTURE.md) are given verbatim; the pages the table has no row
//! for (no administrator rights, another setup running, a setup built
//! without a payload, a damaged payload, the end of a build without the
//! window) follow its rules: the title is what happened or what is asked,
//! at most three short lines, verbs on the buttons.
//!
//! Nothing here touches the machine: [`crate::dialog`] draws a [`Page`],
//! and the tests read the words.

use std::path::Path;

use gt_platform::CLI_EXE_NAME;

/// The dialog window's own title, in its title bar.
pub const WINDOW_TITLE: &str = "GPUTuner Setup";

/// The text of the control that shows "More details".
pub const MORE_DETAILS: &str = "More details";

/// The text of the same control while the details are shown.
pub const FEWER_DETAILS: &str = "Fewer details";

/// The id of the button that goes ahead (Install or Update).
pub const PROCEED: i32 = 100;

/// The id of the Cancel button: Windows' own `IDCANCEL`, so that Escape and
/// the title bar's close button count as Cancel.
pub const CANCEL: i32 = 2;

/// The id of a Close button.
pub const CLOSE: i32 = 101;

/// The id of the Copy details button.
pub const COPY_DETAILS: i32 = 102;

/// Which part of the setup a page belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageKind {
    /// The question: going ahead or cancelling.
    Question,
    /// While the setup works: a moving bar; the dialog cannot be closed.
    Working,
    /// The end: Close (and Copy details) end the dialog.
    End,
}

/// One button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Button {
    /// Its id: [`PROCEED`], [`CANCEL`], [`CLOSE`] or [`COPY_DETAILS`].
    pub id: i32,
    /// The verb on it.
    pub text: String,
}

/// One page of the dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// Which part of the setup it belongs to.
    pub kind: PageKind,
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
        title,
        lines: vec![first.to_owned(), WARRANTY_LINE.to_owned()],
        buttons: vec![button(PROCEED, verb), button(CANCEL, "Cancel")],
        default_button: PROCEED,
        details: Some(details),
        failure: false,
    }
}

/// What lies under "More details" of the question: where the programs and
/// the data go, that the service runs as SYSTEM and also starts in Safe
/// Mode, and the command that removes it. Pure.
pub fn question_details(program_dir: &Path, data_dir: Option<&Path>) -> String {
    let cli = program_dir.join(CLI_EXE_NAME);
    let data = match data_dir {
        Some(dir) => format!("Settings, profiles and the service log: {}", dir.display()),
        None => "Settings, profiles and the service log: the GPUTuner2 folder in ProgramData"
            .to_owned(),
    };
    format!(
        "Programs: {}\n{data}\n\nThe service runs as SYSTEM. It starts with Windows, and also in \
         Safe Mode, where it removes this app's power limit changes.\n\nTo remove GPUTuner, run in \
         an administrator terminal (the settings folder is kept):\nPowerShell: & \"{}\" service \
         uninstall\nCommand Prompt: \"{}\" service uninstall",
        program_dir.display(),
        cli.display(),
        cli.display()
    )
}

/// While the setup works: no line, a moving bar. A task dialog always has
/// at least one button, so it carries one Close button, disabled for as
/// long as the page shows.
pub fn working() -> Page {
    Page {
        kind: PageKind::Working,
        title: "Installing GPUTuner".to_owned(),
        lines: Vec::new(),
        buttons: vec![button(CLOSE, "Close")],
        default_button: CLOSE,
        details: None,
        failure: false,
    }
}

/// The end when install succeeded; `details` is install's own output.
/// With the window in the build (`window`), install has written the Start
/// menu's shortcut; without it, it wrote none, and the line says what is
/// installed instead.
pub fn done(details: String, window: bool) -> Page {
    let line = if window {
        "Open it from the Start menu."
    } else {
        "The service and the command line are installed."
    };
    Page {
        kind: PageKind::End,
        title: "GPUTuner is installed".to_owned(),
        lines: vec![line.to_owned()],
        buttons: vec![button(CLOSE, "Close")],
        default_button: CLOSE,
        details: Some(details),
        failure: false,
    }
}

/// The end when install failed, or the setup could not run it; `details`
/// is install's own output and what the setup did.
pub fn failed(details: String) -> Page {
    Page {
        kind: PageKind::End,
        title: "GPUTuner was not installed".to_owned(),
        lines: vec!["The details say what was changed and what was not.".to_owned()],
        buttons: vec![button(COPY_DETAILS, "Copy details"), button(CLOSE, "Close")],
        default_button: CLOSE,
        details: Some(details),
        failure: true,
    }
}

/// The end when the setup runs without administrator rights (not in the
/// design's table: Windows' prompt normally gives them before it starts).
pub fn no_rights() -> Page {
    Page {
        kind: PageKind::End,
        title: "GPUTuner Setup needs administrator rights".to_owned(),
        lines: vec![
            "Nothing was changed.".to_owned(),
            "Start it again and choose Yes when Windows asks.".to_owned(),
        ],
        buttons: vec![button(CLOSE, "Close")],
        default_button: CLOSE,
        details: None,
        failure: true,
    }
}

/// The end when another GPUTuner Setup is already running (not in the
/// design's table).
pub fn already_running() -> Page {
    Page {
        kind: PageKind::End,
        title: "GPUTuner Setup is already running".to_owned(),
        lines: vec!["Nothing was changed. Finish the other setup first.".to_owned()],
        buttons: vec![button(CLOSE, "Close")],
        default_button: CLOSE,
        details: None,
        failure: true,
    }
}

/// The end of a setup built without a payload (not in the design's table).
pub fn nothing_to_install(version: &str) -> Page {
    Page {
        kind: PageKind::End,
        title: "This setup has nothing to install".to_owned(),
        lines: vec![format!(
            "This build of GPUTuner Setup {version} carries no GPUTuner. Nothing was changed."
        )],
        buttons: vec![button(CLOSE, "Close")],
        default_button: CLOSE,
        details: None,
        failure: true,
    }
}

/// The end when the payload is damaged or is not a build (not in the
/// design's table); `details` says what is wrong with it.
pub fn damaged(details: String) -> Page {
    Page {
        kind: PageKind::End,
        title: "This setup is damaged".to_owned(),
        lines: vec!["Nothing was changed. Download the setup again.".to_owned()],
        buttons: vec![button(COPY_DETAILS, "Copy details"), button(CLOSE, "Close")],
        default_button: CLOSE,
        details: Some(details),
        failure: true,
    }
}

/// Every page with sample text, in the order the setup can show them: for
/// the preview and the tests of the words.
pub fn sample_pages(version: &str) -> Vec<Page> {
    let program_dir = Path::new(r"C:\Program Files\GPUTuner2");
    let data_dir = Path::new(r"C:\ProgramData\GPUTuner2");
    let details = question_details(program_dir, Some(data_dir));
    let output = "(Sample) This is where install's own output is shown, word for word.".to_owned();
    vec![
        question(version, false, details.clone()),
        question(version, true, details),
        working(),
        done(output.clone(), true),
        done(output.clone(), false),
        failed(output),
        no_rights(),
        already_running(),
        nothing_to_install(version),
        damaged("(Sample) What is wrong with the payload.".to_owned()),
    ]
}
