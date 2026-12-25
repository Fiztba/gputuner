//! The calls that change a service: its registration, its failure actions
//! and its state. Nothing in this file is ever run by a test; the pure
//! parts (which arguments are built) are tested in `tests.rs`.
//!
//! The rule that shapes this file: in `ChangeServiceConfigW` and in
//! `SERVICE_FAILURE_ACTIONSW` a null pointer means "leave as it is". A
//! rewrite therefore passes a value for every field, so that nothing of an
//! older or hand-made registration survives (another account, dependencies,
//! a load-order group, a failure command).
//!
//! References (Microsoft Learn):
//! - `CreateServiceW`: a null account means LocalSystem; a null group and
//!   null dependencies mean none; the path must be quoted.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-createservicew>
//! - `ChangeServiceConfigW`: null and `SERVICE_NO_CHANGE` keep a value; an
//!   empty string clears the group and the dependencies; LocalSystem takes
//!   an empty password; error 1072 when the service is marked for deletion.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-changeserviceconfigw>
//! - `ChangeServiceConfig2W`: description, failure actions (a queued
//!   restart cannot be cancelled), failure-actions flag, delayed start,
//!   triggers.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-changeserviceconfig2w>
//! - `SERVICE_FAILURE_ACTIONSW`: zero actions with a non-null array deletes
//!   them, a null array changes nothing; an empty string deletes the
//!   command or the reboot message.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/ns-winsvc-service_failure_actionsw>
//! - `SERVICE_FAILURE_ACTIONS_FLAG`, `SERVICE_DELAYED_AUTO_START_INFO`,
//!   `SERVICE_TRIGGER_INFO`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/ns-winsvc-service_failure_actions_flag>
//! - `StartServiceW`, `ControlService`, `DeleteService`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-startservicew>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-controlservice>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-deleteservice>

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::core::{Owned, BOOL, PCWSTR, PWSTR};
use windows::Win32::Foundation::ERROR_INVALID_PARAMETER;
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, ControlService, CreateServiceW, DeleteService,
    StartServiceW, ENUM_SERVICE_TYPE, SC_ACTION, SC_ACTION_NONE, SC_ACTION_RESTART, SC_HANDLE,
    SERVICE_AUTO_START, SERVICE_CONFIG, SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
    SERVICE_CONFIG_DESCRIPTION, SERVICE_CONFIG_FAILURE_ACTIONS,
    SERVICE_CONFIG_FAILURE_ACTIONS_FLAG, SERVICE_CONFIG_TRIGGER_INFO, SERVICE_CONTROL_STOP,
    SERVICE_DELAYED_AUTO_START_INFO, SERVICE_DESCRIPTIONW, SERVICE_ERROR, SERVICE_ERROR_NORMAL,
    SERVICE_FAILURE_ACTIONSW, SERVICE_FAILURE_ACTIONS_FLAG, SERVICE_NO_CHANGE,
    SERVICE_START_TYPE, SERVICE_STATUS, SERVICE_TRIGGER_INFO, SERVICE_WIN32_OWN_PROCESS,
};

use super::{read, wide};
use crate::error::{from_windows, win32_code, SvcError};
use crate::model::{Desired, FailureAction, FailureActions, StartType, LOCAL_SYSTEM_ACCOUNT};

/// `text` as a NUL-terminated wide string; `what` is the refusal when it
/// holds a NUL character.
fn wide_or(text: &str, what: &'static str) -> Result<Vec<u16>, SvcError> {
    wide(text).ok_or(SvcError::InvalidInput { what })
}

/// The program path as it is registered, as a NUL-terminated wide string:
/// inside double quotes, with no arguments. Built from the path's own
/// UTF-16 units, so nothing is lost on the way to Windows.
pub(super) fn quoted_program_wide(program: &Path) -> Result<Vec<u16>, SvcError> {
    const QUOTE: u16 = b'"' as u16;
    let units: Vec<u16> = program.as_os_str().encode_wide().collect();
    if units.is_empty() || units.iter().any(|unit| *unit == QUOTE || *unit == 0) {
        return Err(SvcError::InvalidInput {
            what: "The path of the service program is empty or holds a quote or a NUL character.",
        });
    }
    let mut quoted = Vec::with_capacity(units.len() + 3);
    quoted.push(QUOTE);
    quoted.extend(units);
    quoted.push(QUOTE);
    quoted.push(0);
    Ok(quoted)
}

