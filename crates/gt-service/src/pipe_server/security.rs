//! The security descriptor of the pipe: who owns it and who may connect.
//!
//! References (Microsoft Learn):
//! - Security descriptor string format (`O:` owner, `D:` DACL, the `SY`,
//!   `BA`, `AU` and `NU` SID strings).
//!   <https://learn.microsoft.com/en-us/windows/win32/secauthz/security-descriptor-string-format>
//! - `ConvertStringSecurityDescriptorToSecurityDescriptorW`: the result is
//!   freed with `LocalFree`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/sddl/nf-sddl-convertstringsecuritydescriptortosecuritydescriptorw>
//! - Named pipe security and access rights (`FILE_CREATE_PIPE_INSTANCE`).
//!   <https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights>

use gt_platform::token::{TokenFacts, LOCAL_SYSTEM_SID};
use windows::core::HSTRING;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::PSECURITY_DESCRIPTOR;

use super::ServerError;

/// DACL of the pipe: full control for LocalSystem and administrators, read and
/// write (connect and talk) for authenticated users. Their mask is spelled
/// out because generic write includes bit 0x4, `FILE_CREATE_PIPE_INSTANCE`,
/// which would let any user serve this pipe name. Remote clients are
/// rejected separately by `PIPE_REJECT_REMOTE_CLIENTS`, and the network logon
/// group is denied outright.
///
/// `owner` is the string SID of the account the server runs as when the fixed
/// entries do not already give it full control (a console run without
/// elevation holds the administrators group as deny-only). Without its own
/// entry the server could create the first instance of its pipe but no
/// further one. Anything that is not a plain `S-1-...` SID is ignored, so the
/// string can never smuggle extra entries into the descriptor.
pub fn pipe_sddl(owner: Option<&str>) -> String {
    let mut sddl = String::from("D:(D;;GA;;;NU)(A;;GA;;;SY)(A;;GA;;;BA)");
    if let Some(sid) = owner.map(str::trim).filter(|sid| is_plain_sid(sid)) {
        if !sid.eq_ignore_ascii_case(LOCAL_SYSTEM_SID) {
            sddl.push_str("(A;;GA;;;");
            sddl.push_str(sid);
            sddl.push(')');
        }
    }
    sddl.push_str("(A;;0x12019b;;;AU)");
    sddl
}

/// True for `S-1-` followed by dash-separated decimal numbers and nothing else.
pub fn is_plain_sid(sid: &str) -> bool {
    let Some(rest) = sid.strip_prefix("S-1-").or_else(|| sid.strip_prefix("s-1-")) else {
        return false;
    };
    rest.split('-').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

/// The whole descriptor of the pipe for a server process with these token
/// facts, as SDDL. Pure.
///
/// Running as LocalSystem, the service names SYSTEM as the pipe's owner
/// (`O:SY`), so that clients, which check the owner before they write, see
/// the same owner whatever default owner the service's token carries. In
/// every other case the owner is left to Windows: an elevated process gets
/// Administrators, an unelevated one its own account, which also gets its
/// own full-control entry (see [`pipe_sddl`]).
pub fn descriptor_sddl(server: &TokenFacts) -> String {
    if server.is_system {
        return format!("O:SY{}", pipe_sddl(None));
    }
    // With the Administrators group enabled the fixed entries cover the
    // server already.
    let own = (!server.administrators_enabled).then_some(server.user_sid.as_str());
    pipe_sddl(own)
}

/// A security descriptor allocated by the OS, freed on drop.
pub struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    /// The descriptor for the pipe of this process: see [`descriptor_sddl`].
    pub fn for_pipe() -> Result<Self, ServerError> {
        let facts = gt_platform::token::current_process_token_facts()
            .map_err(|error| ServerError::Account(error.to_string()))?;
        Self::from_sddl(&descriptor_sddl(&facts))
    }

    /// Builds a descriptor from SDDL text.
    pub fn from_sddl(sddl: &str) -> Result<Self, ServerError> {
        let sddl = HSTRING::from(sddl);
        let mut raw = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `sddl` is a NUL-terminated string that outlives the call and
        // `raw` is a valid out pointer; on success the OS hands us a
        // LocalAlloc block.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &sddl,
                SDDL_REVISION_1,
                &mut raw,
                None,
            )
        }
        .map_err(ServerError::Security)?;
        Ok(Self(raw))
    }

    /// The descriptor, for a `SECURITY_ATTRIBUTES` that does not outlive it.
    pub fn as_ptr(&self) -> *mut core::ffi::c_void {
        self.0 .0
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: the block came from LocalAlloc inside the conversion call
        // and is freed exactly once.
        let _ = unsafe { LocalFree(Some(HLOCAL(self.0 .0))) };
    }
}
