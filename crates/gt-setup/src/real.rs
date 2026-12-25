//! The real machine for the setup's and the remove program's steps: the
//! token, the program folder's path, the lock that keeps a second setup (or
//! a removal) out, random digits, the started install or uninstall and its
//! environment, the closing of the app's open windows
//! ([`crate::open_windows`]), the opening of the window through the
//! desktop's shell ([`crate::launch`]), the clock. Built in one place and used only by
//! `gputuner-setup` and `gputuner-remove`; the tests use fakes.
//!
//! References (Microsoft Learn):
//! - `GetSystemWindowsDirectoryW`: the Windows folder, which does not
//!   depend on the caller's environment.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-getsystemwindowsdirectoryw>
//! - `CreateMutexW`: with a name that exists already the call opens that
//!   mutex and `GetLastError` gives `ERROR_ALREADY_EXISTS`; the mutex is
//!   released when its last handle closes, at the latest when the process
//!   ends.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/synchapi/nf-synchapi-createmutexw>
//! - The `Global\` namespace: one name for every session; creating an
//!   object there from a session other than 0 needs `SeCreateGlobalPrivilege`,
//!   which administrators have and ordinary users do not.
//!   <https://learn.microsoft.com/en-us/windows/win32/termserv/kernel-object-namespaces>

use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gt_platform::{dirs, secure_dir, token, START_MENU_SHORTCUT_NAME};
use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
use windows::Win32::System::Threading::CreateMutexW;

use crate::open_windows::OpenWindows;
use crate::removal::RemoveMachine;
use crate::steps::{Clock, Machine, Open, Running, SetupLock};
use crate::{launch, process};

/// The name of the mutex a running setup holds, in the `Global\`
/// namespace, so that a setup in another session is seen too.
pub const SETUP_MUTEX_NAME: &str = r"Global\GPUTuner2.Setup";

/// The real machine.
#[derive(Default)]
pub struct RealMachine {
    /// The setup's mutex once taken; held until the process ends.
    mutex: Cell<Option<isize>>,
    /// The app's programs that were asked to close.
    open: RefCell<OpenWindows>,
}

/// The Windows folder (`C:\Windows`), from `GetSystemWindowsDirectoryW`,
/// which does not read the environment.
pub fn windows_directory() -> Result<String, String> {
    let mut buffer = vec![0u16; 512];
    for _ in 0..2 {
        // SAFETY: the slice is writable for its whole length, which is
        // what the binding passes as the buffer size.
        let len = unsafe { GetSystemWindowsDirectoryW(Some(&mut buffer)) } as usize;
        if len == 0 {
            return Err("GetSystemWindowsDirectoryW failed".to_owned());
        }
        if len < buffer.len() {
            return Ok(String::from_utf16_lossy(&buffer[..len]));
        }
        // Too small: `len` is the size needed, with the terminating NUL.
        buffer = vec![0u16; len + 1];
    }
    Err("GetSystemWindowsDirectoryW gave no path".to_owned())
}

/// The whole environment the started install gets, built from the Windows
/// folder `windows` (`X:\...`) alone and from nothing in this process's
/// environment: `SystemRoot`, `windir`, `SystemDrive`, `PATH`,
/// `ProgramData`, `ALLUSERSPROFILE`, `TEMP`, `TMP` and `ComSpec`. Pure.
pub fn install_environment(windows: &str) -> Result<Vec<(String, String)>, String> {
    let windows = windows.trim_end_matches('\\');
    let bytes = windows.as_bytes();
    let drive_path = bytes.len() > 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes[2] == b'\\'
        && !windows.contains(['/', ';', '"', '%']);
    if !drive_path {
        return Err(format!("Windows gave '{windows}' as its folder, which is not a plain path on a drive"));
    }
    let drive = &windows[..2];
    let pair = |name: &str, value: String| (name.to_owned(), value);
    Ok(vec![
        pair("SystemRoot", windows.to_owned()),
        pair("windir", windows.to_owned()),
        pair("SystemDrive", drive.to_owned()),
        pair("PATH", format!(r"{windows}\System32;{windows}")),
        pair("ProgramData", format!(r"{drive}\ProgramData")),
        pair("ALLUSERSPROFILE", format!(r"{drive}\ProgramData")),
        pair("TEMP", format!(r"{windows}\Temp")),
        pair("TMP", format!(r"{windows}\Temp")),
        pair("ComSpec", format!(r"{windows}\System32\cmd.exe")),
    ])
}

impl Machine for RealMachine {
    fn has_administrator_rights(&self) -> bool {
        // As install checks them (gt-cli's `Env::has_administrator_rights`):
        // a token that cannot be read counts as no rights.
        token::current_process_token_facts().is_ok_and(|facts| {
            facts.is_system || (facts.is_elevated && facts.administrators_enabled)
        })
    }

