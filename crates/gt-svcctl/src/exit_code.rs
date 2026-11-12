//! Exit codes of a service in words.
//!
//! References:
//! - `SERVICE_STATUS_PROCESS`: `dwWin32ExitCode` is
//!   `ERROR_SERVICE_SPECIFIC_ERROR` (1066) when the service reports a code of
//!   its own in `dwServiceSpecificExitCode`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/ns-winsvc-service_status_process>
//! - System error codes 1000 to 1299 (1053, 1066, 1067, 1077).
//!   <https://learn.microsoft.com/en-us/windows/win32/debug/system-error-codes--1000-1299->
//! - The service's own codes 1 to 7: the exit-code table in
//!   `docs/ARCHITECTURE.md`, "The service at run time".

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_BAD_EXE_FORMAT, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND,
    ERROR_SERVICE_NEVER_STARTED, ERROR_SERVICE_REQUEST_TIMEOUT, ERROR_SERVICE_SPECIFIC_ERROR,
    ERROR_SUCCESS,
};

/// 1067: the process terminated unexpectedly.
const PROCESS_ABORTED: u32 = 1067;

/// Names a service's exit codes: `win32` is `dwWin32ExitCode` and
/// `service_specific` is `dwServiceSpecificExitCode`, which counts only when
/// `win32` is 1066. The service's own codes 1 to 7 are named from the
/// contract's exit-code table; 0, 1077 ("never started since Windows
/// started") and a few other common Windows codes are named too. Anything
/// else is given as its number.
pub fn exit_code_name(win32: u32, service_specific: u32) -> String {
    if win32 == ERROR_SERVICE_SPECIFIC_ERROR.0 {
        return match own_code_meaning(service_specific) {
            Some(meaning) => format!("service exit code {service_specific} ({meaning})"),
            None => format!(
                "service exit code {service_specific} (not a code the service documents)"
            ),
        };
    }
    match windows_code_meaning(win32) {
        Some(meaning) if win32 == ERROR_SUCCESS.0 => format!("0 ({meaning})"),
        Some(meaning) => format!("Windows error {win32} ({meaning})"),
        None => format!("Windows error {win32}"),
    }
}

/// The meaning of one of the service's own exit codes.
fn own_code_meaning(code: u32) -> Option<&'static str> {
    Some(match code {
        1 => "the engine could not be started",
        2 => "the pipe name is held by another process",
        3 => "panic",
        4 => "hardware discovery did not finish in time",
        5 => "the sampler stalled",
        6 => "could not stop acting as a client",
        7 => "a pipe instance could not be created while running",
        _ => return None,
    })
}

/// The meaning of the Windows exit codes a service commonly ends with.
fn windows_code_meaning(code: u32) -> Option<&'static str> {
    const SUCCESS: u32 = ERROR_SUCCESS.0;
    const FILE_NOT_FOUND: u32 = ERROR_FILE_NOT_FOUND.0;
    const PATH_NOT_FOUND: u32 = ERROR_PATH_NOT_FOUND.0;
    const ACCESS_DENIED: u32 = ERROR_ACCESS_DENIED.0;
    const BAD_EXE_FORMAT: u32 = ERROR_BAD_EXE_FORMAT.0;
    const REQUEST_TIMEOUT: u32 = ERROR_SERVICE_REQUEST_TIMEOUT.0;
    const NEVER_STARTED: u32 = ERROR_SERVICE_NEVER_STARTED.0;
    Some(match code {
        SUCCESS => "no error",
        FILE_NOT_FOUND | PATH_NOT_FOUND => "the service program was not found",
        ACCESS_DENIED => "access denied",
        BAD_EXE_FORMAT => "the service program is not a valid program",
        REQUEST_TIMEOUT => "the service did not respond to the start request in time",
        PROCESS_ABORTED => "the service's process ended unexpectedly",
        NEVER_STARTED => "never started since Windows started",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_error_is_named() {
        assert_eq!(exit_code_name(0, 0), "0 (no error)");
        // The service's own code is ignored unless Windows says to look at it.
        assert_eq!(exit_code_name(0, 3), "0 (no error)");
    }

    #[test]
    fn the_services_own_codes_follow_the_contract_table() {
        let table = [
            (1, "the engine could not be started"),
            (2, "the pipe name is held by another process"),
            (3, "panic"),
            (4, "hardware discovery did not finish in time"),
            (5, "the sampler stalled"),
            (6, "could not stop acting as a client"),
            (7, "a pipe instance could not be created while running"),
        ];
        for (code, meaning) in table {
            assert_eq!(
                exit_code_name(1066, code),
                format!("service exit code {code} ({meaning})")
            );
        }
    }

    #[test]
    fn an_unknown_own_code_is_given_as_its_number() {
        assert_eq!(
            exit_code_name(1066, 8),
            "service exit code 8 (not a code the service documents)"
        );
        assert_eq!(
            exit_code_name(1066, 0),
            "service exit code 0 (not a code the service documents)"
        );
    }

    #[test]
    fn common_windows_codes_are_named() {
        assert_eq!(
            exit_code_name(1077, 0),
            "Windows error 1077 (never started since Windows started)"
        );
        assert_eq!(
            exit_code_name(1067, 0),
            "Windows error 1067 (the service's process ended unexpectedly)"
        );
        assert!(exit_code_name(2, 0).contains("not found"));
        assert!(exit_code_name(3, 0).contains("not found"));
        assert!(exit_code_name(193, 0).contains("not a valid program"));
        assert!(exit_code_name(1053, 0).contains("did not respond"));
        assert_eq!(exit_code_name(5, 0), "Windows error 5 (access denied)");
    }

    #[test]
    fn any_other_code_is_given_as_its_number() {
        assert_eq!(exit_code_name(1392, 0), "Windows error 1392");
        // The service's own code does not count without 1066.
        assert_eq!(exit_code_name(1392, 2), "Windows error 1392");
    }
}
