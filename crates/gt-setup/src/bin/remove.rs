//! `gputuner-remove.exe`: the program Windows starts from "Installed apps"
//! ("The remove program's own steps", under "The setup's second slice" in
//! docs/ARCHITECTURE.md). A Windows program without a console; its
//! manifest asks for administrator rights, so Windows' prompt comes before
//! it starts. It raises its rights in no other way.
//!
//! It reads whether a removal would reload the graphics driver
//! (`"<program folder>\gputuner.exe" service uninstall --will-reload`),
//! asks, then starts `"<program folder>\gputuner.exe" service uninstall
//! --at-restart`, with `--reload-driver` when the question said the driver
//! reloads. Uninstall's output is under "More details" when uninstall fails,
//! and on success only with the option `--details` (any other argument is
//! ignored). Exit code 0 when uninstall's was
//! 0, 1 when it failed or nothing was installed, 2 when the person
//! cancelled.

#![windows_subsystem = "windows"]

use std::process::ExitCode;

fn main() -> ExitCode {
    // Before anything else: every library loaded from here on comes from
    // the system folder. It can be copied to and started from anywhere.
    let narrowed = gt_setup::loader::narrow_library_search();
    // The one option: `--details`, for testing; anything else is ignored.
    let details = gt_setup::app::details_option(std::env::args_os().skip(1));
    ExitCode::from(gt_setup::app::run_remove(narrowed, details))
}
