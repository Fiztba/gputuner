//! Watching another process until it has exited, and ending this one.
//! Nothing here ends, changes or reads the memory of another process.
//!
//! References (Microsoft Learn):
//! - `OpenProcess` and the process access rights: waiting needs
//!   `SYNCHRONIZE`, the image name `PROCESS_QUERY_LIMITED_INFORMATION`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-openprocess>
//!   <https://learn.microsoft.com/en-us/windows/win32/procthread/process-security-and-access-rights>
//! - `WaitForSingleObject`: a process handle is signalled once the process
//!   has exited.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/synchapi/nf-synchapi-waitforsingleobject>
//! - `QueryFullProcessImageNameW`: the size is in characters, in and out.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-queryfullprocessimagenamew>
//! - `TerminateProcess`: ends a process at once, without running its exit
//!   handlers.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-terminateprocess>

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::time::Duration;

use windows::core::PWSTR;
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, QueryFullProcessImageNameW, TerminateProcess,
    WaitForSingleObject, INFINITE, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE,
};

use crate::file_info::io_error;

/// The longest path Windows can return, in UTF-16 units, with its NUL.
const MAX_LONG_PATH: usize = 32_768;

/// A handle on a process that can be waited on and asked for its program
/// file. Holding it keeps the process id from being reused for another
/// process, so open it before the process is told to stop.
#[derive(Debug)]
pub struct ProcessWatch {
    handle: OwnedHandle,
}

impl ProcessWatch {
    /// Opens process `pid` with the rights to wait for its exit and to read
    /// its image path, and no others. Fails when there is no such process
    /// or it may not be opened.
    pub fn open(pid: u32) -> std::io::Result<Self> {
        let rights = PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
        // SAFETY: plain values in, a new handle or an error out.
        let handle = unsafe { OpenProcess(rights, false, pid) }.map_err(|e| io_error(&e))?;
        // SAFETY: the handle was just returned by a successful OpenProcess,
        // is owned by nobody else, and is closed exactly once, on drop.
        Ok(Self { handle: unsafe { OwnedHandle::from_raw_handle(handle.0) } })
    }

    fn raw(&self) -> HANDLE {
        HANDLE(self.handle.as_raw_handle())
    }

    /// Waits up to `timeout` for the process to exit. `true` when it has
    /// exited, `false` when it is still running after `timeout` or the wait
    /// itself failed. Never waits without a limit: a `timeout` too long for
    /// Windows to express is cut to about 49 days.
    pub fn wait_exit(&self, timeout: Duration) -> bool {
        let millis = u32::try_from(timeout.as_millis()).unwrap_or(INFINITE - 1).min(INFINITE - 1);
        // SAFETY: the handle is owned by `self`, alive for the whole call,
        // and was opened with SYNCHRONIZE.
        unsafe { WaitForSingleObject(self.raw(), millis) == WAIT_OBJECT_0 }
    }

    /// The full path of the program the process runs, or `None` when
    /// Windows would not say.
    pub fn image_path(&self) -> Option<PathBuf> {
        let mut buffer = vec![0u16; MAX_LONG_PATH];
        let mut len = u32::try_from(buffer.len()).ok()?;
        // SAFETY: `buffer` is writable for `len` UTF-16 units, the size that
        // is passed in; Windows writes at most that many and sets `len` to
        // the number written, without the NUL.
        unsafe {
            QueryFullProcessImageNameW(
                self.raw(),
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &mut len,
            )
        }
        .ok()?;
        let written = buffer.get(..len as usize).filter(|path| !path.is_empty())?;
        Some(PathBuf::from(OsString::from_wide(written)))
    }
}

/// Ends this process at once with `exit_code`, without unwinding, running
/// destructors or waiting for any thread. For the service's last-resort
/// exits, when a thread is stuck in a call that cannot be cancelled.
pub fn terminate_current_process(exit_code: u32) -> ! {
    // SAFETY: the pseudo-handle from GetCurrentProcess is always valid and
    // carries the right to terminate; on success the call does not return.
    let _ = unsafe { TerminateProcess(GetCurrentProcess(), exit_code) };
    // Only reached if Windows refused, which is not documented to happen
    // for a process ending itself. Leave by the next most direct way.
    std::process::abort()
}

/// The id of this process.
pub fn current_process_id() -> u32 {
    std::process::id()
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};

    use super::*;

    /// Exit code the helper below ends the child test process with.
    const CHILD_EXIT_CODE: u32 = 41;
    /// Full name of the helper, as the test harness filters by it.
    const CHILD_TEST: &str = "process::tests::child_ends_itself";

    #[test]
    fn this_process_is_running_and_names_its_own_program() {
        let me = ProcessWatch::open(current_process_id()).unwrap();
        assert!(!me.wait_exit(Duration::ZERO));
        assert!(!me.wait_exit(Duration::from_millis(20)));
        let image = me.image_path().unwrap();
        let exe = std::env::current_exe().unwrap();
        assert!(crate::dirs::same_file(&image, &exe).unwrap(), "{image:?} vs {exe:?}");
    }

    #[test]
    fn a_child_is_seen_to_exit_and_a_huge_timeout_does_not_wait_for_ever() {
        let mut child = Command::new("cmd")
            .args(["/C", "exit", "0"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let watch = ProcessWatch::open(child.id()).unwrap();
        // The child ends on its own; Duration::MAX must be cut, not passed
        // on as "no limit".
        assert!(watch.wait_exit(Duration::MAX));
        assert!(watch.wait_exit(Duration::ZERO), "an exited process stays signalled");
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn a_process_id_that_does_not_exist_cannot_be_opened() {
        // Process ids are multiples of four; this one is not.
        assert!(ProcessWatch::open(0xffff_fff3).is_err());
    }

    /// Not a test of its own: `terminate_ends_the_process_with_the_code`
    /// runs it in a child process.
    #[test]
    #[ignore = "ends the process it runs in; run by terminate_ends_the_process_with_the_code"]
    fn child_ends_itself() {
        terminate_current_process(CHILD_EXIT_CODE);
    }

    #[test]
    fn terminate_ends_the_process_with_the_code() {
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", CHILD_TEST, "--ignored"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(CHILD_EXIT_CODE as i32));
    }
}
