//! [`Scm`]: the [`ServiceControl`] that talks to the real service control
//! manager.
//!
//! Every operation opens the manager and the service with the least rights
//! it needs and closes both again before it returns. No handle outlives a
//! call, so this process never keeps a deleted service alive ("marked for
//! deletion" lasts for as long as any program has the service open).
//!
//! References (Microsoft Learn):
//! - `OpenSCManagerW`: null machine and database mean the local machine and
//!   the active database.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-openscmanagerw>
//! - `OpenServiceW`: error 1060 when the service is not installed.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-openservicew>
//! - Service security and access rights: which right each call needs, and
//!   that local users may query by default.
//!   <https://learn.microsoft.com/en-us/windows/win32/services/service-security-and-access-rights>
//! - `CloseServiceHandle`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-closeservicehandle>

use windows::core::{Owned, PCWSTR};
use windows::Win32::System::Services::{
    OpenSCManagerW, OpenServiceW, SC_HANDLE, SC_MANAGER_CONNECT, SC_MANAGER_CREATE_SERVICE,
    SERVICE_CHANGE_CONFIG, SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_START,
    SERVICE_STOP,
};

use crate::control::ServiceControl;
use crate::error::{from_windows, SvcError};
use crate::model::{Desired, FailureAction, FailureActions, Registration, StartType, Status};

mod read;
mod write;

/// The standard `DELETE` access right, which `DeleteService` needs.
/// <https://learn.microsoft.com/en-us/windows/win32/secauthz/standard-access-rights>
const DELETE: u32 = 0x0001_0000;

/// Every right install and uninstall use on an existing service.
const ALL_RIGHTS_USED: u32 = SERVICE_QUERY_STATUS
    | SERVICE_QUERY_CONFIG
    | SERVICE_CHANGE_CONFIG
    | SERVICE_START
    | SERVICE_STOP
    | DELETE;

/// How often `create_or_rewrite` goes round "open, else create" when other
/// programs create or delete the same service at the same moment.
const CREATE_ROUNDS: u32 = 3;

/// One service, by name, on the local machine's service control manager.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scm {
    /// The service name (the key, not the display name). Windows compares
    /// it without regard to case.
    pub name: String,
}