    fn take_setup_lock(&self) -> Result<SetupLock, String> {
        if self.mutex.get().is_some() {
            return Ok(SetupLock::Taken);
        }
        let name = HSTRING::from(SETUP_MUTEX_NAME);
        // SAFETY: default security, not owned initially, and a
        // NUL-terminated name that outlives the call.
        let handle = unsafe { CreateMutexW(None, false, &name) }
            .map_err(|e| format!("CreateMutexW failed with code {:#010x}", e.code().0))?;
        // SAFETY: reads this thread's last-error value, which CreateMutexW
        // has just set.
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            // SAFETY: the handle was just returned and is closed once.
            let _ = unsafe { CloseHandle(handle) };
            return Ok(SetupLock::HeldByAnother);
        }
        // Kept open until the process ends; Windows closes it then.
        self.mutex.set(Some(handle.0 as isize));
        Ok(SetupLock::Taken)
    }

    fn program_dir(&self) -> Result<PathBuf, String> {
        dirs::program_dir().map_err(|e| e.to_string())
    }

    fn data_dir(&self) -> Result<PathBuf, String> {
        dirs::machine_data_dir().map_err(|e| e.to_string())
    }

    fn random_digits(&self) -> String {
        secure_dir::random_suffix()
    }

    fn ask_windows_to_close(&self, program_dir: &Path) -> Open {
        self.open.borrow_mut().ask_to_close(program_dir)
    }

    fn start_install(&self, cli: &Path) -> Result<Box<dyn Running>, String> {
        let dir = cli.parent().ok_or_else(|| format!("{} has no folder", cli.display()))?;
        let env = install_environment(&windows_directory()?)?;
        let args = [OsStr::new("service"), OsStr::new("install")];
        Ok(Box::new(process::start(cli, &args, dir, &env)?))
    }

    fn open_window(&self, window: &Path) -> Result<(), String> {
        let dir = window.parent().ok_or_else(|| format!("{} has no folder", window.display()))?;
        launch::shell_execute(window, "", dir, launch::SHOW_NORMAL)
    }

    fn start_menu_shortcut_exists(&self) -> bool {
        // Only looked at: the entry itself, not followed, and a plain file.
        dirs::common_start_menu_programs()
            .map(|dir| dir.join(START_MENU_SHORTCUT_NAME))
            .is_ok_and(|link| std::fs::symlink_metadata(link).is_ok_and(|meta| meta.is_file()))
    }

    fn start_menu_shortcut_path(&self) -> Result<PathBuf, String> {
        // Only the path is worked out; nothing is looked at or changed.
        dirs::common_start_menu_programs()
            .map(|dir| dir.join(START_MENU_SHORTCUT_NAME))
            .map_err(|e| e.to_string())
    }
}

impl RemoveMachine for RealMachine {
    fn has_administrator_rights(&self) -> bool {
        Machine::has_administrator_rights(self)
    }

    fn take_setup_lock(&self) -> Result<SetupLock, String> {
        Machine::take_setup_lock(self)
    }

    fn program_dir(&self) -> Result<PathBuf, String> {
        Machine::program_dir(self)
    }

    fn data_dir(&self) -> Result<PathBuf, String> {
        Machine::data_dir(self)
    }

    fn service_registered(&self) -> bool {
        // Only read; what cannot be read counts as registered.
        let service = gt_svcctl::Scm::new(gt_platform::SERVICE_NAME);
        !matches!(gt_svcctl::ServiceControl::status(&service), Ok(None))
    }

    fn start_cli(&self, cli: &Path, args: &[&str]) -> Result<Box<dyn Running>, String> {
        let windows = windows_directory()?;
        let env = install_environment(&windows)?;
        // Started in the system folder, not in the program folder:
        // uninstall removes the program folder, which a process's current
        // folder would hold open. The read before the question is started
        // the same way, so that it runs as uninstall will.
        let dir = PathBuf::from(windows.trim_end_matches('\\')).join("System32");
        let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        Ok(Box::new(process::start(cli, &args, &dir, &env)?))
    }
}

/// The real clock: time since it was made, and real sleeps.
pub struct RealClock(Instant);

impl Default for RealClock {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl Clock for RealClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_install_environment_is_built_from_the_windows_folder_alone() {
        let env = install_environment(r"D:\Win").unwrap();
        let expected: Vec<(String, String)> = [
            ("SystemRoot", r"D:\Win"),
            ("windir", r"D:\Win"),
            ("SystemDrive", "D:"),
            ("PATH", r"D:\Win\System32;D:\Win"),
            ("ProgramData", r"D:\ProgramData"),
            ("ALLUSERSPROFILE", r"D:\ProgramData"),
            ("TEMP", r"D:\Win\Temp"),
            ("TMP", r"D:\Win\Temp"),
            ("ComSpec", r"D:\Win\System32\cmd.exe"),
        ]
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
        assert_eq!(env, expected);
        for bad in ["", "Windows", r"\\server\share", "C:", r"C:\a;b", r"C:\%x%"] {
            assert!(install_environment(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_windows_folder_is_a_plain_drive_path() {
        let windows = windows_directory().unwrap();
        assert!(install_environment(&windows).is_ok(), "{windows}");
    }
}
