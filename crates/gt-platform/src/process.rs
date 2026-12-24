//! Watching another process until it has exited, ending this one, and
//! telling one run of Windows from the next ([`boot_session_marker`]).
//! Nothing here ends, changes or reads the memory of another process.
//!
//! References (Microsoft Learn):
//! - `GetProcessTimes`: the creation time of a process, as a `FILETIME`
//!   (100-nanosecond intervals since 1601-01-01 UTC). The handle needs
//!   `PROCESS_QUERY_LIMITED_INFORMATION`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getprocesstimes>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/minwinbase/ns-minwinbase-filetime>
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
use windows::Win32::Foundation::{FILETIME, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::RemoteDesktop::{
    ProcessIdToSessionId, WTSActive, WTSEnumerateSessionsW, WTSFreeMemory, WTS_SESSION_INFOW,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessTimes, OpenProcess, QueryFullProcessImageNameW,
    TerminateProcess, WaitForSingleObject, INFINITE, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};

use crate::file_info::io_error;

/// The longest path Windows can return, in UTF-16 units, with its NUL.
const MAX_LONG_PATH: usize = 32_768;

/// The process id of the Windows System process. It is the same on every
/// machine: the kernel creates that process first, once per start of
/// Windows.
const SYSTEM_PROCESS_ID: u32 = 4;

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

/// The Windows session process `pid` runs in, or `None` when there is no
/// such process or Windows would not say. Opens nothing.
pub fn session_of(pid: u32) -> Option<u32> {
    let mut session = 0;
    // SAFETY: `session` is a writable u32 that outlives the call.
    unsafe { ProcessIdToSessionId(pid, &mut session) }.ok()?;
    Some(session)
}

/// Whether somebody is signed in to Windows and using it: there is an active
/// session. The sign-in screen's own session is not one, and neither is that
/// of services. True when Windows does not say, so that nothing waits for an
/// answer that never comes.
/// <https://learn.microsoft.com/en-us/windows/win32/api/wtsapi32/nf-wtsapi32-wtsenumeratesessionsw>
pub fn somebody_is_signed_in() -> bool {
    let (mut list, mut count) = (std::ptr::null_mut::<WTS_SESSION_INFOW>(), 0u32);
    // SAFETY: both pointers are to locals that outlive the call. On success
    // `list` is an array of `count` entries, to be freed below.
    let listed = unsafe { WTSEnumerateSessionsW(None, 0, 1, &mut list, &mut count) };
    if listed.is_err() || list.is_null() {
        return true;
    }
    // SAFETY: the call succeeded, so the array has `count` entries, and it is
    // not used after it is freed.
    let active = unsafe {
        let sessions = std::slice::from_raw_parts(list, count as usize);
        let active = sessions.iter().any(|session| session.State == WTSActive);
        WTSFreeMemory(list.cast());
        active
    };
    active
}

/// When process `pid` was created, as a `FILETIME` value: 100-nanosecond
/// intervals since 1601-01-01 UTC. `None` when the process cannot be opened
/// for a limited query, or Windows gives no time for it. Read-only: the
/// handle carries `PROCESS_QUERY_LIMITED_INFORMATION` and nothing else.
fn process_creation_time(pid: u32) -> Option<u64> {
    // SAFETY: plain values in, a new handle or an error out.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    // SAFETY: the handle was just returned by a successful OpenProcess, is
    // owned by nobody else, and is closed exactly once, on drop.
    let handle = unsafe { OwnedHandle::from_raw_handle(handle.0) };
    let (mut created, mut exited) = (FILETIME::default(), FILETIME::default());
    let (mut kernel, mut user) = (FILETIME::default(), FILETIME::default());
    // SAFETY: the handle is alive for the whole call and was opened with
    // the right the call needs; each of the four pointers is to a local
    // FILETIME that Windows writes and that outlives the call.
    unsafe {
        GetProcessTimes(
            HANDLE(handle.as_raw_handle()),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    }
    .ok()?;
    let ticks = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    // A time of zero is no time at all: it must never count as a session.
    (ticks != 0).then_some(ticks)
}

/// A value that names the present run of Windows: the creation time of the
/// Windows System process (process id 4), as a `FILETIME` value. `None`
/// when it cannot be read; a caller that needs to tell one run of Windows
/// from the next then knows that it cannot.
///
/// The kernel creates the System process once per start of Windows and
/// stamps it then. The stamp is stored with the process, so it does not move
/// when the clock is corrected later, and it differs after every start of
/// Windows. A process that runs as LocalSystem can always read it; one
/// without administrator rights may be refused. Read-only.
pub fn boot_session_marker() -> Option<u64> {
    process_creation_time(SYSTEM_PROCESS_ID)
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
    fn somebody_is_signed_in_while_a_person_runs_the_tests() {
        // In session 0 the answer may be either.
        if session_of(current_process_id()) != Some(0) {
            assert!(somebody_is_signed_in());
        }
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
    fn a_process_has_a_session_and_a_missing_one_has_none() {
        let mine = session_of(current_process_id());
        assert!(mine.is_some());
        assert_eq!(session_of(current_process_id()), mine);
        assert_eq!(session_of(0xffff_fff3), None);
    }

    #[test]
    fn a_process_id_that_does_not_exist_cannot_be_opened() {
        // Process ids are multiples of four; this one is not.
        assert!(ProcessWatch::open(0xffff_fff3).is_err());
        assert_eq!(process_creation_time(0xffff_fff3), None);
    }

    /// `FILETIME` ticks between 1601-01-01 and 1970-01-01.
    const FILETIME_UNIX_EPOCH: u64 = 116_444_736_000_000_000;

    fn filetime_now() -> u64 {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
        FILETIME_UNIX_EPOCH + u64::try_from(since.as_nanos() / 100).unwrap()
    }

    #[test]
    fn this_process_was_created_once_and_in_the_past() {
        let created = process_creation_time(current_process_id()).expect("its own time");
        assert_eq!(process_creation_time(current_process_id()), Some(created), "it does not move");
        assert!(created > FILETIME_UNIX_EPOCH, "{created}");
        // A second of slack for a clock that was corrected in between.
        assert!(created <= filetime_now() + 10_000_000, "{created}");
        // A child started now was created later than this process. The
        // handle `child` holds keeps its id from being reused, so the time
        // can be asked for whether or not it has already exited.
        let mut child = Command::new("cmd")
            .args(["/C", "exit", "0"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let younger = process_creation_time(child.id());
        assert!(child.wait().unwrap().success());
        assert!(younger.is_some_and(|younger| younger >= created), "{younger:?} vs {created}");
    }

    #[test]
    fn the_boot_session_marker_is_stable_when_it_can_be_read() {
        // An unelevated test may be refused the System process; the service
        // runs as LocalSystem, which is not. Either answer must be stable.
        let first = boot_session_marker();
        assert_eq!(boot_session_marker(), first);
        if let Some(marker) = first {
            // Windows started before this process did, and not in the future.
            let me = process_creation_time(current_process_id()).expect("its own time");
            assert!(marker <= me, "{marker} vs {me}");
            assert!(marker > FILETIME_UNIX_EPOCH, "{marker}");
        }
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
