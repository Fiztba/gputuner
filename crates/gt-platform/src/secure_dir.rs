//! Access control for the app's two folders, and every read and write under
//! them. The service, the command line client and install all use these
//! functions and nothing else for the data folder and the program folder.
//!
//! `\ProgramData` lets every user create folders and files. A data folder
//! that merely inherits that would let a standard user plant the service's
//! files, or replace the folder with a junction that sends the service's own
//! writes somewhere else. So:
//!
//! - A folder is created in one step with its owner and a protected DACL
//!   (nothing inherited): [`ensure_dir`]. One that is already there is used
//!   only when it is a real directory, owned by a trusted account, that
//!   nobody else can change: [`check_dir`]. The folder is checked before
//!   every read and every write, not once at start.
//! - A file is opened without following a link and at the identification
//!   security level, then judged on the open handle: a plain disk file with
//!   exactly one name, a trusted owner and a DACL that lets no other account
//!   write it ([`check_open_file`]). Its size is capped before a byte is
//!   read ([`read_file`], [`read_tail`]).
//! - A file is only ever created new, with its owner and a protected DACL
//!   set in the creating call ([`create_new_file`]). A change is written to
//!   a new temporary file, flushed, and moved over the old file
//!   ([`write_file`]).
//! - What fails a check is not read, not written, not created and not
//!   changed in place. Everything is refused (fail closed).
//!
//! The checks read through a handle opened without following reparse
//! points, so what is checked is the thing itself and not what it points at.
//!
//! References (Microsoft Learn):
//! - `CreateDirectoryW` and `CreateFileW` with `SECURITY_ATTRIBUTES`; the
//!   descriptor is applied only when the call creates the object.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createdirectoryw>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew>
//! - `ConvertStringSecurityDescriptorToSecurityDescriptorW` and the SDDL
//!   format (`D:P` is a protected DACL; `OICI` inherits to files and folders).
//!   <https://learn.microsoft.com/en-us/windows/win32/secauthz/security-descriptor-string-format>
//! - `GetSecurityInfo`: the owner and DACL point into the returned security
//!   descriptor, which is freed with `LocalFree`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/aclapi/nf-aclapi-getsecurityinfo>
//! - `GetAce`, `ACE_HEADER` (type and flags), `ACCESS_ALLOWED_ACE`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-ace_header>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-access_allowed_ace>
//! - File access rights constants.
//!   <https://learn.microsoft.com/en-us/windows/win32/fileio/file-access-rights-constants>
//! - `FILE_FLAG_OPEN_REPARSE_POINT`, `FILE_FLAG_BACKUP_SEMANTICS`,
//!   `SECURITY_SQOS_PRESENT` and `SECURITY_IDENTIFICATION`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew>
//! - `GetFileType`, `GetFileInformationByHandle`, `MoveFileExW`,
//!   `FlushFileBuffers`: see the submodules that call them.

use windows::Win32::Foundation::{LocalFree, HLOCAL};

use crate::token::{self, ADMINISTRATORS_GROUP_SID, LOCAL_SYSTEM_SID};

mod check;
mod create;
mod file;
mod store;

pub use check::{
    check_dir, check_parent, dir_security, judge_dacl, judge_owner, judge_parent, AccessEntry,
    Security, ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE, INHERIT_ONLY_ACE,
    PARENT_FORBIDDEN_RIGHTS, TRUSTED_INSTALLER_SID,
};
pub use create::{create_new_file, create_protected_dir, ensure_dir};
pub use file::{
    check_file, check_open_file, check_source_file, open_source_file, open_trusted_file,
};
pub use store::{
    append_line, random_suffix, read_file, read_tail, rename_entry_aside, write_file,
};

/// String SID of the local Users group.
pub const USERS_GROUP_SID: &str = "S-1-5-32-545";

/// What Users may do with the data folder itself: read its attributes and
/// its security (`FILE_READ_ATTRIBUTES | READ_CONTROL | SYNCHRONIZE`), so
/// that `status` can judge it. Nothing inside the folder inherits this.
pub const USERS_DATA_DIR_RIGHTS: u32 = 0x0012_0080;

/// What Users may do in the program folder: read and run
/// (`FILE_GENERIC_READ | FILE_GENERIC_EXECUTE`).
pub const USERS_PROGRAM_RIGHTS: u32 = 0x0012_00a9;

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