/// The steps of `actions` as Windows takes them. Only "restart" and "do
/// nothing" are ever written: a reboot or a command that runs as the
/// service's account is not something this app sets up, so a request with
/// one (or with a command or reboot message) is refused.
pub(super) fn failure_steps(actions: &FailureActions) -> Result<Vec<SC_ACTION>, SvcError> {
    if actions.command.is_some() || actions.reboot_message.is_some() {
        return Err(SvcError::InvalidInput {
            what: "A failure command or reboot message is never written, only deleted.",
        });
    }
    actions
        .actions
        .iter()
        .map(|action| match action {
            FailureAction::None => Ok(SC_ACTION { Type: SC_ACTION_NONE, Delay: 0 }),
            FailureAction::Restart { delay_ms } => {
                Ok(SC_ACTION { Type: SC_ACTION_RESTART, Delay: *delay_ms })
            }
            FailureAction::Reboot { .. }
            | FailureAction::RunCommand { .. }
            | FailureAction::Other { .. } => Err(SvcError::InvalidInput {
                what: "Only the failure actions \"restart\" and \"do nothing\" are ever written.",
            }),
        })
        .collect()
}

/// Sends a configuration change that changes nothing. Windows still checks
/// that the service can be changed, which is how "marked for deletion"
/// (1072) is found before anything has been touched. Needs
/// `SERVICE_CHANGE_CONFIG`.
pub(super) fn change_nothing(service: SC_HANDLE) -> Result<(), SvcError> {
    // SAFETY: `service` is an open service handle. Every pointer is null
    // and every number is SERVICE_NO_CHANGE, which the function documents
    // as "keep the current value".
    unsafe {
        ChangeServiceConfigW(
            service,
            ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
            SERVICE_START_TYPE(SERVICE_NO_CHANGE),
            SERVICE_ERROR(SERVICE_NO_CHANGE),
            PCWSTR::null(),
            PCWSTR::null(),
            None,
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
        )
    }
    .map_err(|error| from_windows("ChangeServiceConfigW", &error))
}

/// Changes the start type and nothing else. Needs `SERVICE_CHANGE_CONFIG`.
pub(super) fn set_start_type(service: SC_HANDLE, start_type: StartType) -> Result<(), SvcError> {
    if matches!(start_type, StartType::Other(_)) {
        // Among the undocumented values is SERVICE_NO_CHANGE itself, which
        // would silently change nothing.
        return Err(SvcError::InvalidInput {
            what: "That start type is not one Windows documents.",
        });
    }
    // SAFETY: `service` is an open service handle. Only the start type is
    // a value; every pointer is null and the other numbers are
    // SERVICE_NO_CHANGE, so nothing else is touched.
    unsafe {
        ChangeServiceConfigW(
            service,
            ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
            SERVICE_START_TYPE(start_type.raw()),
            SERVICE_ERROR(SERVICE_NO_CHANGE),
            PCWSTR::null(),
            PCWSTR::null(),
            None,
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
        )
    }
    .map_err(|error| from_windows("ChangeServiceConfigW", &error))
}

/// Creates the service as install registers it and returns a handle with
/// `rights`. `manager` needs `SC_MANAGER_CREATE_SERVICE`.
pub(super) fn create(
    manager: SC_HANDLE,
    desired: &Desired,
    rights: u32,
) -> Result<Owned<SC_HANDLE>, SvcError> {
    let name = wide_or(&desired.name, "The service name holds a NUL character.")?;
    let display = wide_or(&desired.display_name, "The display name holds a NUL character.")?;
    let path = quoted_program_wide(&desired.program)?;
    // SAFETY: `manager` is an open handle to the service control manager;
    // `name`, `display` and `path` are NUL-terminated buffers that outlive
    // the call. The null pointers are documented for a new service as: no
    // load-order group, no tag, no dependencies, the LocalSystem account,
    // no password.
    let handle = unsafe {
        CreateServiceW(
            manager,
            PCWSTR(name.as_ptr()),
            PCWSTR(display.as_ptr()),
            rights,
            SERVICE_WIN32_OWN_PROCESS,
            SERVICE_AUTO_START,
            SERVICE_ERROR_NORMAL,
            PCWSTR(path.as_ptr()),
            PCWSTR::null(),
            None,
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
        )
    }
    .map_err(|error| from_windows("CreateServiceW", &error))?;
    // SAFETY: the handle was just returned to this function, nothing else
    // holds it, and `Owned` closes it exactly once.
    Ok(unsafe { Owned::new(handle) })
}

