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

use std::path::{Path, PathBuf};

use gt_platform::{CLI_EXE_NAME, LICENSE_NAME, NOTICES_NAME, START_MENU_SHORTCUT_NAME, WARNING_PREFIX};

use crate::warnings;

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
    /// Whether it shows Windows' warning sign: a question whose yes has a
    /// cost the person must see before choosing (the removal's question
    /// when the graphics driver reloads).
    pub warning: bool,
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
        warning: false,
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

/// The license line of the question. Microsoft's terms for the parts of .NET
/// that the window carries ask that users agree to them.
pub const LICENSE_LINE: &str = "By continuing, you accept the license terms.";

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
        lines: vec![first.to_owned(), WARRANTY_LINE.to_owned(), LICENSE_LINE.to_owned()],
        buttons: vec![button(PROCEED, verb), button(CANCEL, "Cancel")],
        default_button: PROCEED,
        details: Some(details),
        failure: false,
        warning: false,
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
/// Mode, how to remove it: under Windows' "Installed apps", or by the
/// command line; and what the license terms are and where they lie. Pure.
pub fn question_details(program_dir: &Path, data_dir: Option<&Path>) -> String {
    let cli = program_dir.join(CLI_EXE_NAME);
    format!(
        "Programs: {}\nSettings, profiles and the service log: {}\n\nThe service runs as SYSTEM. It \
         starts with Windows, and also in Safe Mode, where it removes this app's power limit \
         changes.\n\nTo remove GPUTuner, find it under Installed apps in Windows' Settings and \
         choose Uninstall. The settings folder is kept.\nOr run in an administrator terminal:\n\
         PowerShell: & \"{}\" service uninstall\nCommand Prompt: \"{}\" service uninstall\n\n\
         License terms: the GNU General Public License, version 3 or later (gnu.org/licenses), and \
         Microsoft's for the .NET inside the app (dotnet.microsoft.com/dotnet_library_license.htm, \
         learn.microsoft.com/legal/windows-sdk/license). They are put in the programs folder as \
         {LICENSE_NAME} and {NOTICES_NAME}.",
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
        warning: false,
    }
}

/// What was installed, as the end page of a successful install tells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Installed {
    /// A build without the window: the service and the command line, and
    /// no Start menu shortcut.
    WithoutWindow,
    /// The window, and the setup found the Start menu's shortcut there.
    WithShortcut,
    /// The window, but the setup did not find the shortcut there; `missing`
    /// is the setup's own sentence that says so, for the details when
    /// install gave no warning.
    WithoutShortcut {
        /// The setup's sentence that the shortcut is not there, naming it.
        missing: String,
    },
}

/// The line a page that reports success gains when install or uninstall
/// gave warnings ("Quiet success" in docs/ARCHITECTURE.md).
pub const WARNINGS_LINE: &str = "Something did not go as intended. The details say what.";

/// The line of the end page when the Start menu's shortcut is not there.
const NO_SHORTCUT_LINE: &str = "No Start menu entry could be made. The details say why.";

/// `text` as details, or none when it holds nothing to read: details are
/// never shown empty.
fn some_text(text: String) -> Option<String> {
    (!text.trim().is_empty()).then_some(text)
}

/// The details of a page that reports success: with `show_details` (the
/// option `--details`) the whole `log`, otherwise `reasons`; whichever is
/// chosen, never empty.
fn success_details(log: String, reasons: String, show_details: bool) -> Option<String> {
    if show_details {
        some_text(log).or_else(|| some_text(reasons))
    } else {
        some_text(reasons)
    }
}

/// Puts Copy details first among the buttons of a page that reports
/// success, when its details say what did not go as intended: they are
/// what a person sends when asking for help.
fn with_copy(mut page: Page, copy: bool) -> Page {
    if copy && page.details.is_some() {
        page.buttons.insert(0, button(COPY_DETAILS, "Copy details"));
    }
    page
}

