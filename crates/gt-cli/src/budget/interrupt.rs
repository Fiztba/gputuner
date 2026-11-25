//! Ctrl+C while a calibration is watched: the console's Ctrl+C and
//! Ctrl+Break only set a flag, so that the watch can send
//! `cancel_calibration` before the command ends. Every other console signal
//! (the window closed, a log-off, a shutdown) is left to Windows' default,
//! which ends the process; the service ends a calibration by itself when its
//! time is up.

use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::System::Console::{SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_C_EVENT};

/// Set by Ctrl+C or Ctrl+Break while the handler is installed.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// The console control handler: Ctrl+C and Ctrl+Break are taken and only
/// set [`INTERRUPTED`]; anything else is passed on.
unsafe extern "system" fn on_console_control(kind: u32) -> windows::core::BOOL {
    match kind {
        CTRL_C_EVENT | CTRL_BREAK_EVENT => {
            INTERRUPTED.store(true, Ordering::SeqCst);
            true.into()
        }
        _ => false.into(),
    }
}

/// Ctrl+C taken for as long as this lives; dropped, Ctrl+C ends the process
/// again as before.
pub(crate) struct CtrlC {
    /// Whether the handler was installed, so that it is removed on drop.
    installed: bool,
}

impl CtrlC {
    /// Installs the handler. When Windows refuses, Ctrl+C ends the process
    /// as it always does, and the calibration ends by itself at its time;
    /// `note` says so.
    // Tests never take the console's Ctrl+C over.
    #[cfg_attr(test, allow(dead_code))]
    pub(crate) fn take(note: impl FnOnce(&str)) -> Self {
        INTERRUPTED.store(false, Ordering::SeqCst);
        // SAFETY: the handler is a plain function for the process's whole
        // life; it only stores to an atomic, which is safe from the thread
        // Windows calls it on.
        let installed = unsafe { SetConsoleCtrlHandler(Some(on_console_control), true) }.is_ok();
        if !installed {
            note(
                "Ctrl+C could not be taken over: it ends this command without cancelling the \
                 calibration, which then ends by itself ('gputuner budget cancel' cancels it)",
            );
        }
        Self { installed }
    }

    /// Whether Ctrl+C or Ctrl+Break was pressed since [`CtrlC::take`].
    pub(crate) fn pressed(&self) -> bool {
        INTERRUPTED.load(Ordering::SeqCst)
    }
}

impl Drop for CtrlC {
    fn drop(&mut self) {
        if self.installed {
            // SAFETY: removes the handler this value installed; the function
            // stays valid either way.
            let _ = unsafe { SetConsoleCtrlHandler(Some(on_console_control), false) };
        }
    }
}
