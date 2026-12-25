//! Running under the Windows service control manager (SCM): connect to the
//! dispatcher, register the control handler and report state changes.
//!
//! What is reported, and when ("The service at run time" in
//! `docs/ARCHITECTURE.md`):
//!
//! - "start pending" once, as soon as the control handler is registered. No
//!   helper thread reports progress on behalf of work that might hang.
//! - "running" once the service owns its pipe, before any hardware is
//!   touched.
//! - "stop pending" when a stop or shutdown request arrives.
//! - "stopped" once, with exit code 0 for a stop that was asked for and the
//!   service's own exit code otherwise. Nothing is reported after it.
//!
//! References (Microsoft Learn):
//! - `SetServiceStatus`: "do not attempt to perform any additional work
//!   after calling SetServiceStatus with SERVICE_STOPPED"; a helper thread
//!   that keeps reporting progress for a main thread that may hang is named
//!   as a common bug.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-setservicestatus>
//! - `HandlerEx`: for `SERVICE_CONTROL_INTERROGATE` "the handler should
//!   simply return NO_ERROR; the SCM is aware of the current state of the
//!   service".
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nc-winsvc-lphandler_function_ex>
//! - `RegisterServiceCtrlHandlerExW`, `StartServiceCtrlDispatcherW`,
//!   `SERVICE_STATUS` (checkpoint and wait hint only in pending states).
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-registerservicectrlhandlerexw>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-startservicectrldispatcherw>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/ns-winsvc-service_status>

use std::ffi::c_void;
use std::process::ExitCode;
use std::sync::{Mutex, PoisonError};

use windows::core::{HSTRING, PWSTR};
use windows::Win32::Foundation::{
    ERROR_CALL_NOT_IMPLEMENTED, ERROR_FAILED_SERVICE_CONTROLLER_CONNECT,
    ERROR_SERVICE_SPECIFIC_ERROR, NO_ERROR,
};
use windows::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SetServiceStatus, StartServiceCtrlDispatcherW,
    SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_CONTROL_INTERROGATE,
    SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_START_PENDING,
    SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE, SERVICE_STOPPED,
    SERVICE_STOP_PENDING, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
};

use crate::log;

/// How long the SCM is told a start may take, in milliseconds: the wait for
/// a pipe name that is held (10 s) and a margin. Discovery is not part of
/// the start.
const START_HINT_MS: u32 = 15_000;
/// How long the SCM is told a stop may take, in milliseconds: the limits of
/// the sessions, the supervisor, a running discovery and the engine, and a
/// margin. Putting back what was applied runs alongside the first three and
/// has the engine's limit from the moment the stop began, so it adds
/// nothing to the sum.
const STOP_HINT_MS: u32 = 20_000;

/// What is known about reporting to the SCM. One lock orders every report.
struct Reporter {
    /// The status handle from `RegisterServiceCtrlHandlerExW` as a number;
    /// 0 until then (and always, in console mode).
    handle: usize,
    /// "Stopped" was sent: nothing may be sent any more.
    stopped: bool,
    /// Counts the pending reports made so far.
    checkpoint: u32,
}

static REPORTER: Mutex<Reporter> =
    Mutex::new(Reporter { handle: 0, stopped: false, checkpoint: 0 });

impl Reporter {
    /// The status to send for `state`, or `None` when "stopped" was already
    /// sent and every later report is dropped. `exit_code` is the service's
    /// own exit code, 0 for none.
    fn next(
        &mut self,
        state: SERVICE_STATUS_CURRENT_STATE,
        exit_code: u32,
    ) -> Option<SERVICE_STATUS> {
        if self.stopped {
            return None;
        }
        self.stopped = state == SERVICE_STOPPED;
        let wait_hint = match state {
            SERVICE_START_PENDING => START_HINT_MS,
            SERVICE_STOP_PENDING => STOP_HINT_MS,
            _ => 0,
        };
        let pending = wait_hint != 0;
        if pending {
            self.checkpoint += 1;
        }
        Some(SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: state,
            // Controls are accepted only while running.
            dwControlsAccepted: if state == SERVICE_RUNNING {
                SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
            } else {
                0
            },
            dwWin32ExitCode: if exit_code == 0 {
                NO_ERROR.0
            } else {
                ERROR_SERVICE_SPECIFIC_ERROR.0
            },
            dwServiceSpecificExitCode: exit_code,
            // A pending state shows a checkpoint that rises with each report.
            dwCheckPoint: if pending { self.checkpoint } else { 0 },
            dwWaitHint: wait_hint,
        })
    }
}