/// Rewrites the main configuration of an existing service with every field
/// given, none kept: own process, automatic start, error control normal,
/// the quoted program path, no load-order group, no dependencies,
/// LocalSystem, the display name. Needs `SERVICE_CHANGE_CONFIG`.
pub(super) fn rewrite(service: SC_HANDLE, desired: &Desired) -> Result<(), SvcError> {
    let display = wide_or(&desired.display_name, "The display name holds a NUL character.")?;
    let path = quoted_program_wide(&desired.program)?;
    let account: Vec<u16> =
        LOCAL_SYSTEM_ACCOUNT.encode_utf16().chain(std::iter::once(0)).collect();
    // An empty string: clears the group, and is the password LocalSystem
    // takes.
    let empty = [0u16; 1];
    // An empty list of dependencies: the list ends with an empty string.
    let no_dependencies = [0u16; 2];
    // SAFETY: `service` is an open service handle; every pointer is a
    // NUL-terminated (the dependencies: double-NUL-terminated) buffer that
    // outlives the call; the tag pointer is null, which leaves the tag
    // alone (a tag only means something inside a load-order group, which
    // is cleared).
    unsafe {
        ChangeServiceConfigW(
            service,
            SERVICE_WIN32_OWN_PROCESS,
            SERVICE_AUTO_START,
            SERVICE_ERROR_NORMAL,
            PCWSTR(path.as_ptr()),
            PCWSTR(empty.as_ptr()),
            None,
            PCWSTR(no_dependencies.as_ptr()),
            PCWSTR(account.as_ptr()),
            PCWSTR(empty.as_ptr()),
            PCWSTR(display.as_ptr()),
        )
    }
    .map_err(|error| from_windows("ChangeServiceConfigW", &error))
}

/// One `ChangeServiceConfig2W` call with the structure `info` for `level`.
///
/// # Safety
///
/// `service` must be an open service handle, `T` must be the structure
/// Windows documents for `level`, and every pointer inside `info` must be
/// valid, as that structure requires, until the call returns.
unsafe fn change2<T>(service: SC_HANDLE, level: SERVICE_CONFIG, info: &T) -> Result<(), SvcError> {
    let pointer = std::ptr::from_ref(info).cast::<c_void>();
    // SAFETY: the caller guarantees the handle, that `info` is the
    // structure for `level`, and what it points at; `info` itself is
    // borrowed for the whole call.
    unsafe { ChangeServiceConfig2W(service, level, Some(pointer)) }
        .map_err(|error| from_windows("ChangeServiceConfig2W", &error))
}

/// Writes the description; an empty one deletes it. Needs
/// `SERVICE_CHANGE_CONFIG`.
pub(super) fn set_description(service: SC_HANDLE, description: &str) -> Result<(), SvcError> {
    let mut text = wide_or(description, "The description holds a NUL character.")?;
    let info = SERVICE_DESCRIPTIONW { lpDescription: PWSTR(text.as_mut_ptr()) };
    // SAFETY: `service` is an open service handle, the structure is the one
    // for this level, and it points at a NUL-terminated buffer that
    // outlives the call.
    unsafe { change2(service, SERVICE_CONFIG_DESCRIPTION, &info) }
}

/// Writes the failure actions: the reset period and the steps, and deletes
/// a stored failure command and reboot message. An empty `steps` deletes
/// the actions. Needs `SERVICE_CHANGE_CONFIG`, plus `SERVICE_START` when a
/// step is a restart.
pub(super) fn write_failure_actions(
    service: SC_HANDLE,
    reset_period_s: u32,
    steps: &[SC_ACTION],
) -> Result<(), SvcError> {
    let count = u32::try_from(steps.len()).map_err(|_| SvcError::InvalidInput {
        what: "There are too many failure actions.",
    })?;
    let mut steps = steps.to_vec();
    // With no steps the array pointer must still not be null: a null
    // pointer means "leave the actions as they are", and the call would
    // succeed without clearing anything.
    let mut placeholder = [SC_ACTION::default(); 1];
    let array = if steps.is_empty() { placeholder.as_mut_ptr() } else { steps.as_mut_ptr() };
    // Empty strings delete the command and the reboot message; null would
    // keep them.
    let mut no_command = [0u16; 1];
    let mut no_message = [0u16; 1];
    let info = SERVICE_FAILURE_ACTIONSW {
        dwResetPeriod: reset_period_s,
        lpRebootMsg: PWSTR(no_message.as_mut_ptr()),
        lpCommand: PWSTR(no_command.as_mut_ptr()),
        cActions: count,
        lpsaActions: array,
    };
    // SAFETY: `service` is an open service handle, the structure is the one
    // for this level, its two strings are NUL-terminated buffers and its
    // array holds at least `count` elements; all of them outlive the call.
    unsafe { change2(service, SERVICE_CONFIG_FAILURE_ACTIONS, &info) }
}

