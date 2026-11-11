//! Running under the Windows service control manager (SCM): connect to the
//! dispatcher, register the control handler and report state changes.

use std::ffi::c_void;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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
        // A pending state must show a checkpoint that keeps rising.
        dwCheckPoint: if pending { CHECKPOINT.fetch_add(1, Ordering::Relaxed) + 1 } else { 0 },
        dwWaitHint: if pending { 30_000 } else { 0 },
    };
    // SAFETY: the handle came from RegisterServiceCtrlHandlerExW and stays
    // valid for the life of the process; `status` outlives the call.
    if let Err(error) = unsafe { SetServiceStatus(SERVICE_STATUS_HANDLE(handle), &status) } {
        log_line(&format!("reporting state {} to the service manager failed: {error}", state.0));
    }
}

/// Counts the pending reports made so far.
static CHECKPOINT: AtomicU32 = AtomicU32::new(0);
/// Orders the start ticker against the switch to "running".
static START_LOCK: Mutex<()> = Mutex::new(());
/// Log file in the machine data directory (the new one, never the old app's).
const LOG_FILE_NAME: &str = "service.log";
/// The log is started afresh once it grows past this.
const LOG_MAX_BYTES: u64 = 256 * 1024;

fn log_line(text: &str) {
    // Nothing more can be done when the log itself cannot be written.
    let _ = append_log(&gt_platform::dirs::machine_data_dir(), text);
}

/// Appends one timestamped line to the service log in `dir`.
fn append_log(dir: &Path, text: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(LOG_FILE_NAME);
    let big = std::fs::metadata(&path).is_ok_and(|m| m.len() > LOG_MAX_BYTES);
    let mut file = OpenOptions::new().create(true).append(!big).write(true).truncate(big).open(path)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    writeln!(file, "{now} gputuner-service {}", text.replace(['\r', '\n'], " "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_are_logged_one_line_each_with_distinct_codes() {
        let dir = std::env::temp_dir().join(format!("gt-scm-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        append_log(&dir, "first\nstill first").unwrap();
        append_log(&dir, &crate::ServeError::Pipe("pipe broke".into()).to_string()).unwrap();
        let text = std::fs::read_to_string(dir.join(LOG_FILE_NAME)).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with("first still first") && lines[1].ends_with("pipe broke"));
        let _ = std::fs::remove_dir_all(&dir);
        let engine = crate::ServeError::Engine(String::new()).service_code();
        let pipe = crate::ServeError::Pipe(String::new()).service_code();
        assert!(engine != 0 && pipe != 0 && engine != pipe);
        assert!(![engine, pipe].contains(&crate::PANIC_EXIT_CODE));
    }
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
    // Probing the hardware can take a while: keep the checkpoint moving so
    // the SCM sees progress until the engine is up.
    let starting = Arc::new(AtomicBool::new(true));
    let ticking = Arc::clone(&starting);
    let ticker = std::thread::Builder::new().name("gt-scm-start".into()).spawn(move || {
        while ticking.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(500));
            // Checked again under the lock so a tick never follows RUNNING.
            let _guard = START_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
            if ticking.load(Ordering::Relaxed) {
                report(SERVICE_START_PENDING, 0);
            }
        }
    });
    let started = || {
        let _guard = START_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        starting.store(false, Ordering::Relaxed);
    };
    // A panic must still end in a "stopped" report, or the SCM waits forever.
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::serve(|| {
            started();
            report(SERVICE_RUNNING, 0);
        })
    }));
    started();
    if let Ok(ticker) = ticker {
        let _ = ticker.join();
    }
    // Under the SCM stderr goes nowhere, so the reason is written to the log
    // in the data directory before the stop is reported.
    let exit_code = match outcome {
        Ok(Ok(())) => 0,
        Ok(Err(error)) => {
            log_line(&format!("stopped with an error: {error}"));
            error.service_code()
        }
        Err(_) => {
            log_line("stopped after a panic");
            crate::PANIC_EXIT_CODE
        }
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
