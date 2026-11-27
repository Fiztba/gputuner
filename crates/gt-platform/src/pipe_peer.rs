//! Who serves a named pipe a client has connected to. Read-only.
//!
//! Any local process may create a pipe name that is free. A client that
//! writes to whoever answers may hand that process its identity. So before
//! the first write a client asks, on the connected handle, who owns the
//! pipe and which process serves it. The owner is fixed when the first
//! instance of the pipe is created and an unprivileged process cannot name
//! another account as owner, so SYSTEM or Administrators as owner means the
//! server runs with those rights.
//!
//! References (Microsoft Learn):
//! - `GetSecurityInfo` with `SE_KERNEL_OBJECT` and
//!   `OWNER_SECURITY_INFORMATION`: the handle needs `READ_CONTROL`, which a
//!   client opened for reading has; the owner points into the returned
//!   security descriptor, which is freed with `LocalFree`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/aclapi/nf-aclapi-getsecurityinfo>
//! - `GetNamedPipeServerProcessId`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getnamedpipeserverprocessid>

use std::os::windows::io::{AsRawHandle, BorrowedHandle};

use windows::core::HRESULT;
use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE};
use windows::Win32::Security::Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT};
use windows::Win32::Security::{OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID};
use windows::Win32::System::Pipes::GetNamedPipeServerProcessId;

use crate::secure_dir::LocalMem;
use crate::token::{self, TokenError, ADMINISTRATORS_GROUP_SID, LOCAL_SYSTEM_SID};

/// What a client can learn about the other end of a connected pipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipePeer {
    /// String SID of the pipe's owner.
    pub owner_sid: String,
    /// Process id of the pipe's server, or `None` when Windows would not
    /// say.
    pub server_pid: Option<u32>,
}

/// Why the pipe's owner could not be read. The caller must then treat the
/// server as unknown and write nothing to the pipe.
#[derive(Debug, thiserror::Error)]
pub enum PipePeerError {
    /// A Windows API call failed.
    #[error("{call} failed with code {code:#010x}")]
    Api {
        /// Name of the failing function.
        call: &'static str,
        /// HRESULT of the failure.
        code: u32,
    },
    /// The owner Windows returned could not be read as a SID.
    #[error(transparent)]
    Sid(#[from] TokenError),
}

/// Reads the owner of the pipe behind `handle` (the client end of a
/// connected named pipe) and the process id of its server. Nothing is
/// written to the pipe.
pub fn pipe_peer(handle: BorrowedHandle<'_>) -> Result<PipePeer, PipePeerError> {
    const CALL: &str = "GetSecurityInfo";
    let handle = HANDLE(handle.as_raw_handle());
    let mut owner = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the handle is borrowed for the whole call; the two
    // out-pointers are writable locals, which Windows fills with a pointer
    // into one allocation returned through `descriptor`.
    let status = unsafe {
        GetSecurityInfo(
            handle,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            None,
            None,
            Some(&mut descriptor),
        )
    };
    if status != ERROR_SUCCESS {
        let code = HRESULT::from_win32(status.0).0 as u32;
        return Err(PipePeerError::Api { call: CALL, code });
    }
    // `owner` points into this allocation; it outlives its use.
    let _free = LocalMem(descriptor.0);
    // SAFETY: `owner` is null or points at the owner SID inside the security
    // descriptor, which stays allocated until `_free` drops.
    let owner_sid = unsafe { token::sid_to_string(owner, CALL) }?;

    let mut pid = 0u32;
    // SAFETY: the handle is borrowed for the whole call and `pid` is a
    // writable u32.
    let server_pid = unsafe { GetNamedPipeServerProcessId(handle, &mut pid) }.ok().map(|()| pid);
    Ok(PipePeer { owner_sid, server_pid })
}

/// Whether a pipe owned by `owner_sid` may be written to by a client that
/// runs as `own_user_sid`: the owner is SYSTEM, Administrators, or the
/// client's own account (a service the same user started for development).
/// **An elevated client passes no account of its own** (an empty string):
/// a program of the same user that is not elevated could otherwise take
/// the pipe's name while the service is down and answer an elevated
/// client with whatever it likes (security review, 2026-11-27). Pure.
pub fn is_trusted_pipe_owner(owner_sid: &str, own_user_sid: &str) -> bool {
    owner_sid == LOCAL_SYSTEM_SID
        || owner_sid == ADMINISTRATORS_GROUP_SID
        || (!own_user_sid.is_empty() && owner_sid == own_user_sid)
}

#[cfg(test)]
mod tests {
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsHandle, FromRawHandle, OwnedHandle};

    use windows::core::HSTRING;
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::{
        CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };

    use super::*;

    const USER: &str = "S-1-5-21-1111111111-2222222222-3333333333-1001";
    const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;

    #[test]
    fn only_system_administrators_and_the_client_itself_are_trusted_owners() {
        assert!(is_trusted_pipe_owner(LOCAL_SYSTEM_SID, USER));
        assert!(is_trusted_pipe_owner(ADMINISTRATORS_GROUP_SID, USER));
        assert!(is_trusted_pipe_owner(USER, USER));
        let other = "S-1-5-21-1111111111-2222222222-3333333333-1002";
        // LocalService, NetworkService, Users, Everyone, another user.
        for owner in ["S-1-5-19", "S-1-5-20", "S-1-5-32-545", "S-1-1-0", other, ""] {
            assert!(!is_trusted_pipe_owner(owner, USER), "{owner}");
        }
        assert!(!is_trusted_pipe_owner("", ""), "an unknown owner is nobody's own");
    }

    #[test]
    fn a_pipe_made_by_this_process_names_it_as_owner_and_server() {
        let name = format!(
            r"\\.\pipe\gt-platform-test-{}-{}",
            std::process::id(),
            crate::secure_dir::random_suffix()
        );
        // SAFETY: the name is a NUL-terminated string that outlives the
        // call; no security attributes are passed, so the pipe gets this
        // process's default owner and DACL.
        let server = unsafe {
            CreateNamedPipeW(
                &HSTRING::from(name.as_str()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                4096,
                4096,
                0,
                None,
            )
        };
        assert!(!server.is_invalid(), "{}", std::io::Error::last_os_error());
        // SAFETY: a valid handle this test owns; closed once, on drop.
        let _server = unsafe { OwnedHandle::from_raw_handle(server.0) };

        // A client may connect to a listening instance at once. Nothing is
        // written: the peer is read on the bare connection.
        let client = OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(&name)
            .unwrap();
        let peer = pipe_peer(client.as_handle()).unwrap();
        assert_eq!(peer.server_pid, Some(std::process::id()));
        let me = crate::token::current_process_token_facts().unwrap();
        // Unelevated the owner is the user; elevated it is Administrators.
        let expected: &[&str] = &[me.user_sid.as_str(), ADMINISTRATORS_GROUP_SID];
        assert!(expected.contains(&peer.owner_sid.as_str()), "{}", peer.owner_sid);
        assert!(is_trusted_pipe_owner(&peer.owner_sid, &me.user_sid));
        assert!(!is_trusted_pipe_owner(&peer.owner_sid, USER) || me.is_elevated);
    }

    #[test]
    fn a_handle_that_is_not_readable_for_security_is_an_error() {
        // A file opened with no access at all cannot be asked for its owner.
        let exe = std::env::current_exe().unwrap();
        let blind = OpenOptions::new().access_mode(0).open(exe).unwrap();
        assert!(matches!(pipe_peer(blind.as_handle()), Err(PipePeerError::Api { .. })));
    }
}
