//! Access levels: which methods a connected client may call.
//!
//! The service decides from the client's token and never trusts what the
//! client says about itself ("Access levels" in `docs/ARCHITECTURE.md`):
//!
//! | Level | Who |
//! |---|---|
//! | `read` | any authenticated local user (the pipe's DACL admits nobody else) |
//! | `configure` | SYSTEM, the account the service runs as, or a member of the local Administrators group, elevated or not |
//! | `tune` | the same accounts as `configure` (no elevation prompt for ordinary tuning) |
//! | `override` | an elevated administrator: the Administrators group enabled in the token and the token elevated |
//!
//! The decision ([`level_of`], [`decide`]) is a pure function of five facts
//! about the token. Reading those facts ([`identify_pipe_client`]) is the only
//! part that touches Windows. Whatever cannot be confirmed gets the lowest
//! level (fail closed).
//!
//! `configure` and `tune` count Administrators membership with any
//! attributes, because an administrator who has not elevated carries the
//! group as deny-only. `override` needs more: the group enabled and not
//! deny-only, and the token elevated. A restricted token that merely lists
//! the group is not `override`. SYSTEM holds `override` because its token
//! carries the group enabled and counts as elevated: the decision looks at
//! the group and the elevation alone, not at the account. The methods that
//! need `override` are `put_firmware_image`, `read_firmware_image`,
//! `apply_override` and `remove_override`, and the other override changes
//! listed in `gt_ipc::Method::access`; a client without it is told that it takes an
//! elevated administrator. `apply` needs `tune`, and a value in it above a
//! control's factory maximum needs `override` as well: the service hands
//! the client's level to the engine with every apply ([`apply_level`]), and
//! the engine refuses such a value for a client below it, which the client
//! is answered with `access_denied`.
//!
//! A token the client only offered for identification (or anonymously) says
//! who the client claims to act for but gives the server no right to act as
//! them, and such a token can be obtained for another account without that
//! account's credentials. It is treated as unreadable: `read` only. That is
//! what "at the impersonation level" means for `configure`, `tune` and
//! `override`.
//!
//! References (Microsoft Learn):
//! - `ImpersonateNamedPipeClient`: the server end of a pipe takes on the
//!   client's security context.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-impersonatenamedpipeclient>
//! - `OpenThreadToken`: `OpenAsSelf = TRUE` makes the access check against
//!   the process, which is what lets a server open a token it holds only at
//!   the identification level.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-openthreadtoken>
//! - Impersonation levels: `SecurityIdentification` lets a server identify
//!   the client but not impersonate it.
//!   <https://learn.microsoft.com/en-us/windows/win32/secauthz/impersonation-levels>
//! - `RevertToSelf`: if it fails the thread keeps running as the client,
//!   which must not be allowed to continue.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/securitybaseapi/nf-securitybaseapi-reverttoself>

use std::fmt;
use std::os::windows::io::{AsHandle, FromRawHandle, OwnedHandle};

use gt_engine::settings_store::SettingsStoreError;
use gt_engine::ApplyLevel;
use gt_ipc::Access;
use gt_platform::token::{self, ImpersonationLevel, TokenFacts};
use windows::Win32::Foundation::{ERROR_NO_TOKEN, HANDLE};
use windows::Win32::Security::{RevertToSelf, TOKEN_QUERY};
use windows::Win32::System::Pipes::ImpersonateNamedPipeClient;
use windows::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};

/// What the access decision needs to know about a client, read from its token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caller {
    /// The token's user is the Local System account.
    pub is_system: bool,
    /// The token's user is the account this service process runs as.
    pub is_service_user: bool,
    /// The local Administrators group is among the token's groups, enabled
    /// or deny-only (an administrator who has not elevated still counts).
    pub in_administrators_group: bool,
    /// The Administrators group is enabled and not deny-only in the token.
    pub administrators_enabled: bool,
    /// The token is elevated.
    pub is_elevated: bool,
}

impl Caller {
    /// Reduces token facts to what the decision uses. `service_user_sid` is
    /// the string SID of the account the service runs as; `None` (it could
    /// not be read) means no client is ever taken for that account.
    pub fn from_facts(facts: &TokenFacts, service_user_sid: Option<&str>) -> Self {
        Self {
            is_system: facts.is_system,
            is_service_user: service_user_sid.is_some_and(|sid| sid == facts.user_sid),
            in_administrators_group: facts.in_administrators_group,
            administrators_enabled: facts.administrators_enabled,
            is_elevated: facts.is_elevated,
        }
    }
}

/// The highest access level a client holds. `None` is a client whose token
/// could not be read, or was offered below the impersonation level: it
/// holds `read` and nothing more.
///
/// `tune` is held by exactly the accounts that hold `configure`, so no
/// client's highest level is `configure`: it is `read`, `tune` or
/// `override`.
pub fn level_of(caller: Option<Caller>) -> Access {
    match caller {
        Some(c) if c.in_administrators_group && c.administrators_enabled && c.is_elevated => {
            Access::Override
        }
        Some(c) if c.is_system || c.is_service_user || c.in_administrators_group => Access::Tune,
        _ => Access::Read,
    }
}