/// Tells the SCM which state the service is in. Every report goes through
/// here, under one lock, and every report after "stopped" is dropped. Does
/// nothing when the process does not run under the SCM.
fn report(state: SERVICE_STATUS_CURRENT_STATE, exit_code: u32) {
    let failed = {
        let mut reporter = REPORTER.lock().unwrap_or_else(PoisonError::into_inner);
        if reporter.handle == 0 {
            return;
        }
        let Some(status) = reporter.next(state, exit_code) else {
            return;
        };
        let handle = SERVICE_STATUS_HANDLE(reporter.handle as *mut c_void);
        // SAFETY: the handle came from RegisterServiceCtrlHandlerExW and stays
        // valid for the life of the process; `status` outlives the call.
        unsafe { SetServiceStatus(handle, &status) }.err()
    };
    if let Some(error) = failed {
        log::line(&format!("reporting state {} to the service manager failed: {error}", state.0));
    }
}

/// What a control request asks of the service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// To stop: the service puts back what it applied on its way down.
    Stop,
    /// To stop because Windows is shutting down: the service writes nothing
    /// to the hardware, and what it applied goes with the driver.
    Shutdown,
    /// To say which state it is in. The SCM knows; nothing is reported.
    Interrogate,
    /// Something this service does not do.
    Unknown,
}

/// Reads a control code of the SCM. Pure.
///
/// Microsoft Learn, `HandlerEx` (linked above): `SERVICE_CONTROL_STOP` tells
/// a service that it should stop, `SERVICE_CONTROL_SHUTDOWN` that the
/// system is shutting down. The service accepts both while it runs
/// (`SERVICE_ACCEPT_STOP`, `SERVICE_ACCEPT_SHUTDOWN`).
fn asked(control: u32) -> Asked {
    match control {
        SERVICE_CONTROL_STOP => Asked::Stop,
        SERVICE_CONTROL_SHUTDOWN => Asked::Shutdown,
        SERVICE_CONTROL_INTERROGATE => Asked::Interrogate,
        _ => Asked::Unknown,
    }
}

/// Called by the SCM on its dispatcher thread for every control request.
unsafe extern "system" fn on_control(
    control: u32,
    _event_type: u32,
    _event_data: *mut c_void,
    _context: *mut c_void,
) -> u32 {
    match asked(control) {
        Asked::Stop => {
            report(SERVICE_STOP_PENDING, 0);
            crate::process_stop().request();
            NO_ERROR.0
        }
        // The stop remembers that it is a shutdown, so that nothing is
        // written to hardware on the way down.
        Asked::Shutdown => {
            report(SERVICE_STOP_PENDING, 0);
            crate::process_stop().request_shutdown();
            NO_ERROR.0
        }
        // The SCM knows the state; nothing is reported again.
        Asked::Interrogate => NO_ERROR.0,
        Asked::Unknown => ERROR_CALL_NOT_IMPLEMENTED.0,
    }
}

