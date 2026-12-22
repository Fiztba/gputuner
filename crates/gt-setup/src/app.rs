//! What the three dialog programs do, wired to the real machine: the
//! setup's run, the remove program's run, and the preview's check of the
//! two libraries loaded at run time.
//! Their `main` functions narrow the library search first and then call
//! these.

use gt_platform::secure_dir::Trust;

use crate::codec::{self, Cabinet, Decompress, Resolved, Unavailable};
use crate::dialog::{self, DialogFunction, TaskDialogUi};
use crate::loader::{DECOMPRESSION_LIBRARY, DIALOG_LIBRARY};
use crate::real::{RealClock, RealMachine};
use crate::removal::{self, Removal, RemoveExit};
use crate::steps::{self, Exit, Setup};
use crate::words;

/// The setup's version: this crate's.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The one option the setup and the remove program take.
pub const DETAILS_OPTION: &str = "--details";

/// Whether `--details` is among the program's arguments (without the
/// program's own name): it puts install's or uninstall's output back under
/// "More details" on the pages that report success. Every other argument
/// has no meaning and is ignored, wherever `--details` stands among them.
/// Compared exactly, as written. Pure.
pub fn details_option<I, A>(args: I) -> bool
where
    I: IntoIterator<Item = A>,
    A: AsRef<std::ffi::OsStr>,
{
    args.into_iter().any(|arg| arg.as_ref() == DETAILS_OPTION)
}

/// The setup after step 1's first part: `narrowed` is what narrowing the
/// library search gave, `payload` what the image carries, `details` whether
/// `--details` was given ([`details_option`]). Returns the exit code.
pub fn run_setup(narrowed: Result<(), String>, payload: Option<&[u8]>, details: bool) -> u8 {
    if let Err(why) = narrowed {
        // No library is loaded with an unnarrowed search: the message box
        // comes from user32.dll, which the import table names already.
        dialog::show_message(&words::failed(format!(
            "The search for Windows' libraries could not be limited to the system folder \
             ({why}), so the setup loaded nothing more and changed nothing."
        )));
        return Exit::Failed.code();
    }
    let function = DialogFunction::load().ok();
    let cabinet = Cabinet::load();
    let unavailable;
    let codec: &dyn Decompress = match &cabinet {
        Ok(cabinet) => cabinet,
        Err(why) => {
            unavailable = Unavailable(format!("Windows' decompression library: {why}"));
            &unavailable
        }
    };
    let clock = RealClock::default();
    let machine = RealMachine::default();
    let setup = Setup {
        machine: &machine,
        clock: &clock,
        codec,
        trust: Trust::machine(),
        payload,
        version: VERSION,
        install_limit: steps::INSTALL_LIMIT,
        poll: steps::POLL,
        details,
    };
    let mut ui = TaskDialogUi::new(function);
    steps::run(&setup, &mut ui).code()
}

/// The remove program after its first step's narrowing of the library
/// search (`narrowed`), with `details` whether `--details` was given
/// ([`details_option`]). Returns the exit code: 0 removed, 1 failed (or
/// nothing installed), 2 cancelled.
pub fn run_remove(narrowed: Result<(), String>, details: bool) -> u8 {
    if let Err(why) = narrowed {
        // As in the setup: user32.dll is in the import table already.
        dialog::show_message(&words::not_removed(format!(
            "The search for Windows' libraries could not be limited to the system folder \
             ({why}), so the remove program loaded nothing more and changed nothing."
        )));
        return RemoveExit::Failed.code();
    }
    let function = DialogFunction::load().ok();
    let clock = RealClock::default();
    let machine = RealMachine::default();
    let removal = Removal {
        machine: &machine,
        clock: &clock,
        trust: Trust::machine(),
        will_reload_limit: removal::WILL_RELOAD_LIMIT,
        uninstall_limit: removal::UNINSTALL_LIMIT,
        poll: steps::POLL,
        details,
    };
    let mut ui = TaskDialogUi::new(function);
    removal::run(&removal, &mut ui).code()
}