/// The level an apply is made at for a client holding `held`: `override`
/// for a client that holds it, and `tune` otherwise. The engine is told this
/// with every apply, and decides from it whether a value above a control's
/// factory maximum may be applied; it never works the level out itself.
/// Only a client that holds `tune` reaches an apply at all.
pub fn apply_level(held: Access) -> ApplyLevel {
    if held.allows(Access::Override) {
        ApplyLevel::Override
    } else {
        ApplyLevel::Tune
    }
}

/// Why a call was not permitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The client holds a lower level than the method needs.
    NeedsLevel {
        /// What the method needs.
        required: Access,
        /// What the client holds.
        held: Access,
    },
}

/// The name of a level, as the contract and the refusals spell it.
pub fn level_name(level: Access) -> &'static str {
    match level {
        Access::Read => "read",
        Access::Configure => "configure",
        Access::Tune => "tune",
        Access::Override => "override",
    }
}

/// Who holds `level`, for the sentence that tells a refused client who may
/// call the method.
fn open_to(level: Access) -> &'static str {
    match level {
        Access::Read => "every local user",
        Access::Configure | Access::Tune => {
            "members of this computer's Administrators group (elevated or not), to SYSTEM and \
             to the account the service runs as, when they connect at the impersonation level"
        }
        Access::Override => {
            "an elevated administrator, such as a terminal opened with \"Run as administrator\", \
             and to SYSTEM"
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NeedsLevel { required, held } => write!(
                f,
                "not permitted: this method needs the `{}` access level and this client holds \
                 `{}`; it is open to {}",
                level_name(*required),
                level_name(*held),
                open_to(*required)
            ),
        }
    }
}

/// Decides whether a client may call a method that needs `required`: it
/// may when the level it holds ([`level_of`]) allows `required`.
pub fn decide(caller: Option<Caller>, required: Access) -> Result<(), Refusal> {
    let held = level_of(caller);
    if held.allows(required) {
        Ok(())
    } else {
        Err(Refusal::NeedsLevel { required, held })
    }
}

/// The outcome of looking at who is on the other end of a pipe.
#[derive(Debug)]
pub enum Identification {
    /// The client's token was read.
    Known {
        /// What the access decision uses.
        caller: Caller,
        /// The string SID of the client's account, for the log.
        user_sid: String,
    },
    /// The client offered its token below the impersonation level: for
    /// identification only, as the command line does for everything that
    /// only reads, or anonymously. The token is not classified and the
    /// client holds the lowest level. Nothing went wrong, so nothing is
    /// logged.
    Withheld,
    /// The token could not be read; the reason is for the log. The client
    /// holds the lowest level.
    Unknown(String),
    /// The thread could not stop impersonating the client, even at a second
    /// attempt. The thread must do nothing further for anybody, and the
    /// service ends its own process (exit code 6).
    Unsafe(windows::core::Error),
}

enum Captured {
    Token(OwnedHandle),
    NoToken(String),
    RevertFailed(windows::core::Error),
}

/// Whether the calling thread carries a client's token, that is, whether it
/// is still acting as a client. Anything but a clear "no token" counts as
/// yes (fail closed).
fn still_acting_as_client() -> bool {
    let mut raw = HANDLE::default();
    // SAFETY: the pseudo-handle of the current thread is always valid and
    // `raw` is a writable HANDLE that receives the token on success.
    let opened = unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut raw) };
    match opened {
        Ok(()) => {
            // SAFETY: on success `raw` is a token handle nothing else owns;
            // it is closed exactly once, here.
            drop(unsafe { OwnedHandle::from_raw_handle(raw.0) });
            true
        }
        Err(error) => error.code() != ERROR_NO_TOKEN.to_hresult(),
    }
}

/// Takes a query-only handle to the token of the pipe's client. The calling
/// thread impersonates the client for exactly one call, opening its own
/// thread token, and reverts before anything else happens.
///
/// If the revert fails it is tried once more. Only when the thread then
/// still carries the client's token is the failure reported: the service
/// must end its process, because that thread cannot be trusted to do
/// anything further as the service.
fn capture_client_token(pipe: HANDLE) -> Captured {
    // SAFETY: the call only takes the handle value; one that is not the
    // server end of a connected pipe makes it fail, and then the thread is
    // not impersonating.
    if let Err(error) = unsafe { ImpersonateNamedPipeClient(pipe) } {
        return Captured::NoToken(format!("ImpersonateNamedPipeClient failed: {error}"));
    }
    let mut raw = HANDLE::default();
    // SAFETY: the pseudo-handle of the current thread is always valid and
    // `raw` is a writable HANDLE that receives the token on success.
    let opened = unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut raw) };
    // SAFETY: plain call with no arguments; it ends the impersonation that
    // began above on this same thread.
    let reverted = unsafe { RevertToSelf() };
    // SAFETY: on success `raw` is a token handle nothing else owns; it is
    // closed exactly once when the `OwnedHandle` drops, on every path below.
    let token = opened.map(|()| unsafe { OwnedHandle::from_raw_handle(raw.0) });
    if let Err(first) = reverted {
        // SAFETY: as above; a second attempt at ending the impersonation.
        let again = unsafe { RevertToSelf() };
        if again.is_err() && still_acting_as_client() {
            return Captured::RevertFailed(first);
        }
    }
    match token {
        Ok(token) => Captured::Token(token),
        Err(error) => Captured::NoToken(format!("OpenThreadToken failed: {error}")),
    }
}

