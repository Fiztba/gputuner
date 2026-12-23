//! `gputuner-overlay.exe`: the frame rate and the GPU's readings, in a
//! window over a game ("Milestone 5: the overlay" in
//! `docs/ARCHITECTURE.md`).
//!
//! It runs in the user's session with the user's rights and only reads. It
//! puts nothing into a game, reads nothing of a game's memory, and opens no
//! graphics device. It takes no arguments: what it does is in the user's
//! file (`settings`), and with the overlay switched off there, or without
//! that file, it ends at once.
#![windows_subsystem = "windows"]

mod draw;
mod follow;
mod link;
mod overlay;
mod own;
mod settings;
mod view;
mod when;
mod window;
mod worker;

use std::process::ExitCode;

use windows::core::w;
use windows::Win32::Foundation::{HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

/// How long a new overlay waits for the one before it to end, in
/// milliseconds: long enough for one that has just been switched off.
const BEFORE_MS: u32 = 3_000;

/// Whether this is the only overlay of the user's session. The handle is
/// left open for as long as the program lives.
fn alone() -> Option<HANDLE> {
    // SAFETY: the name is a constant; the handle is this program's own.
    unsafe {
        let one = CreateMutexW(None, false, w!("Local\\GPUTuner2.Overlay")).ok()?;
        let waited = WaitForSingleObject(one, BEFORE_MS);
        (waited == WAIT_OBJECT_0 || waited == WAIT_ABANDONED).then_some(one)
    }
}

/// Tells Windows that places and sizes here are in the screen's own pixels.
fn see_every_pixel() {
    // SAFETY: a plain call, before any window is made. On failure Windows
    // scales the picture, which is less sharp.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

fn run() -> Result<(), String> {
    see_every_pixel();
    let own = own::Own::of_this_program();
    let folder = gt_platform::dirs::user_data_dir().map_err(|error| error.to_string())?;
    // Out of the program folder, which an uninstall could not remove while
    // this program worked in it.
    let _ = std::env::set_current_dir(&folder);
    // What cannot be told counts as an administrator's.
    let elevated = gt_platform::token::current_process_token_facts()
        .map_or(true, |facts| facts.is_elevated);
    let files = settings::Files::new(folder, !elevated);
    let painter = draw::Painter::new().map_err(|error| error.to_string())?;
    let worker = worker::Worker::start(link::Link::open);
    let Some(overlay) = overlay::Overlay::new(files, painter, worker, own) else { return Ok(()) };
    window::run(Box::new(overlay)).map_err(|error| error.to_string())
}

fn main() -> ExitCode {
    if alone().is_none() {
        return ExitCode::SUCCESS;
    }
    // There is nobody to tell: the window sees that no overlay runs.
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}
