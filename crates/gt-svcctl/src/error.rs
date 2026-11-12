//! The errors of this crate, and the one place where Windows error codes are
//! turned into them.
//!
//! References (Microsoft Learn):
//! - System error codes 0 to 499 and 1000 to 1299.
//!   <https://learn.microsoft.com/en-us/windows/win32/debug/system-error-codes--0-499->
//!   <https://learn.microsoft.com/en-us/windows/win32/debug/system-error-codes--1000-1299->
//! - The error lists of `OpenServiceW`, `CreateServiceW`, `ChangeServiceConfigW`,
//!   `StartServiceW`, `ControlService` and `DeleteService`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-controlservice>

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_DUPLICATE_SERVICE_NAME, ERROR_INVALID_SERVICE_CONTROL,
    ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_CANNOT_ACCEPT_CTRL, ERROR_SERVICE_DISABLED,
    ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_EXISTS, ERROR_SERVICE_MARKED_FOR_DELETE,
    ERROR_SERVICE_NOT_ACTIVE,
};

use crate::model::Status;

/// 5: the caller is not elevated, or the handle lacks the right.
const ACCESS_DENIED: u32 = ERROR_ACCESS_DENIED.0;
/// 1052: the service does not accept this control in its current state.
const INVALID_SERVICE_CONTROL: u32 = ERROR_INVALID_SERVICE_CONTROL.0;
/// 1056: an instance of the service is already running.
const ALREADY_RUNNING: u32 = ERROR_SERVICE_ALREADY_RUNNING.0;
/// 1058: the service is disabled.
const DISABLED: u32 = ERROR_SERVICE_DISABLED.0;
/// 1060: no service of that name is installed.
const DOES_NOT_EXIST: u32 = ERROR_SERVICE_DOES_NOT_EXIST.0;
/// 1061: the service cannot accept control messages at this time.
const CANNOT_ACCEPT_CTRL: u32 = ERROR_SERVICE_CANNOT_ACCEPT_CTRL.0;
/// 1062: the service has not been started.
const NOT_ACTIVE: u32 = ERROR_SERVICE_NOT_ACTIVE.0;
/// 1072: the service has been marked for deletion.
const MARKED_FOR_DELETE: u32 = ERROR_SERVICE_MARKED_FOR_DELETE.0;
/// 1073: a service of that name exists already.
const EXISTS: u32 = ERROR_SERVICE_EXISTS.0;
/// 1078: the display name is in use as a service name or display name.
const DUPLICATE_NAME: u32 = ERROR_DUPLICATE_SERVICE_NAME.0;

/// Why an operation on the service did not succeed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SvcError {
    /// Windows refused access (error 5): the caller is not an elevated
    /// administrator, or the service's own security does not allow it.
    #[error("Windows refused access to the service. This needs an administrator terminal.")]
    AccessDenied,
    /// No service of that name is installed (error 1060).
    #[error("The service is not installed.")]
    NotInstalled,
    /// The service was deleted while another program still had it open
    /// (error 1072). Nothing can be changed until it is gone.
    #[error(
        "The service is marked for deletion. Close the Services console and other tools \
         that show this service, or restart Windows, then try again."
    )]
    MarkedForDeletion,
    /// The service is disabled and cannot be started (error 1058).
    #[error("The service is disabled, so it cannot be started.")]
    Disabled,
    /// A start was asked for while the service is running, or while its
    /// previous process has not ended yet (error 1056).
    #[error("The service is already running.")]
    AlreadyRunning,
    /// A stop was asked for while the service is stopped (error 1062).
    #[error("The service is not running.")]
    NotRunning,
    /// The service is starting or stopping and takes no stop request now
    /// (errors 1052 and 1061). Wait and try again.
    #[error("The service is starting or stopping and cannot take a stop request right now.")]
    CannotAcceptControl,
    /// A service of that name exists already (error 1073).
    #[error("A service of that name exists already.")]
    Exists,
    /// The display name belongs to another service (error 1078).
    #[error("Another service already uses that display name.")]
    DisplayNameInUse,
    /// The existing registration is not a service with a process of its own,
    /// so it is not rewritten.
    #[error(
        "A service of that name exists and does not run in a process of its own. \
         An administrator has to remove that service first."
    )]
    NotOwnProcess,
    /// The wanted state was not reached before the deadline.
    #[error("The service did not reach the wanted state in time. It is {last}.")]
    Timeout {
        /// The status read last, with the state and process id to report.
        last: Status,
    },
    /// The request itself was refused before Windows was asked: a name or
    /// path Windows would misread, or a failure action this crate never
    /// writes. `what` is a complete sentence.
    #[error("{what}")]
    InvalidInput {
        /// What is wrong with the request.
        what: &'static str,
    },
    /// Any other failure of a Windows call.
    #[error("{call} failed with Windows error {code}.")]
    Other {
        /// Name of the failing function.
        call: &'static str,
        /// The Windows error code (or the HRESULT when it is not one).
        code: u32,
    },
}