/// Why a directory or file was not created, read or written, or is not
/// trusted. The texts are written to follow the path they are about.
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
    /// A directory was expected and something else is there, or the reverse;
    /// or a file that is not a file on a disk (a pipe, a device).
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
    /// The folder that holds one of the app's folders has an owner other
    /// than SYSTEM, Administrators or TrustedInstaller.
    #[error("is owned by {sid}, not by SYSTEM, Administrators or TrustedInstaller")]
    ParentOwner {
        /// String SID of the owner found.
        sid: String,
    },
    /// No DACL at all: everyone has full access.
    #[error("has no access control list")]
    NoDacl,
    /// An account outside the trusted ones can change the directory or file.
    #[error("can be written by {sid} (rights {mask:#010x})")]
    Writable {
        /// String SID the entry grants rights to.
        sid: String,
        /// The entry's access mask.
        mask: u32,
    },
    /// In the folder that holds one of the app's folders, an account other
    /// than SYSTEM, Administrators or TrustedInstaller may delete or rename
    /// entries.
    #[error("lets {sid} delete or rename what is in it (rights {mask:#010x})")]
    Removable {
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
    /// The file has more than one name, so it can also be reached, and
    /// changed, through a path outside the checked folder.
    #[error("has {count} names (hard links) where exactly one is allowed")]
    HardLinks {
        /// The number of names Windows reports.
        count: u32,
    },
    /// The file is larger than the caller accepts.
    #[error("is {size} bytes long, more than the {max} bytes accepted")]
    TooLarge {
        /// The size found.
        size: u64,
        /// The largest size accepted.
        max: u64,
    },
    /// Something of that name is already there, and a new file or a renamed
    /// entry never replaces anything.
    #[error("already exists")]
    AlreadyExists,
    /// A name that is not one plain file name (it holds a path separator, a
    /// colon, a wildcard, or is empty, `.` or `..`).
    #[error("'{0}' is not a plain file name")]
    BadName(String),
    /// Reading, writing or removing a file that passed the checks failed.
    #[error("could not be {action}: {source}")]
    Io {
        /// What was being done, as a participle: `read`, `written`.
        action: &'static str,
        /// The failure.
        source: std::io::Error,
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

impl SecureDirError {
    /// Whether the failure is that the folder or file is simply not there
    /// (as opposed to being there and failing a check).
    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::Open(e) if e.kind() == std::io::ErrorKind::NotFound)
    }
}

fn api_err(call: &'static str, e: &windows::core::Error) -> SecureDirError {
    SecureDirError::Api { call, code: e.code().0 as u32 }
}

/// Which of the app's two folders something belongs to. It decides what the
/// local Users group may do there; the trusted accounts always get full
/// control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The data folder: Users may read the folder's own attributes and
    /// security and nothing inside it.
    Data,
    /// The program folder: Users may read and run what is in it.
    Program,
}

/// Which accounts may own and write the app's folders and files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trust {
    /// The owner given to what this process creates.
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
    /// The rule for the machine's folders: owned by Administrators (or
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

    /// Whether `sid` may own and write the folders and files.
    pub fn is_trusted(&self, sid: &str) -> bool {
        self.trusted.iter().any(|trusted| trusted == sid)
    }

    /// The owner and the start of a protected DACL (nothing inherited from
    /// the parent) that gives each trusted account full control, with the
    /// given inheritance flags.
    fn sddl_start(&self, inherit: &str) -> String {
        let mut sddl = format!("O:{}D:P", self.owner_sid);
        for sid in &self.trusted {
            sddl.push_str(&format!("(A;{inherit};FA;;;{sid})"));
        }
        sddl
    }

    /// The security descriptor of a new folder of `kind`, as SDDL: the
    /// owner and a protected DACL. The trusted accounts get full control,
    /// inherited by the files and folders inside. In the data folder Users
    /// get [`USERS_DATA_DIR_RIGHTS`] on the folder itself only; in the
    /// program folder Users get [`USERS_PROGRAM_RIGHTS`], inherited.
    pub fn dir_sddl(&self, kind: Kind) -> String {
        let mut sddl = self.sddl_start("OICI");
        sddl.push_str(&match kind {
            Kind::Data => format!("(A;;{USERS_DATA_DIR_RIGHTS:#x};;;{USERS_GROUP_SID})"),
            Kind::Program => format!("(A;OICI;{USERS_PROGRAM_RIGHTS:#x};;;{USERS_GROUP_SID})"),
        });
        sddl
    }

    /// The security descriptor of a new file in a folder of `kind`, as
    /// SDDL: the owner and a protected DACL that gives the trusted accounts
    /// full control and, in the program folder, Users
    /// [`USERS_PROGRAM_RIGHTS`].
    pub fn file_sddl(&self, kind: Kind) -> String {
        let mut sddl = self.sddl_start("");
        if kind == Kind::Program {
            sddl.push_str(&format!("(A;;{USERS_PROGRAM_RIGHTS:#x};;;{USERS_GROUP_SID})"));
        }
        sddl
    }
}

/// A `LocalAlloc` allocation freed on drop.
pub(crate) struct LocalMem(pub(crate) *mut core::ffi::c_void);

impl Drop for LocalMem {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the pointer came from an API that documents LocalFree
            // as its release, and it is freed exactly once, here.
            let _ = unsafe { LocalFree(Some(HLOCAL(self.0))) };
        }
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_files;
#[cfg(test)]
mod tests_log;