impl Scm {
    /// The control for the service called `name`. Nothing is opened yet.
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }

    /// The service name as a NUL-terminated wide string.
    fn name_wide(&self) -> Result<Vec<u16>, SvcError> {
        if self.name.is_empty() {
            return Err(SvcError::InvalidInput { what: "The service name is empty." });
        }
        wide(&self.name).ok_or(SvcError::InvalidInput {
            what: "The service name holds a NUL character.",
        })
    }

    /// Connects to the local service control manager with `rights`.
    fn open_manager(&self, rights: u32) -> Result<Owned<SC_HANDLE>, SvcError> {
        // SAFETY: both names are null pointers, which the function documents
        // as "the local machine" and "the active database"; it keeps no
        // pointer of ours.
        let handle = unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), rights) }
            .map_err(|error| from_windows("OpenSCManagerW", &error))?;
        // SAFETY: the handle was just returned to this function, nothing
        // else holds it, and `Owned` closes it exactly once.
        Ok(unsafe { Owned::new(handle) })
    }

    /// Opens the service through an open manager with `rights`.
    fn open_through(
        &self,
        manager: &Owned<SC_HANDLE>,
        rights: u32,
    ) -> Result<Owned<SC_HANDLE>, SvcError> {
        let name = self.name_wide()?;
        // SAFETY: `manager` is an open handle to the service control
        // manager, and `name` is a NUL-terminated buffer that outlives the
        // call.
        let handle = unsafe { OpenServiceW(**manager, PCWSTR(name.as_ptr()), rights) }
            .map_err(|error| from_windows("OpenServiceW", &error))?;
        // SAFETY: as in `open_manager`: a fresh handle owned by nobody else.
        Ok(unsafe { Owned::new(handle) })
    }

    /// Opens the service with `rights`. The manager is connected to only
    /// for the open; the service handle does not need it afterwards.
    /// [`SvcError::NotInstalled`] when there is no such service.
    fn open(&self, rights: u32) -> Result<Owned<SC_HANDLE>, SvcError> {
        // A name Windows cannot take is refused before anything is opened.
        self.name_wide()?;
        let manager = self.open_manager(SC_MANAGER_CONNECT)?;
        self.open_through(&manager, rights)
    }

    /// Like [`Scm::open`], with "not installed" as `None`.
    fn open_if_installed(&self, rights: u32) -> Result<Option<Owned<SC_HANDLE>>, SvcError> {
        match self.open(rights) {
            Ok(service) => Ok(Some(service)),
            Err(SvcError::NotInstalled) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

impl ServiceControl for Scm {
    fn query(&self) -> Result<Option<(Registration, Status)>, SvcError> {
        let Some(service) = self.open_if_installed(SERVICE_QUERY_CONFIG | SERVICE_QUERY_STATUS)?
        else {
            return Ok(None);
        };
        let registration = read::registration(*service)?;
        let status = read::status(*service)?;
        Ok(Some((registration, status)))
    }

    fn status(&self) -> Result<Option<Status>, SvcError> {
        match self.open_if_installed(SERVICE_QUERY_STATUS)? {
            Some(service) => read::status(*service).map(Some),
            None => Ok(None),
        }
    }

    fn probe_changeable(&self) -> Result<(), SvcError> {
        // The right to create is asked for whether or not it will be used:
        // it is what tells an elevated administrator from everyone else.
        let manager = self.open_manager(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE)?;
        match self.open_through(&manager, ALL_RIGHTS_USED) {
            Ok(service) => write::change_nothing(*service),
            Err(SvcError::NotInstalled) => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn create_or_rewrite(&self, desired: &Desired) -> Result<bool, SvcError> {
        desired.validate()?;
        if !desired.name.eq_ignore_ascii_case(&self.name) {
            return Err(SvcError::InvalidInput {
                what: "The request names another service than the one this control is for.",
            });
        }
        let rights = SERVICE_QUERY_CONFIG | SERVICE_CHANGE_CONFIG;
        for _ in 0..CREATE_ROUNDS {
            // Open first: an existing registration is rewritten.
            if let Some(service) = self.open_if_installed(rights)? {
                if !read::config(*service)?.own_process {
                    return Err(SvcError::NotOwnProcess);
                }
                write::rewrite(*service, desired)?;
                write::clear_leftovers(*service)?;
                write::set_description(*service, &desired.description)?;
                return Ok(false);
            }
            // Not installed (1060): create it. A new service has no failure
            // actions, no triggers and no delayed start, so only the
            // description is left to write.
            let manager = self.open_manager(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE)?;
            match write::create(*manager, desired, rights) {
                Ok(service) => {
                    write::set_description(*service, &desired.description)?;
                    return Ok(true);
                }
                // Someone else created it in between (1073): open it again
                // and rewrite it.
                Err(SvcError::Exists) => continue,
                Err(error) => return Err(error),
            }
        }
        Err(SvcError::Exists)
    }

    fn set_start_type(&self, start_type: StartType) -> Result<(), SvcError> {
        let service = self.open(SERVICE_CHANGE_CONFIG)?;
        write::set_start_type(*service, start_type)
    }

    fn set_failure_actions(&self, actions: Option<&FailureActions>) -> Result<(), SvcError> {
        let Some(actions) = actions else {
            let service = self.open(SERVICE_CHANGE_CONFIG)?;
            write::write_failure_actions(*service, 0, &[])?;
            return write::set_failure_flag(*service, false);
        };
        let steps = write::failure_steps(actions)?;
        // Windows asks for the right to start the service on a handle that
        // sets a restart action.
        let restarts = actions.actions.iter().any(|a| matches!(a, FailureAction::Restart { .. }));
        let rights = SERVICE_CHANGE_CONFIG | if restarts { SERVICE_START } else { 0 };
        let service = self.open(rights)?;
        write::write_failure_actions(*service, actions.reset_period_s, &steps)?;
        match actions.on_error_stop {
            Some(flag) => write::set_failure_flag(*service, flag),
            None => Ok(()),
        }
    }

    fn start(&self, arguments: &[String]) -> Result<(), SvcError> {
        let service = self.open(SERVICE_START)?;
        write::start(*service, &self.name, arguments)
    }

    fn request_stop(&self) -> Result<(), SvcError> {
        let service = self.open(SERVICE_STOP)?;
        write::request_stop(*service)
    }

    fn delete(&self) -> Result<(), SvcError> {
        let service = self.open(DELETE)?;
        write::delete(*service)
        // `service` is closed here, which is what lets Windows remove the
        // registration once no other program has it open.
    }
}

/// `text` as a NUL-terminated wide string, or `None` when it holds a NUL
/// itself (Windows would stop reading there).
pub(crate) fn wide(text: &str) -> Option<Vec<u16>> {
    if text.contains('\0') {
        return None;
    }
    Some(text.encode_utf16().chain(std::iter::once(0)).collect())
}

#[cfg(test)]
mod tests;
