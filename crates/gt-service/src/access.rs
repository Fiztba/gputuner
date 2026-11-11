//! Access levels: which methods a connected client may call.
//!
//! The service decides from the client's token and never trusts what the
//! client says about itself ("Access levels" in `docs/ARCHITECTURE.md`):
//!
//! | Level | Who |
//! |---|---|
//! | `read` | any authenticated local user (the pipe's DACL admits nobody else) |
//! | `configure` | SYSTEM, the account the service runs as, or a member of the local Administrators group, elevated or not |
//! | `tune` | an elevated administrator |
//!
//! The decision ([`level_of`], [`decide`]) is a pure function of five facts
//! about the token. Reading those facts ([`identify_pipe_client`]) is the only
//! part that touches Windows. Whatever cannot be confirmed gets the lowest
//! level (fail closed).
//!
//! `configure` counts Administrators membership with any attributes, because
//! an administrator who has not elevated carries the group as deny-only.
//! `tune` needs more: the group enabled and not deny-only, and the token
//! elevated. A restricted token that merely lists the group is not `tune`.
//!
//! A token the client only offered for identification (or anonymously) says
//! who the client claims to act for but gives the server no right to act as
//! them, and such a token can be obtained for another account without that
//! account's credentials. It is treated as unreadable: `read` only.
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
use gt_ipc::Access;
use gt_platform::secure_dir::SecureDirError;
use gt_platform::token::{self, ImpersonationLevel, TokenFacts};
use windows::Win32::Foundation::HANDLE;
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

/// The access level a client holds. `None` is a client whose token could not
/// be read: it holds `read` and nothing more.
pub fn level_of(caller: Option<Caller>) -> Access {
    match caller {
        Some(c) if c.in_administrators_group && c.administrators_enabled && c.is_elevated => {
            Access::Tune
        }
        Some(c) if c.is_system || c.is_service_user || c.in_administrators_group => {
            Access::Configure
        }
        _ => Access::Read,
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
    /// The method changes hardware, which this build does for nobody.
    TuneNotServed,
}

fn level_name(level: Access) -> &'static str {
    match level {
        Access::Read => "read",
        Access::Configure => "configure",
        Access::Tune => "tune",
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NeedsLevel { required, held } => write!(
                f,
                "not permitted: this method needs the `{}` access level and this client holds \
                 `{}`; it is open to administrators, to SYSTEM and to the account the service \
                 runs as",
                level_name(*required),
                level_name(*held)
            ),
            Self::TuneNotServed => {
                f.write_str("not permitted: this build does not change hardware for any client")
            }
        }
    }
}

/// Decides whether a client may call a method that needs `required`.
///
/// Methods that need `tune` are refused for everybody for now: nothing in
/// this build writes to hardware (hard rule 8), whoever asks.
pub fn decide(caller: Option<Caller>, required: Access) -> Result<(), Refusal> {
    if required == Access::Tune {
        return Err(Refusal::TuneNotServed);
    }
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
    Known(Caller),
    /// The token could not be read; the reason is for the log. The client
    /// holds the lowest level.
    Unknown(String),
    /// The thread could not stop impersonating the client. The connection
    /// must be dropped and the thread must do nothing further for it.
    Unsafe(windows::core::Error),
}

enum Captured {
    Token(OwnedHandle),
    NoToken(String),
    RevertFailed(windows::core::Error),
}

/// Takes a query-only handle to the token of the pipe's client. The calling
/// thread impersonates the client for exactly one call, opening its own
/// thread token, and reverts before anything else happens.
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
    if let Err(error) = reverted {
        return Captured::RevertFailed(error);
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
        Ok(Some(level)) => {
            return Identification::Unknown(format!(
                "the client's token is offered at the {level:?} level, below Impersonation"
            ));
        }
        // A thread token is always an impersonation token; anything else is
        // not something this service knows how to judge.
        Ok(None) => return Identification::Unknown("the client's token has no level".into()),
        Err(error) => return Identification::Unknown(error.to_string()),
    }
    match token::token_facts(token.as_handle()) {
        Ok(facts) => Identification::Known(Caller::from_facts(&facts, service_user_sid)),
        Err(error) => Identification::Unknown(error.to_string()),
    }
}

/// The service process itself lacks the rights to keep machine settings. The
/// machine data directory must be owned by SYSTEM or Administrators, and
/// only a process running as SYSTEM or elevated can create it or write in it.
/// Sent to clients as [`gt_ipc::ErrorCode::ServiceNotElevated`]; the
/// technical cause goes to the service log only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "the service is not running with administrator rights, so machine settings cannot be stored"
)]
pub struct ServiceNotElevated;

/// Whether a process with these token facts can create and write the
/// protected machine data directory: it runs as SYSTEM or elevated.
pub fn has_administrator_rights(facts: &TokenFacts) -> bool {
    facts.is_system || facts.is_elevated
}

/// Decides whether a failed settings save is explained by the service's own
/// lack of administrator rights. Pure.
///
/// It is when the protected directory could not be created, could not be
/// trusted, or refused the write, and the service's token (`service`) is
/// neither SYSTEM nor elevated. With administrator rights, or when the
/// service's own token could not be read (`None`), the failure has some
/// other cause and stays what it was.
/// Whether a failed creation of the protected folder is one that administrator rights
/// would cure. The codes are HRESULTs of `ERROR_ACCESS_DENIED`, `ERROR_INVALID_OWNER`
/// and `ERROR_PRIVILEGE_NOT_HELD`.
fn creation_needs_rights(source: &SecureDirError) -> bool {
    const ACCESS_DENIED: u32 = 0x8007_0005;
    const INVALID_OWNER: u32 = 0x8007_051b;
    const PRIVILEGE_NOT_HELD: u32 = 0x8007_0522;
    matches!(
        source,
        SecureDirError::Api { code, .. }
            if matches!(*code, ACCESS_DENIED | INVALID_OWNER | PRIVILEGE_NOT_HELD)
    )
}

pub fn save_blocked_by_rights(
    error: &SettingsStoreError,
    service: Option<&TokenFacts>,
) -> Option<ServiceNotElevated> {
    let about_protection = match error {
        // Creating the protected folder fails for want of rights when Windows refuses to
        // make Administrators its owner, denies access, or reports a missing privilege.
        // Any other cause (a missing parent, a full disk) is not cured by elevation.
        SettingsStoreError::NotCreated { source, .. } => creation_needs_rights(source),
        // A folder that already exists and is not trusted stays untrusted for an elevated
        // service too: an administrator has to remove or repair it, so the user is not
        // told to elevate.
        SettingsStoreError::Untrusted { .. } => false,
        SettingsStoreError::Io { source, .. } => {
            source.kind() == std::io::ErrorKind::PermissionDenied
        }
        SettingsStoreError::Corrupt { .. } | SettingsStoreError::LegacyDirectory { .. } => false,
    };
    let unprivileged = service.is_some_and(|facts| !has_administrator_rights(facts));
    (about_protection && unprivileged).then_some(ServiceNotElevated)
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
            eprintln!("gputuner-service: could not read the service's own account: {error}");
            None
        }
    }
}

#[cfg(test)]
mod tests;
