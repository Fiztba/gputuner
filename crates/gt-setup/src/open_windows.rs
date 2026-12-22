//! The app's open windows, found and asked to close before an update puts
//! new programs in their place (docs/ARCHITECTURE.md, "The setup closes the
//! app and opens it again").
//!
//! Looked for are the visible top-level windows of this desktop whose
//! program is the window program in the program folder, or one an earlier
//! install set aside there under `<name>.old.<unix ms>` and that is running
//! still. Each is sent what its own close button sends (`WM_CLOSE`, posted,
//! so that nothing waits for a window that does not answer), and the program
//! is watched until it has ended. **No process is ended here**: a window
//! that does not close goes on as the old build and says so itself. A
//! program may also stay behind without its window: those of the builds up
//! to `setup-p69` do when an update had replaced their file before (seen
//! 2026-12-21). It has closed as far as a person can see. The windows of
//! another person signed in at the same time are on another desktop and are
//! not found.
//!
//! References (Microsoft Learn):
//! - `EnumWindows` (the top-level windows of the calling thread's desktop),
//!   `IsWindowVisible` (minimised windows count as visible),
//!   `GetWindowThreadProcessId`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-enumwindows>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-iswindowvisible>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getwindowthreadprocessid>
//! - `WM_CLOSE`, `PostMessageW` (a program may post to one of the same or a
//!   lower integrity level; the setup runs elevated).
//!   <https://learn.microsoft.com/en-us/windows/win32/winmsg/wm-close>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-postmessagew>
//! - `OpenProcess` with `PROCESS_QUERY_LIMITED_INFORMATION` and
//!   `PROCESS_SYNCHRONIZE`; `QueryFullProcessImageNameW`;
//!   `WaitForSingleObject` with no wait: `WAIT_TIMEOUT` while the process
//!   runs.
//!   <https://learn.microsoft.com/en-us/windows/win32/procthread/process-security-and-access-rights>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-queryfullprocessimagenamew>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/synchapi/nf-synchapi-waitforsingleobject>

use std::path::Path;

use crate::steps::Open;
use gt_platform::WINDOW_EXE_NAME;
use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WAIT_TIMEOUT, WPARAM};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
};

/// Whether `image`, a running program's file, is the window program of the
/// program folder `program_dir`: under its own name, or under the name an
/// install gave it when it set it aside (`<name>.old.<digits>`). Compared
/// without regard to case, as Windows' file names are. Pure.
pub fn is_window_program(program_dir: &Path, image: &Path) -> bool {
    let lower = |path: &Path| path.to_string_lossy().to_lowercase();
    let in_folder = image.parent().is_some_and(|parent| lower(parent) == lower(program_dir));
    let Some(name) = image.file_name().map(|name| name.to_string_lossy().to_lowercase()) else {
        return false;
    };
    let own = WINDOW_EXE_NAME.to_lowercase();
    let set_aside = name
        .strip_prefix(&own)
        .and_then(|rest| rest.strip_prefix(".old."))
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
    in_folder && (name == own || set_aside)
}

/// A process handle, closed when dropped.
struct Process(HANDLE);

impl Process {
    /// Opens the process `id` to read its file's name and to see it end.
    fn open(id: u32) -> Option<Self> {
        // SAFETY: a plain call; the handle is closed once, on drop.
        let handle =
            unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, id) };
        handle.ok().map(Self)
    }

    /// The path of the file the process runs from.
    fn image(&self) -> Option<std::path::PathBuf> {
        use std::os::windows::ffi::OsStringExt;
        let mut buffer = vec![0u16; 32_768];
        let mut length = buffer.len() as u32;
        // SAFETY: the buffer is writable for `length` units, which the call
        // sets to what it wrote.
        unsafe {
            QueryFullProcessImageNameW(self.0, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut length)
        }
        .ok()?;
        let written = buffer.get(..length as usize)?;
        Some(std::ffi::OsString::from_wide(written).into())
    }

    /// Whether it is running still.
    fn is_running(&self) -> bool {
        // SAFETY: the handle is open with the right to be waited on; no wait.
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_TIMEOUT }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: opened by `open` and closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Every visible top-level window of this desktop with its process's id.
fn visible_windows() -> Vec<(HWND, u32)> {
    unsafe extern "system" fn note(window: HWND, list: LPARAM) -> BOOL {
        // SAFETY: `list` is the vector of `visible_windows`, which waits for
        // EnumWindows on this same thread and does not touch it meanwhile.
        let list = unsafe { &mut *(list.0 as *mut Vec<(HWND, u32)>) };
        // SAFETY: plain calls with a window Windows has just given.
        if unsafe { IsWindowVisible(window) }.as_bool() {
            let mut process = 0u32;
            // SAFETY: as above; `process` outlives the call.
            unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
            if process != 0 {
                list.push((window, process));
            }
        }
        true.into()
    }
    let mut list: Vec<(HWND, u32)> = Vec::new();
    // SAFETY: the callback matches the documented signature and gets the
    // vector, which lives until EnumWindows has returned. A failure leaves
    // what was found by then.
    let _ = unsafe { EnumWindows(Some(note), LPARAM(&mut list as *mut _ as isize)) };
    list
}

