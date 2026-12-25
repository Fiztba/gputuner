//! Opens the app's window: brings the one that is open to the front, or
//! starts it.
//!
//! References (Microsoft Learn): `OpenEventW`, `SetEvent`,
//! `AllowSetForegroundWindow`.

use std::path::PathBuf;
use std::process::Command;

use gt_platform::{front, WINDOW_EXE_NAME};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};

/// The events an open window waits for (`SingleWindow.cs`): the one that
/// runs as administrator, then the ordinary one.
const OPEN: [PCWSTR; 2] = [w!("Local\\GPUTuner2.Window.Administrator"), w!("Local\\GPUTuner2.Window")];

/// The window's program, beside this one.
fn program() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.with_file_name(WINDOW_EXE_NAME))
}

/// Asks an open window to come to the front; false when none is open.
fn bring() -> bool {
    OPEN.into_iter().any(|name| {
        // SAFETY: the name is a constant; the handle is closed here.
        unsafe {
            let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, name) else { return false };
            let asked = SetEvent(event).is_ok();
            let _ = CloseHandle(event);
            asked
        }
    })
}

/// Shows the window. A failure leaves everything as it was.
pub fn window() {
    // SAFETY: a plain call. The user has just touched the icon, so this
    // program may pass on the right to come to the front.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    if !bring() {
        let _ = program().map(|program| Command::new(program).spawn());
    }
}

/// Whether the window is what the user has in front.
pub fn is_in_front() -> bool {
    let name = front::front().and_then(|front| front::program_of(front.pid));
    name.and_then(|path| Some(path.file_name()?.eq_ignore_ascii_case(WINDOW_EXE_NAME))).unwrap_or(false)
}
