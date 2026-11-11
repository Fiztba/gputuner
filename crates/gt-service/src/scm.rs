//! Running under the Windows service control manager (SCM): connect to the
//! dispatcher, register the control handler and report state changes.

use std::ffi::c_void;
use std::process::ExitCode;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};

use windows::core::{w, PCWSTR, PWSTR};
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

/// Same text as [`crate::SERVICE_NAME`], as a wide literal for the OS.
const SERVICE_NAME_W: PCWSTR = w!("GPUTuner2Service");

/// The status handle from `RegisterServiceCtrlHandlerExW`; null until then.
static STATUS_HANDLE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
/// Last state reported, so the handler can answer an interrogate request.
static CURRENT_STATE: AtomicU32 = AtomicU32::new(0);

/// Tells the SCM which state the service is in.
fn report(state: SERVICE_STATUS_CURRENT_STATE, service_exit_code: u32) {
    let handle = STATUS_HANDLE.load(Ordering::Acquire);
    if handle.is_null() {
        return;
    }
    CURRENT_STATE.store(state.0, Ordering::Relaxed);
    let pending = state == SERVICE_START_PENDING || state == SERVICE_STOP_PENDING;
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        // No controls are accepted while the service is still starting.
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
        } else {
            0
        },
        dwWin32ExitCode: if service_exit_code == 0 {
            NO_ERROR.0
        } else {
            ERROR_SERVICE_SPECIFIC_ERROR.0
        },
        dwServiceSpecificExitCode: service_exit_code,
        dwCheckPoint: u32::from(pending),
        dwWaitHint: if pending { 10_000 } else { 0 },
    };
    // SAFETY: the handle came from RegisterServiceCtrlHandlerExW and stays
    // valid for the life of the process; `status` outlives the call.
    let _ = unsafe { SetServiceStatus(SERVICE_STATUS_HANDLE(handle), &status) };
}

/// Called by the SCM on its dispatcher thread for every control request.
unsafe extern "system" fn on_control(
    control: u32,
    _event_type: u32,
    _event_data: *mut c_void,
    _context: *mut c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            report(SERVICE_STOP_PENDING, 0);
            crate::stop_flag().store(true, Ordering::Relaxed);
            NO_ERROR.0
        }
        SERVICE_CONTROL_INTERROGATE => {
            report(SERVICE_STATUS_CURRENT_STATE(CURRENT_STATE.load(Ordering::Relaxed)), 0);
            NO_ERROR.0
        }
        _ => ERROR_CALL_NOT_IMPLEMENTED.0,
    }
}

/// Entry point the SCM calls on a fresh thread once the dispatcher connects.
unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    // SAFETY: the name is a NUL-terminated literal and the handler is a plain
    // function that lives for the whole process.
    let registered =
        unsafe { RegisterServiceCtrlHandlerExW(SERVICE_NAME_W, Some(on_control), None) };
    let Ok(handle) = registered else {
        // Without a status handle nothing can be reported; just leave.
        return;
    };
    STATUS_HANDLE.store(handle.0, Ordering::Release);
    report(SERVICE_START_PENDING, 0);
    // A panic must still end in a "stopped" report, or the SCM waits forever.
    let outcome = std::panic::catch_unwind(|| crate::serve(|| report(SERVICE_RUNNING, 0)));
    let exit_code = match outcome {
        Ok(Ok(())) => 0,
        Ok(Err(_)) => 1,
        Err(_) => 2,
    };
    report(SERVICE_STOPPED, exit_code);
}

/// Hands the main thread to the SCM dispatcher; returns when the service has
/// stopped, or at once when the process was not started by the SCM.
pub fn run() -> ExitCode {
    debug_assert_eq!(
        // SAFETY: the literal is NUL-terminated.
        unsafe { SERVICE_NAME_W.to_string() }.ok().as_deref(),
        Some(crate::SERVICE_NAME)
    );
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(SERVICE_NAME_W.as_ptr().cast_mut()),
            lpServiceProc: Some(service_main),
        },
        // The table ends with an all-null entry.
        SERVICE_TABLE_ENTRYW::default(),
    ];
    // SAFETY: `table` is properly terminated and outlives the call, which
    // blocks until the service has stopped. The OS does not write to the name.
    match unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.code() == ERROR_FAILED_SERVICE_CONTROLLER_CONNECT.to_hresult() => {
            eprintln!(
                "gputuner-service: not started by the service control manager. \
                 Use --console to run in the foreground, or --help."
            );
            ExitCode::from(2)
        }
        Err(error) => {
            eprintln!("gputuner-service: could not connect to the service manager: {error}");
            ExitCode::from(1)
        }
    }
}
