//! What the two dialog programs do, wired to the real machine: the setup's
//! run, and the preview's check of the two libraries loaded at run time.
//! Their `main` functions narrow the library search first and then call
//! these.

use gt_platform::secure_dir::Trust;

use crate::codec::{self, Cabinet, Decompress, Resolved, Unavailable};
use crate::dialog::{self, DialogFunction, TaskDialogUi};
use crate::loader::{DECOMPRESSION_LIBRARY, DIALOG_LIBRARY};
use crate::real::{RealClock, RealMachine};
use crate::steps::{self, Exit, Setup};
use crate::words;

/// The setup's version: this crate's.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The setup after step 1's first part: `narrowed` is what narrowing the
/// library search gave, `payload` what the image carries. Returns the exit
/// code.
pub fn run_setup(narrowed: Result<(), String>, payload: Option<&[u8]>) -> u8 {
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
    };
    let mut ui = TaskDialogUi::new(function);
    steps::run(&setup, &mut ui).code()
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
