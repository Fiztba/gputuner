//! `gputuner-setup`, shipped as `GPUTuner-Setup.exe`: the program a person
//! clicks to install GPUTuner. A Windows program without a console; its
//! manifest (manifests/setup.manifest, embedded by build.rs) asks for
//! administrator rights, so Windows' prompt comes before it starts. It
//! raises its rights in no other way. Its one option, `--details`, puts
//! install's output under "More details" on the page that reports success
//! too; any other argument is ignored.
//!
//! The payload is compiled in with the feature `payload`, from the file
//! named at build time by `GPUTUNER_SETUP_PAYLOAD` (an absolute path, made
//! by `gputuner-pack`). It is never read from this program's own file.

#![windows_subsystem = "windows"]

use std::process::ExitCode;

#[cfg(feature = "payload")]
const PAYLOAD: Option<&[u8]> = Some(include_bytes!(env!("GPUTUNER_SETUP_PAYLOAD")));

#[cfg(not(feature = "payload"))]
const PAYLOAD: Option<&[u8]> = None;

fn main() -> ExitCode {
    // Step 1, before anything else: every library loaded from here on comes
    // from the system folder.
    let narrowed = gt_setup::loader::narrow_library_search();
    // The one option: `--details`, for testing; anything else is ignored.
    let details = gt_setup::app::details_option(std::env::args_os().skip(1));
    ExitCode::from(gt_setup::app::run_setup(narrowed, PAYLOAD, details))
}