/// The app's programs found open, kept until each has ended.
#[derive(Default)]
pub struct OpenWindows {
    programs: Vec<(u32, Process)>,
    /// Processes looked at that are not the app's; their ids are not opened
    /// again.
    others: Vec<u32>,
}

impl OpenWindows {
    /// Looks for the app's windows of `program_dir` and returns them. New
    /// programs among them are kept from now on. Changes nothing.
    fn find(&mut self, program_dir: &Path) -> Vec<HWND> {
        let mut windows = Vec::new();
        for (window, id) in visible_windows() {
            if self.others.contains(&id) {
                continue;
            }
            if !self.programs.iter().any(|(known, _)| *known == id) {
                let program = Process::open(id)
                    .filter(|process| process.image().is_some_and(|image| is_window_program(program_dir, &image)));
                match program {
                    Some(process) => self.programs.push((id, process)),
                    None => {
                        self.others.push(id);
                        continue;
                    }
                }
            }
            windows.push(window);
        }
        windows
    }

    /// Asks every window of the app to close and says how many windows it
    /// asked, and how many programs are running still: those with a window,
    /// and those that had one when this was called before. Ends no process.
    pub fn ask_to_close(&mut self, program_dir: &Path) -> Open {
        let windows = self.find(program_dir);
        for window in &windows {
            // SAFETY: posts a message without memory; a window that has gone
            // meanwhile makes the call fail, which changes nothing.
            let _ = unsafe { PostMessageW(Some(*window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        self.programs.retain(|(_, process)| process.is_running());
        Open { windows: windows.len(), programs: self.programs.len() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_window_program_of_the_program_folder_is_the_apps() {
        let folder = Path::new(r"C:\Program Files\GPUTuner2");
        for image in [
            r"C:\Program Files\GPUTuner2\gputuner-window.exe",
            r"c:\PROGRAM FILES\gputuner2\GPUTuner-Window.EXE",
            r"C:\Program Files\GPUTuner2\gputuner-window.exe.old.1797905619083",
        ] {
            assert!(is_window_program(folder, Path::new(image)), "{image}");
        }
        for image in [
            r"C:\Program Files\GPUTuner2\gputuner.exe",
            r"C:\Program Files\GPUTuner2\gputuner-service.exe",
            r"C:\Program Files\GPUTuner2\gputuner-window.exe.old.",
            r"C:\Program Files\GPUTuner2\gputuner-window.exe.old.12x",
            r"C:\Program Files\GPUTuner2\gputuner-window.exe.bak",
            r"C:\Program Files\GPUTuner2\other\gputuner-window.exe",
            r"C:\Program Files\GPUTuner2-staged\gputuner-window.exe",
            r"D:\build\gputuner-window.exe",
            r"C:\Program Files\GPUTuner2",
            "gputuner-window.exe",
            "",
        ] {
            assert!(!is_window_program(folder, Path::new(image)), "{image}");
        }
    }

    #[test]
    fn a_process_knows_its_file_and_that_it_runs() {
        let own = Process::open(std::process::id()).expect("this process");
        assert_eq!(own.image().unwrap().file_name(), std::env::current_exe().unwrap().file_name());
        assert!(own.is_running());
    }

    #[test]
    fn a_folder_no_program_runs_from_has_no_open_window() {
        let folder = std::env::temp_dir().join("gt-setup-no-such-folder");
        let mut open = OpenWindows::default();
        assert!(open.find(&folder).is_empty());
        assert_eq!(open.ask_to_close(&folder), Open::default());
        assert!(open.programs.is_empty());
    }

    /// Lists the installed app's open windows. It closes nothing.
    #[test]
    #[ignore = "reads the windows open on the desktop; the lead runs it"]
    fn real_open_windows_of_the_installed_app() {
        let folder = gt_platform::dirs::program_dir().unwrap();
        let mut open = OpenWindows::default();
        let windows = open.find(&folder);
        println!("{} window(s) of {}", windows.len(), folder.display());
        for (id, process) in &open.programs {
            println!("process {id}: {}, running {}", process.image().unwrap().display(), process.is_running());
        }
    }
}