/// The end when install succeeded; `log` is install's own output and the
/// setup's notes, `warnings` the warnings in install's output
/// ([`crate::warnings::warnings`]). A page that reports success has no
/// "More details" (owner, 2026-12-08) unless something did not go as
/// intended: with warnings it gains [`WARNINGS_LINE`] and the details hold
/// the warnings alone, with Copy details. A missing Start menu shortcut is
/// said in place of the Start menu's line, and its details are the
/// warnings, or the setup's own sentence when there are none; that line
/// stands for the warnings too. With `show_details` (the option
/// `--details`) the details are the whole `log`. With the window the page
/// offers Open GPUTuner (the default) beside Close; without it the line
/// says what is installed, and Close is the only button. With `reopens` (the
/// app was open before, and the setup opens it again once this page is
/// closed) there is nothing to offer, and Close is the only button too.
pub fn done(
    log: String,
    warnings: &[String],
    installed: Installed,
    show_details: bool,
    reopens: bool,
) -> Page {
    let warned = !warnings.is_empty();
    let (line, window, missing) = match installed {
        Installed::WithoutWindow => {
            ("The service and the command line are installed.", false, None)
        }
        Installed::WithShortcut => ("It is also in the Start menu.", true, None),
        Installed::WithoutShortcut { missing } => (NO_SHORTCUT_LINE, true, Some(missing)),
    };
    let mut lines = vec![line];
    // The missing shortcut's line already sends the person to the details,
    // which hold every warning: one line says it.
    if warned && missing.is_none() {
        lines.push(WARNINGS_LINE);
    }
    let copy = warned || missing.is_some();
    // The setup's own sentence comes first: the line promises that the
    // details say why no entry could be made, and the warnings may all be
    // about something else (review, 2026-12-08).
    let reasons = match missing {
        Some(missing) if !warned => missing,
        Some(missing) => format!("{missing}\n\n{}", warnings::text(warnings)),
        None => warnings::text(warnings),
    };
    let details = success_details(log, reasons, show_details);
    let mut page = end("GPUTuner is installed", &lines, details, false);
    if window && !reopens {
        page.buttons = vec![button(OPEN, "Open GPUTuner"), button(CLOSE, "Close")];
        page.default_button = OPEN;
    }
    with_copy(page, copy)
}