/// The preview without arguments: every page with sample text, each for
/// about two seconds, in one dialog. Installs and changes nothing.
pub fn run_preview(narrowed: Result<(), String>) -> u8 {
    if narrowed.is_err() {
        return 1;
    }
    match DialogFunction::load() {
        Ok(function) => match dialog::preview(function, words::sample_pages(VERSION)) {
            Ok(()) => 0,
            Err(_) => 1,
        },
        Err(_) => 1,
    }
}

/// The preview's `--finish`: the page of the work, the closing of the app's
/// windows that run from `folder` as the setup does it, and the dialog's own
/// end. Installs nothing. 0 when a window was open and all closed, 1 when one
/// stayed, 2 when none was open.
pub fn run_finish(narrowed: Result<(), String>, folder: &std::path::Path) -> u8 {
    let Some(function) = narrowed.ok().and_then(|()| DialogFunction::load().ok()) else {
        return 1;
    };
    let mut ui = TaskDialogUi::new(Some(function));
    steps::Dialog::show_working(&mut ui, &words::working());
    let closed = steps::close_the_app(&RealMachine::default(), &RealClock::default(), steps::POLL, folder);
    steps::Dialog::finish(&mut ui);
    match closed {
        Some(true) => 0,
        Some(false) => 1,
        None => 2,
    }
}

/// The preview's check: shows nothing; loads the dialog's library and the
/// decompression library the setup's way and says, one line per library,
/// which file was loaded and whether each function was found. The second
/// value is whether everything was found.
pub fn check_lines(narrowed: &Result<(), String>) -> (Vec<String>, bool) {
    if let Err(why) = narrowed {
        return (vec![format!("The library search could not be narrowed: {why}")], false);
    }
    let mut lines = Vec::new();
    let mut all = true;
    for (name, resolved) in [
        (DIALOG_LIBRARY, dialog::resolve_dialog()),
        (DECOMPRESSION_LIBRARY, codec::resolve_cabinet()),
    ] {
        all &= resolved.as_ref().is_ok_and(Resolved::all_found);
        lines.push(check_line(name, &resolved));
    }
    (lines, all)
}

/// One line of the check. Pure.
pub fn check_line(name: &str, resolved: &Result<Resolved, String>) -> String {
    match resolved {
        Err(why) => format!("{name}: not loaded: {why}"),
        Ok(resolved) => {
            let path = match &resolved.path {
                Ok(path) => path.display().to_string(),
                Err(why) => format!("(path unknown: {why})"),
            };
            let functions: Vec<String> = resolved
                .functions
                .iter()
                .map(|(function, found)| {
                    format!("{function} {}", if *found { "found" } else { "NOT FOUND" })
                })
                .collect();
            format!("{name}: loaded {path}; {}", functions.join(", "))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::{details_option, DETAILS_OPTION};

    #[test]
    fn details_is_the_one_option_and_nothing_else_means_anything() {
        assert_eq!(DETAILS_OPTION, "--details");
        let none: [&str; 0] = [];
        assert!(!details_option(none));
        assert!(details_option(["--details"]));
        // Anywhere among other arguments, which are ignored.
        assert!(details_option(["x", "--details"]));
        assert!(details_option(["--details", "--silent", "/S"]));
        assert!(details_option(["--details", "--details"]));
        // Nothing else switches it on: not another spelling, case or form.
        for other in ["--Details", "-details", "/details", "--details=1", "details", "--detail", ""] {
            assert!(!details_option([other]), "{other}");
        }
        assert!(!details_option(["--silent", "/S", "C:\\somewhere"]));
    }

    #[test]
    fn arguments_that_are_not_text_are_ignored() {
        use std::os::windows::ffi::OsStringExt;
        // An unpaired surrogate: not valid Unicode, never the option.
        let odd = OsString::from_wide(&[0xD800, 0x2D]);
        assert!(!details_option([odd.clone()]));
        assert!(details_option([odd, OsString::from("--details")]));
    }
}