/// Turns the Windows error `code` of the function `call` into an
/// [`SvcError`]. This is the only place where codes are given a meaning.
pub fn map_code(call: &'static str, code: u32) -> SvcError {
    match code {
        ACCESS_DENIED => SvcError::AccessDenied,
        DOES_NOT_EXIST => SvcError::NotInstalled,
        MARKED_FOR_DELETE => SvcError::MarkedForDeletion,
        DISABLED => SvcError::Disabled,
        ALREADY_RUNNING => SvcError::AlreadyRunning,
        NOT_ACTIVE => SvcError::NotRunning,
        INVALID_SERVICE_CONTROL | CANNOT_ACCEPT_CTRL => SvcError::CannotAcceptControl,
        EXISTS => SvcError::Exists,
        DUPLICATE_NAME => SvcError::DisplayNameInUse,
        code => SvcError::Other { call, code },
    }
}

/// The Windows error code inside an HRESULT: the low 16 bits when the
/// HRESULT wraps a Win32 error (facility 7), otherwise the HRESULT itself.
pub(crate) fn win32_code_of(hresult: u32) -> u32 {
    const FACILITY_WIN32: u32 = 7;
    if (hresult >> 16) & 0x7FF == FACILITY_WIN32 {
        hresult & 0xFFFF
    } else {
        hresult
    }
}

/// The Windows error code of a failed call in the `windows` crate.
pub(crate) fn win32_code(error: &windows::core::Error) -> u32 {
    win32_code_of(error.code().0 as u32)
}

/// Turns the failure of the function `call` into an [`SvcError`].
pub(crate) fn from_windows(call: &'static str, error: &windows::core::Error) -> SvcError {
    map_code(call, win32_code(error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::State;
    use windows::core::HRESULT;

    #[test]
    fn every_named_code_maps_to_its_variant() {
        let cases = [
            (5, SvcError::AccessDenied),
            (1060, SvcError::NotInstalled),
            (1072, SvcError::MarkedForDeletion),
            (1058, SvcError::Disabled),
            (1056, SvcError::AlreadyRunning),
            (1062, SvcError::NotRunning),
            (1052, SvcError::CannotAcceptControl),
            (1061, SvcError::CannotAcceptControl),
            (1073, SvcError::Exists),
            (1078, SvcError::DisplayNameInUse),
        ];
        for (code, expected) in cases {
            assert_eq!(map_code("Call", code), expected, "code {code}");
        }
    }

    #[test]
    fn other_codes_keep_the_call_and_the_code() {
        for code in [0, 2, 3, 6, 87, 122, 123, 193, 1051, 1053, 1057, 1059, 1067, 1068, 1115] {
            let expected = SvcError::Other { call: "StartServiceW", code };
            assert_eq!(map_code("StartServiceW", code), expected);
        }
    }

    #[test]
    fn a_win32_hresult_gives_its_code_back() {
        let error = windows::core::Error::from(HRESULT::from_win32(1060));
        assert_eq!(win32_code(&error), 1060);
        assert_eq!(from_windows("OpenServiceW", &error), SvcError::NotInstalled);
        let denied = windows::core::Error::from(ERROR_ACCESS_DENIED.to_hresult());
        assert_eq!(from_windows("OpenSCManagerW", &denied), SvcError::AccessDenied);
    }

    #[test]
    fn an_hresult_of_another_facility_is_kept_whole() {
        // E_FAIL is not a wrapped Win32 error.
        assert_eq!(win32_code_of(0x8000_4005), 0x8000_4005);
        // A facility-7 HRESULT whose low word happens to be 5.
        assert_eq!(win32_code_of(0x8007_0005), 5);
    }

    #[test]
    fn messages_are_plain_sentences() {
        let all = [
            SvcError::AccessDenied,
            SvcError::NotInstalled,
            SvcError::MarkedForDeletion,
            SvcError::Disabled,
            SvcError::AlreadyRunning,
            SvcError::NotRunning,
            SvcError::CannotAcceptControl,
            SvcError::Exists,
            SvcError::DisplayNameInUse,
            SvcError::NotOwnProcess,
            SvcError::Timeout {
                last: Status {
                    state: State::StartPending,
                    process_id: None,
                    pending_process_id: Some(4242),
                    win32_exit_code: 0,
                    service_exit_code: 0,
                    checkpoint: 7,
                    wait_hint_ms: 30_000,
                },
            },
            SvcError::InvalidInput { what: "The service name is empty." },
            SvcError::Other { call: "StartServiceW", code: 1053 },
        ];
        for error in all {
            let text = error.to_string();
            assert!(text.ends_with('.'), "{text}");
            assert!(text.chars().next().is_some_and(char::is_uppercase), "{text}");
            assert!(!text.to_lowercase().contains("repair"), "{text}");
        }
        let timeout = SvcError::Timeout {
            last: Status {
                state: State::StartPending,
                process_id: None,
                pending_process_id: Some(4242),
                win32_exit_code: 0,
                service_exit_code: 0,
                checkpoint: 7,
                wait_hint_ms: 30_000,
            },
        };
        let text = timeout.to_string();
        assert!(text.contains("start pending"), "{text}");
        assert!(text.contains("4242"), "{text}");
    }
}