/// Entry point the SCM calls on a fresh thread once the dispatcher connects.
unsafe extern "system" fn service_main(argc: u32, argv: *mut PWSTR) {
    // SAFETY: Windows passes `argc` pointers to NUL-terminated texts, which
    // stay valid while this function runs.
    let replaces = replaced(&unsafe { arguments(argc, argv) });
    let name = HSTRING::from(gt_platform::SERVICE_NAME);
    // SAFETY: the name is a NUL-terminated string that outlives the call and
    // the handler is a plain function that lives for the whole process.
    let registered = unsafe { RegisterServiceCtrlHandlerExW(&name, Some(on_control), None) };
    let handle = match registered {
        Ok(handle) => handle,
        Err(error) => {
            // Without a status handle nothing can be reported, and the
            // dispatcher would never return: say why and leave.
            log::fatal(&format!(
                "the service control handler could not be registered ({error}); the process ends"
            ));
            gt_platform::process::terminate_current_process(1);
        }
    };
    REPORTER.lock().unwrap_or_else(PoisonError::into_inner).handle = handle.0 as usize;
    report(SERVICE_START_PENDING, 0);
    // Whatever happens in there, a panic included, ends in an outcome and so
    // in a "stopped" report; without one the SCM would wait for ever.
    // A pipe name another process holds does not keep the service off: it
    // runs on without serving clients until it has the name.
    let without_pipe = crate::serve::WithoutPipe::CarryOn;
    let outcome = crate::run_service(|| report(SERVICE_RUNNING, 0), without_pipe, replaces);
    let exit_code = outcome.exit_code();
    report(SERVICE_STOPPED, exit_code);
    if outcome.abandon {
        // Threads may be stuck in calls that cannot be cancelled: returning
        // would let the process linger, or run exit handlers under them.
        gt_platform::process::terminate_current_process(exit_code);
    }
}

/// The texts Windows starts the service with; the first is its name.
///
/// # Safety
///
/// `argv` is null, or points to `argc` pointers that are each null or point
/// to a NUL-terminated text.
unsafe fn arguments(argc: u32, argv: *const PWSTR) -> Vec<String> {
    if argv.is_null() {
        return Vec::new();
    }
    // SAFETY: as the caller promises.
    let texts = unsafe { std::slice::from_raw_parts(argv, argc as usize) };
    // SAFETY: the same.
    texts.iter().filter(|text| !text.is_null()).filter_map(|text| unsafe { text.to_string() }.ok()).collect()
}

/// The process of the service this one replaces, when an update says so. Pure.
fn replaced(arguments: &[String]) -> Option<u32> {
    arguments.iter().skip(1).find_map(|one| one.strip_prefix(gt_platform::REPLACES_ARGUMENT)?.parse().ok())
}