/// Reads who the client of `pipe` (the server end of a connected named pipe)
/// is. The token is classified after the thread has reverted to itself.
///
/// Windows impersonates "the security context of the last message read from
/// the pipe" and refuses with `ERROR_CANNOT_IMPERSONATE` before anything has
/// been read, so this is called once a request has arrived, not at connect.
pub fn identify_pipe_client(pipe: HANDLE, service_user_sid: Option<&str>) -> Identification {
    let token = match capture_client_token(pipe) {
        Captured::Token(token) => token,
        Captured::NoToken(why) => return Identification::Unknown(why),
        Captured::RevertFailed(error) => return Identification::Unsafe(error),
    };
    match token::impersonation_level(token.as_handle()) {
        Ok(Some(level)) if level >= ImpersonationLevel::Impersonation => {}
        Ok(Some(_)) => return Identification::Withheld,
        // A thread token is always an impersonation token; anything else is
        // not something this service knows how to judge.
        Ok(None) => return Identification::Unknown("the client's token has no level".into()),
        Err(error) => return Identification::Unknown(error.to_string()),
    }
    match token::token_facts(token.as_handle()) {
        Ok(facts) => Identification::Known {
            caller: Caller::from_facts(&facts, service_user_sid),
            user_sid: facts.user_sid,
        },
        Err(error) => Identification::Unknown(error.to_string()),
    }
}

/// The service process itself lacks the rights to keep machine settings. The
/// data folder must be owned by SYSTEM or Administrators, and only a process
/// with administrator rights can create it or write in it.
/// Sent to clients as [`gt_ipc::ErrorCode::ServiceNotElevated`]; the
/// technical cause goes to the service log only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "the service is not running with administrator rights, so machine settings cannot be stored"
)]
pub struct ServiceNotElevated;

/// Whether a process with these token facts has administrator rights as the
/// contract defines them ("Data locations" in `docs/ARCHITECTURE.md`): it
/// runs as SYSTEM, or its token is elevated and has the Administrators
/// group enabled. Only such a process can create and write the data folder.
/// Pure.
pub fn has_administrator_rights(facts: &TokenFacts) -> bool {
    facts.is_system || (facts.is_elevated && facts.administrators_enabled)
}

/// Decides whether a failed settings save is explained by the service's own
/// lack of administrator rights. Pure.
///
/// It is when the failure is one that administrator rights cure (Windows
/// refused to create the protected folder, or denied access to the folder
/// or the file: see [`SettingsStoreError::needs_administrator_rights`]) and
/// the service's token (`service`) has no administrator rights
/// ([`has_administrator_rights`]). A folder or file that is there and not
/// trusted is never such a failure: it stays untrusted for a service with
/// those rights too, so the user is not told to install the service. With
/// administrator rights, or when the service's own token could not be read
/// (`None`), the failure has some other cause and stays what it was.
pub fn save_blocked_by_rights(
    error: &SettingsStoreError,
    service: Option<&TokenFacts>,
) -> Option<ServiceNotElevated> {
    lacks_rights_for(error.needs_administrator_rights(), service).then_some(ServiceNotElevated)
}

/// Whether a failure in the data folder is explained by the service's own
/// lack of administrator rights: it is one that those rights cure
/// (`cured_by_rights`, as the store that failed says), and the service's
/// token (`service`) has none ([`has_administrator_rights`]). With those
/// rights, or when the service's own token could not be read (`None`), the
/// failure has some other cause. Pure.
pub fn lacks_rights_for(cured_by_rights: bool, service: Option<&TokenFacts>) -> bool {
    cured_by_rights && service.is_some_and(|facts| !has_administrator_rights(facts))
}

/// The token facts of this service process, or `None` when Windows would
/// not give them.
pub fn service_token_facts() -> Option<TokenFacts> {
    token::current_process_token_facts().ok()
}

/// The string SID of the account this process runs as, or `None` (with the
/// reason logged) when it cannot be read; no client then matches it.
pub fn service_user_sid() -> Option<String> {
    match token::current_process_token_facts() {
        Ok(facts) => Some(facts.user_sid),
        Err(error) => {
            crate::log::line(&format!("could not read the service's own account: {error}"));
            None
        }
    }
}

#[cfg(test)]
mod tests;
