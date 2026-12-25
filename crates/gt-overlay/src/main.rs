//! `gputuner-overlay.exe`, the app's program in the background: the frame
//! rate and the GPU's readings in a window over a game, and the icon in the
//! notification area with the profiles' shortcuts ("Milestone 5: the
//! overlay" and "The tray icon and profile shortcuts" in
//! `docs/ARCHITECTURE.md`).
//!
//! It runs in the user's session with the user's rights. All it can change
//! is which kept profile is applied. It puts nothing into a game, reads
//! nothing of a game's memory, and opens no graphics device. It takes no
//! arguments: what it does is in the user's files (`settings`), and with
//! both parts switched off there, or without the files, it ends at once.
#![windows_subsystem = "windows"]

mod draw;
mod follow;
mod icon;
mod keys;
mod link;
mod menu;
mod note;
mod open;
mod overlay;
mod own;
mod program;
mod settings;
mod switch;
mod tray;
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

/// How long a new program waits for the one before it to end, in
/// milliseconds: long enough for one that has just been switched off.
const BEFORE_MS: u32 = 3_000;

/// Whether this is the only one in the user's session. The handle is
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
    let facts = gt_platform::token::current_process_token_facts().ok();
    // The window starts this program with the user's ordinary rights. One
    // that has more all the same writes nothing where the user's other
    // programs can; what cannot be told counts as more.
    let raised = gt_platform::elevation::is_raised().unwrap_or(true);
    // The service's own rule for who may apply a profile.
    let may_tune = facts.is_some_and(|facts| facts.in_administrators_group);
    let mut files = settings::Files::new(folder, !raised);
    let choices = files.changed().unwrap_or_default();
    let tray = files.tray_changed().unwrap_or_default();
    if !choices.enabled && !tray.enabled {
        return Ok(());
    }
    window::run(|home| {
        let worker = worker::Worker::start(link::Link::open);
        let shown = window::Window::new(w!("GPUTuner overlay"))?;
        let overlay = overlay::Overlay::new(choices, files.state(), shown, worker);
        let switcher = {
            use link::Link;
            switch::Switcher::start(Link::open, Link::open_to_change, home.teller())
        };
        let note = note::Note::new(window::Window::new(w!("GPUTuner"))?);
        let parts = program::Parts { files, overlay, tray, switcher, note, own, may_tune };
        Ok(Box::new(program::Program::new(parts)))
    })
    .map_err(|error| error.to_string())
}

fn main() -> ExitCode {
    if alone().is_none() {
        return ExitCode::SUCCESS;
    }
    // There is nobody to tell: the window sees that nothing runs.
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}