/// Hands the main thread to the SCM dispatcher; returns when the service has
/// stopped, or at once when the process was not started by the SCM.
pub fn run() -> ExitCode {
    let mut name: Vec<u16> = gt_platform::SERVICE_NAME.encode_utf16().chain([0]).collect();
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(name.as_mut_ptr()),
            lpServiceProc: Some(service_main),
        },
        // The table ends with an all-null entry.
        SERVICE_TABLE_ENTRYW::default(),
    ];
    // SAFETY: `table` is properly terminated and, like the NUL-terminated
    // `name` it points to, outlives the call, which blocks until the service
    // has stopped.
    match unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } {
        Ok(()) => ExitCode::SUCCESS,
        // Somebody started the program by hand: standard error is where
        // that person looks, and the machine's log is left alone.
        Err(error) if error.code() == ERROR_FAILED_SERVICE_CONTROLLER_CONNECT.to_hresult() => {
            eprintln!(
                "gputuner-service: not started by the service control manager. \
                 Use --console to run in the foreground, or --help."
            );
            ExitCode::from(2)
        }
        Err(error) => {
            log::fatal(&format!("could not connect to the service control manager: {error}"));
            eprintln!("gputuner-service: could not connect to the service manager: {error}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exit::ServiceExit;

    fn reporter() -> Reporter {
        Reporter { handle: 0, stopped: false, checkpoint: 0 }
    }

    #[test]
    fn an_update_names_the_process_it_replaced_and_nothing_else_does() {
        let of = |texts: &[&str]| replaced(&texts.iter().map(|text| (*text).to_owned()).collect::<Vec<_>>());
        assert_eq!(of(&["GPUTuner2Service", "--replaces=4712"]), Some(4712));
        assert_eq!(of(&["GPUTuner2Service", "x", "--replaces=1"]), Some(1));
        assert_eq!((of(&[]), of(&["GPUTuner2Service"]), of(&["--replaces=4712"])), (None, None, None));
        assert_eq!((of(&["s", "--replaces="]), of(&["s", "--replaces=-1"])), (None, None));
        // As Windows hands them over.
        let mut texts: Vec<Vec<u16>> =
            ["s", "--replaces=7"].iter().map(|text| text.encode_utf16().chain([0]).collect()).collect();
        let mut vector: Vec<PWSTR> = texts.iter_mut().map(|text| PWSTR(text.as_mut_ptr())).collect();
        vector.push(PWSTR::null());
        // SAFETY: `vector` holds pointers to the texts above, and a null one.
        assert_eq!(replaced(&unsafe { arguments(3, vector.as_ptr()) }), Some(7));
        // SAFETY: null is allowed.
        assert_eq!(replaced(&unsafe { arguments(1, std::ptr::null()) }), None);
    }

    #[test]
    fn nothing_is_reported_after_stopped() {
        let mut reporter = reporter();
        assert!(reporter.next(SERVICE_START_PENDING, 0).is_some());
        assert!(reporter.next(SERVICE_RUNNING, 0).is_some());
        let stopped = reporter.next(SERVICE_STOPPED, 5).unwrap();
        assert_eq!(stopped.dwCurrentState, SERVICE_STOPPED);
        // A stop request that arrives late, a second "stopped", anything.
        for state in [SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_RUNNING, SERVICE_START_PENDING]
        {
            assert!(reporter.next(state, 0).is_none(), "{state:?}");
        }
    }

    #[test]
    fn an_exit_code_of_the_service_is_reported_as_service_specific() {
        let failed = reporter().next(SERVICE_STOPPED, ServiceExit::PipeNameHeld.code()).unwrap();
        assert_eq!(failed.dwWin32ExitCode, ERROR_SERVICE_SPECIFIC_ERROR.0);
        assert_eq!(failed.dwServiceSpecificExitCode, 2);
        let clean = reporter().next(SERVICE_STOPPED, 0).unwrap();
        assert_eq!((clean.dwWin32ExitCode, clean.dwServiceSpecificExitCode), (NO_ERROR.0, 0));
    }

    #[test]
    fn controls_are_accepted_only_while_running_and_hints_only_while_pending() {
        let mut reporter = reporter();
        let starting = reporter.next(SERVICE_START_PENDING, 0).unwrap();
        assert_eq!(starting.dwControlsAccepted, 0);
        assert_eq!((starting.dwCheckPoint, starting.dwWaitHint), (1, START_HINT_MS));
        let running = reporter.next(SERVICE_RUNNING, 0).unwrap();
        assert_eq!(running.dwControlsAccepted, SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN);
        assert_eq!((running.dwCheckPoint, running.dwWaitHint), (0, 0));
        let stopping = reporter.next(SERVICE_STOP_PENDING, 0).unwrap();
        assert_eq!(stopping.dwControlsAccepted, 0);
        assert_eq!((stopping.dwCheckPoint, stopping.dwWaitHint), (2, STOP_HINT_MS));
        let stopped = reporter.next(SERVICE_STOPPED, 0).unwrap();
        assert_eq!(
            (stopped.dwControlsAccepted, stopped.dwCheckPoint, stopped.dwWaitHint),
            (0, 0, 0)
        );
        assert_eq!(stopped.dwServiceType, SERVICE_WIN32_OWN_PROCESS);
    }

    #[test]
    fn a_shutdown_is_told_apart_from_a_stop() {
        assert_eq!(asked(SERVICE_CONTROL_STOP), Asked::Stop);
        assert_eq!(asked(SERVICE_CONTROL_SHUTDOWN), Asked::Shutdown);
        assert_eq!(asked(SERVICE_CONTROL_INTERROGATE), Asked::Interrogate);
        // The numbers Windows sends (Microsoft Learn, HandlerEx).
        assert_eq!((SERVICE_CONTROL_STOP, SERVICE_CONTROL_SHUTDOWN), (1, 5));
        // Pause, continue, a pre-shutdown notice, a power event: not served.
        for other in [0, 2, 3, 0xF, 0xD, 0x80, u32::MAX] {
            assert_eq!(asked(other), Asked::Unknown, "{other:#x}");
        }
    }

    #[test]
    fn a_report_without_a_status_handle_does_nothing() {
        // The unit tests never run under the service control manager.
        report(SERVICE_RUNNING, 0);
        let reporter = REPORTER.lock().unwrap_or_else(PoisonError::into_inner);
        assert_eq!(reporter.handle, 0);
        assert!(!reporter.stopped);
    }
}
