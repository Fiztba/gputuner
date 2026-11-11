//! The machine data directory's access control: creating the directory so
//! that only SYSTEM and Administrators can write in it, and checking that a
//! directory or file found on disk can be trusted before anything is read
//! from it or written next to it.
//!
//! `%ProgramData%` lets every user create folders and files. A data
//! directory that merely inherits that would let a standard user plant the
//! service's files, or replace the directory with a junction that sends the
//! service's own renames somewhere else. So the directory is created with a
//! protected DACL in one step, and one that is already there is used only
//! when it is a real directory, owned by a trusted account, that nobody else
//! can write to. Everything else is refused (fail closed).
//!
//! The checks read through a handle opened without following reparse
//! points, so what is checked is the thing itself and not what it points at.
//!
//! References (Microsoft Learn):
//! - `CreateDirectoryW` with `SECURITY_ATTRIBUTES`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createdirectoryw>
//! - `ConvertStringSecurityDescriptorToSecurityDescriptorW` and the SDDL
//!   format (`D:P` is a protected DACL; `OICI` inherits to files and folders).
//!   <https://learn.microsoft.com/en-us/windows/win32/secauthz/security-descriptor-string-format>
//! - `GetSecurityInfo`: the owner and DACL point into the returned security
//!   descriptor, which is freed with `LocalFree`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/aclapi/nf-aclapi-getsecurityinfo>
//! - `GetAce`, `ACE_HEADER`, `ACCESS_ALLOWED_ACE`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-access_allowed_ace>
//! - File access rights constants.
//!   <https://learn.microsoft.com/en-us/windows/win32/fileio/file-access-rights-constants>
//! - `FILE_FLAG_OPEN_REPARSE_POINT`, `FILE_FLAG_BACKUP_SEMANTICS`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew>

use std::path::Path;

use windows::core::{HRESULT, HSTRING};
use windows::Win32::Foundation::{LocalFree, ERROR_ALREADY_EXISTS, HLOCAL};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::CreateDirectoryW;

use crate::token::{self, ADMINISTRATORS_GROUP_SID, LOCAL_SYSTEM_SID};

mod check;

pub use check::{
    check_dir, dir_security, judge_dacl, judge_owner, open_trusted_file, AccessEntry, Security,
    ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE,
};

/// String SID of the local Users group, which may read the directory.
const USERS_GROUP_SID: &str = "S-1-5-32-545";

/// Every right that lets its holder change a directory, its contents or its
/// security: `FILE_WRITE_DATA`/`FILE_ADD_FILE`, `FILE_APPEND_DATA`/
/// `FILE_ADD_SUBDIRECTORY`, `FILE_WRITE_EA`, `FILE_DELETE_CHILD`,
/// `FILE_WRITE_ATTRIBUTES`, `DELETE`, `WRITE_DAC`, `WRITE_OWNER`,
/// `GENERIC_ALL` and `GENERIC_WRITE`.
pub const WRITE_RIGHTS: u32 = 0x0002
    | 0x0004
    | 0x0010
    | 0x0040
    | 0x0100
    | 0x0001_0000
    | 0x0004_0000
    | 0x0008_0000
    | 0x1000_0000
    | 0x4000_0000;

/// Why a directory or file was not created or is not trusted.
#[derive(Debug, thiserror::Error)]
pub enum SecureDirError {
    /// A Windows API call failed.
    #[error("{call} failed with code {code:#010x}")]
    Api {
        /// Name of the failing function.
        call: &'static str,
        /// HRESULT of the failure.
        code: u32,
    },
    /// The path could not be opened for inspection.
    #[error("cannot be opened for inspection: {0}")]
    Open(std::io::Error),
    /// A directory was expected and something else is there, or the reverse.
    #[error("is not a plain {expected}")]
    WrongKind {
        /// `directory` or `file`.
        expected: &'static str,
    },
    /// A junction, symbolic link or other reparse point.
    #[error("is a junction or link, not a real {expected}")]
    ReparsePoint {
        /// `directory` or `file`.
        expected: &'static str,
    },
    /// The owner is not SYSTEM, Administrators or another trusted account.
    #[error("is owned by {sid}, not by SYSTEM or Administrators")]
    Owner {
        /// String SID of the owner found.
        sid: String,
    },
    /// No DACL at all: everyone has full access.
    #[error("has no access control list")]
    NoDacl,
    /// An account outside the trusted ones can change the directory.
    #[error("can be written by {sid} (rights {mask:#010x})")]
    Writable {
        /// String SID the entry grants rights to.
        sid: String,
        /// The entry's access mask.
        mask: u32,
    },
    /// An access control entry of a kind this check does not understand.
    #[error("has an access control entry of unrecognised type {ace_type}")]
    UnknownAce {
        /// The entry's `AceType`.
        ace_type: u8,
    },
    /// Windows returned security data that cannot be right.
    #[error("returned malformed security information")]
    Malformed,
    /// The process token or a SID could not be read.
    #[error(transparent)]
    Token(#[from] token::TokenError),
    /// A SID that is not plain `S-1-...` text was given to [`Trust`].
    #[error("'{0}' is not a string SID")]
    BadSid(String),
}

fn api_err(call: &'static str, e: &windows::core::Error) -> SecureDirError {
    SecureDirError::Api { call, code: e.code().0 as u32 }
}

/// Which accounts may own and write the data directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trust {
    /// The owner given to a directory this process creates.
    owner_sid: String,
    /// Accounts whose ownership and write access are acceptable.
    trusted: Vec<String>,
}

