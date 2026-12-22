//! `gputuner-setup-preview`: the setup's dialog with sample text, for the
//! lead to see that the dialog's library loads, which no test can. Its
//! manifest (manifests/preview.manifest) does not ask for rights. It
//! installs nothing and changes nothing.
//!
//! - No argument: shows each page of the setup's and the remove program's
//!   dialogs with sample text (the Done page with Open GPUTuner and Close,
//!   the page that says it could not be opened, the success pages with
//!   warnings, the removal's pages among them) and moves on, or closes, by
//!   itself after about two seconds.
//! - `--check --out <path>`: shows nothing. Narrows the library search,
//!   loads the dialog's library and the decompression library the setup's
//!   way, resolves the functions, and writes one line per library to
//!   `<path>`: which file was loaded and whether each function was found.
//!   Exit code 0 only when all were found, 1 otherwise, 3 for arguments it
//!   does not take (it has no console to say so).
//! - `--finish <folder>`: what the setup does with an app that is open, without
//!   an install: shows the page of the work, asks the app's windows that run
//!   from `<folder>` to close, waits for them, and ends the dialog by itself.
//!   Exit code 0 when a window was open and all closed, 1 when one stayed, 2
//!   when none was open.

#![windows_subsystem = "windows"]

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let narrowed = gt_setup::loader::narrow_library_search();
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if args.is_empty() {
        return ExitCode::from(gt_setup::app::run_preview(narrowed));
    }
    if let [finish, folder] = args.as_slice() {
        if finish == "--finish" {
            return ExitCode::from(gt_setup::app::run_finish(narrowed, &PathBuf::from(folder)));
        }
    }
    let out = match args.as_slice() {
        [check, flag, path] if check == "--check" && flag == "--out" => PathBuf::from(path),
        [flag, path, check] if check == "--check" && flag == "--out" => PathBuf::from(path),
        _ => return ExitCode::from(3),
    };
    let (lines, all_found) = gt_setup::app::check_lines(&narrowed);
    let mut text = lines.join("\r\n");
    text.push_str("\r\n");
    if std::fs::write(&out, text).is_err() {
        return ExitCode::from(1);
    }
    ExitCode::from(if all_found { 0 } else { 1 })
}