/// Sets whether the failure actions also apply when the service stops
/// itself with an error code. Needs `SERVICE_CHANGE_CONFIG`.
pub(super) fn set_failure_flag(service: SC_HANDLE, on_error_stop: bool) -> Result<(), SvcError> {
    let info = SERVICE_FAILURE_ACTIONS_FLAG {
        fFailureActionsOnNonCrashFailures: BOOL::from(on_error_stop),
    };
    // SAFETY: `service` is an open service handle and the structure is the
    // one for this level; it holds no pointer.
    unsafe { change2(service, SERVICE_CONFIG_FAILURE_ACTIONS_FLAG, &info) }
}

/// Makes an automatic start not delayed.
fn clear_delayed_start(service: SC_HANDLE) -> Result<(), SvcError> {
    let info = SERVICE_DELAYED_AUTO_START_INFO { fDelayedAutostart: BOOL::from(false) };
    // SAFETY: `service` is an open service handle and the structure is the
    // one for this level; it holds no pointer.
    unsafe { change2(service, SERVICE_CONFIG_DELAYED_AUTO_START_INFO, &info) }
}

/// Removes every trigger. Windows answers "invalid parameter" (87) when
/// there is none to remove; that answer is accepted unless the service can
/// be seen to still have triggers. Needs `SERVICE_CHANGE_CONFIG` and, for
/// that look, `SERVICE_QUERY_CONFIG`.
fn clear_triggers(service: SC_HANDLE) -> Result<(), SvcError> {
    let info = SERVICE_TRIGGER_INFO {
        cTriggers: 0,
        pTriggers: std::ptr::null_mut(),
        pReserved: std::ptr::null_mut(),
    };
    // SAFETY: `service` is an open service handle and the structure is the
    // one for this level; with a count of zero its null array is not read.
    let result = unsafe {
        ChangeServiceConfig2W(
            service,
            SERVICE_CONFIG_TRIGGER_INFO,
            Some(std::ptr::from_ref(&info).cast::<c_void>()),
        )
    };
    match result {
        Ok(()) => Ok(()),
        Err(error) if win32_code(&error) == ERROR_INVALID_PARAMETER.0 => {
            match read::trigger_count(service) {
                Some(count) if count > 0 => Err(from_windows("ChangeServiceConfig2W", &error)),
                _ => Ok(()),
            }
        }
        Err(error) => Err(from_windows("ChangeServiceConfig2W", &error)),
    }
}

/// Removes from an existing registration what `ChangeServiceConfigW` does
/// not reach: the failure actions with their command and reboot message
/// (install sets the actions again as its last step), their use on error
/// stops, a delayed start, and every trigger. Needs `SERVICE_CHANGE_CONFIG`
/// and `SERVICE_QUERY_CONFIG`.
pub(super) fn clear_leftovers(service: SC_HANDLE) -> Result<(), SvcError> {
    write_failure_actions(service, 0, &[])?;
    set_failure_flag(service, false)?;
    clear_delayed_start(service)?;
    clear_triggers(service)
}

/// The argument vector of a start: the service's name and then
/// `arguments`, as Windows wants them; empty when there are none.
pub(super) fn start_vector(name: &str, arguments: &[String]) -> Result<Vec<Vec<u16>>, SvcError> {
    if arguments.is_empty() {
        return Ok(Vec::new());
    }
    let all = std::iter::once(name).chain(arguments.iter().map(String::as_str));
    all.map(|text| wide_or(text, "an argument of the service's start holds a NUL")).collect()
}

/// Asks Windows to start the service `name` with `arguments`. Needs
/// `SERVICE_START`.
pub(super) fn start(service: SC_HANDLE, name: &str, arguments: &[String]) -> Result<(), SvcError> {
    let texts = start_vector(name, arguments)?;
    let vector: Vec<PCWSTR> = texts.iter().map(|text| PCWSTR(text.as_ptr())).collect();
    // SAFETY: `service` is an open service handle, and every pointer in
    // `vector` is to a NUL-terminated text of `texts`, which outlives the
    // call.
    unsafe { StartServiceW(service, (!vector.is_empty()).then_some(&vector[..])) }
        .map_err(|error| from_windows("StartServiceW", &error))
}

/// Sends the stop request. Needs `SERVICE_STOP`.
pub(super) fn request_stop(service: SC_HANDLE) -> Result<(), SvcError> {
    let mut last = SERVICE_STATUS::default();
    // SAFETY: `service` is an open service handle and `last` is a writable
    // structure of the type the function fills.
    unsafe { ControlService(service, SERVICE_CONTROL_STOP, &mut last) }
        .map_err(|error| from_windows("ControlService", &error))
}

/// Marks the service for deletion; Windows removes it once it is stopped
/// and no program has it open. Needs `DELETE`.
pub(super) fn delete(service: SC_HANDLE) -> Result<(), SvcError> {
    // SAFETY: `service` is an open service handle.
    unsafe { DeleteService(service) }.map_err(|error| from_windows("DeleteService", &error))
}