fn is_plain_sid(sid: &str) -> bool {
    sid.strip_prefix("S-1-").is_some_and(|rest| {
        !rest.is_empty()
            && rest.split('-').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
    })
}

impl Trust {
    /// The rule for the machine data directory: owned by Administrators (or
    /// SYSTEM), writable by SYSTEM and Administrators only.
    pub fn machine() -> Self {
        Self {
            owner_sid: ADMINISTRATORS_GROUP_SID.to_owned(),
            trusted: vec![LOCAL_SYSTEM_SID.to_owned(), ADMINISTRATORS_GROUP_SID.to_owned()],
        }
    }

    /// The machine rule with one more account that is also trusted and owns
    /// what is created. For tests, which run as an ordinary user in a
    /// temporary folder; the service itself always uses [`Trust::machine`].
    pub fn with_account(sid: &str) -> Result<Self, SecureDirError> {
        if !is_plain_sid(sid) {
            return Err(SecureDirError::BadSid(sid.to_owned()));
        }
        let mut trust = Self::machine();
        trust.owner_sid = sid.to_owned();
        if !trust.is_trusted(sid) {
            trust.trusted.push(sid.to_owned());
        }
        Ok(trust)
    }

    /// [`Trust::with_account`] for the account this process runs as.
    pub fn with_current_user() -> Result<Self, SecureDirError> {
        let facts = token::current_process_token_facts()?;
        Self::with_account(&facts.user_sid)
    }

    /// Whether `sid` may own and write the directory.
    pub fn is_trusted(&self, sid: &str) -> bool {
        self.trusted.iter().any(|trusted| trusted == sid)
    }

    /// The security descriptor of a new directory: the owner, and a
    /// protected DACL (nothing inherited from the parent) giving the trusted
    /// accounts full control and Users read-and-execute.
    pub fn sddl(&self) -> String {
        let mut sddl = format!("O:{}D:P", self.owner_sid);
        for sid in &self.trusted {
            sddl.push_str(&format!("(A;OICI;FA;;;{sid})"));
        }
        sddl.push_str(&format!("(A;OICI;0x1200a9;;;{USERS_GROUP_SID})"));
        sddl
    }
}

/// A `LocalAlloc` allocation freed on drop.
struct LocalMem(*mut core::ffi::c_void);

impl Drop for LocalMem {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the pointer came from an API that documents LocalFree
            // as its release, and it is freed exactly once, here.
            let _ = unsafe { LocalFree(Some(HLOCAL(self.0))) };
        }
    }
}

/// Creates `path` with the protected DACL of `trust` in a single step, so
/// there is no moment at which it carries inherited permissions. Returns
/// `true` when it was created and `false` when something of that name was
/// already there (which [`check_dir`] must then judge). The parent must
/// exist. Fails for a caller that may not assign the owner, leaving nothing
/// behind.
pub fn create_protected_dir(path: &Path, trust: &Trust) -> Result<bool, SecureDirError> {
    let sddl = HSTRING::from(trust.sddl());
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `sddl` is a NUL-terminated string that outlives the call and
    // `descriptor` is a writable pointer that receives the allocation.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &sddl,
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
    }
    .map_err(|e| api_err("ConvertStringSecurityDescriptorToSecurityDescriptorW", &e))?;
    let _free = LocalMem(descriptor.0);
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };
    let wide = HSTRING::from(path.as_os_str());
    // SAFETY: `wide` is NUL-terminated and `attributes` points at a security
    // descriptor that stays allocated until `_free` drops after the call.
    match unsafe { CreateDirectoryW(&wide, Some(&attributes)) } {
        Ok(()) => Ok(true),
        Err(e) if e.code() == HRESULT::from_win32(ERROR_ALREADY_EXISTS.0) => Ok(false),
        Err(e) => Err(api_err("CreateDirectoryW", &e)),
    }
}

#[cfg(test)]
mod tests;
