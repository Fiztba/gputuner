//! `gputuner-setup`, shipped as `GPUTuner-Setup.exe`: the program a person
//! clicks to install GPUTuner. A Windows program without a console; its
//! manifest (manifests/setup.manifest, embedded by build.rs) asks for
//! administrator rights, so Windows' prompt comes before it starts. It
//! raises its rights in no other way.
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
    ExitCode::from(gt_setup::app::run_setup(narrowed, PAYLOAD))
}