/// The end after Open GPUTuner was clicked and the desktop's shell could
/// not open the window; the details are `reason`, then the warnings in
/// install's output (`warnings`) when there are any, or, with `--details`,
/// the reason and then install's whole output (`log`), which holds them.
pub fn not_opened(reason: String, warnings: &[String], log: Option<&str>) -> Page {
    let after = match log {
        Some(log) => log.to_owned(),
        None => warnings::text(warnings),
    };
    let details = if after.trim().is_empty() { reason } else { format!("{reason}\n\n{after}") };
    let page = end(
        "GPUTuner is installed",
        &["It could not be opened from here. Open it from the Start menu."],
        Some(details),
        false,
    );
    with_copy(page, !warnings.is_empty())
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

/// The line the removal's question gains when a yes reloads the graphics
/// driver ("The removal reloads the graphics driver" in
/// docs/ARCHITECTURE.md).
pub const RELOAD_LINE: &str =
    "The graphics driver reloads: the screen may go black for a few seconds, and a running game \
     may close.";

/// The remove program's question. Remove is the default button: the person
/// has just asked Windows for the removal and answered its prompt. With
/// `reloads` (a yes now reloads the graphics driver) the page gains
/// [`RELOAD_LINE`] and the warning sign, since a reload is confirmed by the
/// person; Remove stays the default.
pub fn remove_question(details: String, reloads: bool) -> Page {
    let mut lines = vec![
        "Removes the GPUTuner app and its service.".to_owned(),
        "Your settings and profiles are kept.".to_owned(),
    ];
    if reloads {
        lines.push(RELOAD_LINE.to_owned());
    }
    Page {
        kind: PageKind::Question,
        window_title: REMOVE_WINDOW_TITLE,
        title: "Remove GPUTuner?".to_owned(),
        lines,
        buttons: vec![button(PROCEED, "Remove"), button(CANCEL, "Cancel")],
        default_button: PROCEED,
        details: Some(details),
        failure: false,
        warning: reloads,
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

/// Before the question, while the remove program reads what the removal
/// would come to: a moving bar and one disabled Close button.
pub fn preparing() -> Page {
    let mut page = removing();
    page.title = "Preparing to remove GPUTuner".to_owned();
    page
}

/// While the removal works: a moving bar and one disabled Close button, as
/// the setup's.
pub fn removing() -> Page {
    let mut page = working();
    page.window_title = REMOVE_WINDOW_TITLE;
    page.title = "Removing GPUTuner".to_owned();
    page
}

/// The line of "GPUTuner is removed" while the graphics driver may still
/// hold the app's values, or whether it does cannot be told.
pub const RESTART_LINE: &str = "Restart Windows to finish.";

/// The line of "GPUTuner is removed" when the graphics driver holds nothing
/// of the app's: what is left for the restart is the files in use alone.
pub const LAST_FILES_LINE: &str = "Its last files are deleted when Windows next restarts.";

/// The end when uninstall succeeded; `log` is uninstall's own output and
/// the remove program's notes, `warnings` the warnings in uninstall's
/// output ([`crate::warnings::warnings`]). A page that reports success has
/// no "More details" unless something did not go as intended: with
/// warnings it gains [`WARNINGS_LINE`] and the details hold the warnings
/// alone, with Copy details. With `show_details` (the option `--details`)
/// the details are the whole `log`. With `driver_clear` (the graphics
/// driver holds nothing of the app's any more) and no warning, only files
/// in use are left for the restart, and the line says so in place of
/// [`RESTART_LINE`]; with a warning it never does, since the warning may
/// be that a file could not be registered for the restart.
pub fn removed(log: String, warnings: &[String], show_details: bool, driver_clear: bool) -> Page {
    let warned = !warnings.is_empty();
    let mut lines = vec![if driver_clear && !warned { LAST_FILES_LINE } else { RESTART_LINE }];
    if warned {
        lines.push(WARNINGS_LINE);
    }
    let details = success_details(log, warnings::text(warnings), show_details);
    removal(with_copy(end("GPUTuner is removed", &lines, details, false), warned))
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

/// The end when the service is still registered and no installed program
/// that could remove it is left; `looked` says where the remove program
/// looked.
pub fn files_missing(looked: String) -> Page {
    removal(end(
        "GPUTuner was not removed",
        &["Some of its files are missing. Install GPUTuner again, then remove it."],
        Some(format!("{looked} Its service is still registered with Windows. Nothing was changed.")),
        true,
    ))
}

/// The end when no installed program that has uninstall is there, and no
/// service either; `looked` says where the remove program looked, and the
/// details add [`NOT_INSTALLED_NOTE`].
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

/// The setup's own sentence that the Start menu's shortcut is not there
/// after install, naming it: `shortcut` is its path, or why the Start
/// menu's folder for all users could not be located. Pure.
pub fn shortcut_not_there(shortcut: Result<PathBuf, String>) -> String {
    match shortcut {
        Ok(path) => {
            format!("The Start menu shortcut {} is not there after install.", path.display())
        }
        Err(why) => format!(
            "The Start menu shortcut {START_MENU_SHORTCUT_NAME} is not there after install: the \
             Start menu's folder for all users could not be located ({why})."
        ),
    }
}

/// Every page with sample text, in the order the setup and then the remove
/// program can show them, each success page without and with `--details`
/// and with warnings: for the preview and the tests of the words.
pub fn sample_pages(version: &str) -> Vec<Page> {
    let program_dir = Path::new(r"C:\Program Files\GPUTuner2");
    let data_dir = Path::new(r"C:\ProgramData\GPUTuner2");
    let shortcut = Path::new(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs")
        .join(START_MENU_SHORTCUT_NAME);
    let details = question_details(program_dir, Some(data_dir));
    let output = "(Sample) This is where install's own output is shown, word for word.".to_owned();
    let removal_output =
        "(Sample) This is where uninstall's own output is shown, word for word.".to_owned();
    let reason = "(Sample) Why the desktop's shell could not open it.";
    // Captured output with warnings among the progress, taken apart as the
    // setup and the remove program take it apart.
    let warned_install = format!(
        "Installing GPUTuner {version} into {programs}.\n\
         The service is registered and running.\n\
         {WARNING_PREFIX}The entry under Installed apps could not be written: Access is denied. \
         (os error 5)\n  GPUTuner works without it; installing again writes it.\n\
         {WARNING_PREFIX}The staging folder {programs}-staged.1796708451072 could not be \
         removed: The process cannot access the file because it is being used by another \
         process. (os error 32)\nThe Start menu shortcut is written.\n",
        programs = program_dir.display()
    );
    let no_shortcut_install = format!(
        "Installing GPUTuner {version} into {programs}.\n\
         The service is registered and running.\n\
         {WARNING_PREFIX}The Start menu shortcut {link} could not be written: Access is denied. \
         (os error 5)\n",
        programs = program_dir.display(),
        link = shortcut.display()
    );
    let warned_removal = format!(
        "The service is stopped and deleted.\n\
         {WARNING_PREFIX}The Start menu shortcut {link} could not be removed: The process \
         cannot access the file because it is being used by another process. (os error 32)\n\
         {WARNING_PREFIX}The entry under Installed apps could not be removed: Access is denied. \
         (os error 5)\n  Windows offers to take it off the list when you choose Uninstall there.\n\
         The files in use are removed when Windows restarts.\n",
        link = shortcut.display()
    );
    let install_warnings = warnings::warnings(&warned_install);
    let without_shortcut = || Installed::WithoutShortcut {
        missing: shortcut_not_there(Ok(shortcut.clone())),
    };
    vec![
        question(version, false, details.clone()),
        question(version, true, details),
        working(),
        done(output.clone(), &[], Installed::WithShortcut, false, false),
        done(output.clone(), &[], Installed::WithShortcut, true, false),
        done(warned_install.clone(), &install_warnings, Installed::WithShortcut, false, false),
        // The shortcut missing: install said why; install said nothing; and
        // install gave other warnings too.
        done(
            no_shortcut_install.clone(),
            &warnings::warnings(&no_shortcut_install),
            without_shortcut(),
            false,
            false,
        ),
        done(output.clone(), &[], without_shortcut(), false, false),
        done(warned_install.clone(), &install_warnings, without_shortcut(), false, false),
        not_opened(reason.to_owned(), &[], None),
        not_opened(reason.to_owned(), &[], Some(&output)),
        not_opened(reason.to_owned(), &install_warnings, None),
        done(output.clone(), &[], Installed::WithoutWindow, false, false),
        done(output.clone(), &[], Installed::WithoutWindow, true, false),
        done(warned_install, &install_warnings, Installed::WithoutWindow, false, false),
        failed(output),
        no_rights(),
        already_running(),
        nothing_to_install(version),
        damaged("(Sample) What is wrong with the payload.".to_owned()),
        preparing(),
        remove_question(remove_question_details(program_dir, Some(data_dir)), false),
        remove_question(remove_question_details(program_dir, Some(data_dir)), true),
        removing(),
        removed(removal_output.clone(), &[], false, false),
        removed(removal_output.clone(), &[], true, false),
        removed(warned_removal.clone(), &warnings::warnings(&warned_removal), false, false),
        // The graphics driver holds nothing and nothing was warned of.
        removed(removal_output.clone(), &[], false, true),
        not_removed(removal_output),
        not_installed(format!(
            "(Sample) There is no {} in {}.",
            CLI_EXE_NAME,
            program_dir.display()
        )),
        files_missing(format!(
            "(Sample) There is no {} in {}.",
            CLI_EXE_NAME,
            program_dir.display()
        )),
        remove_no_rights(),
        remove_already_running(),
    ]
}
