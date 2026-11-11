//! Judging a directory or file that is already on disk. Read-only.

use std::fs::{File, OpenOptions};
use std::mem::offset_of;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows::core::HRESULT;
use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE};
use windows::Win32::Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT};
use windows::Win32::Security::{
    GetAce, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
};

use super::{api_err, LocalMem, SecureDirError, Trust, WRITE_RIGHTS};
use crate::token;

// Values from the Microsoft Learn pages listed in the parent module.
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const READ_CONTROL: u32 = 0x0002_0000;
const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;
/// `AceType` of a plain allow entry.
pub const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
/// `AceType` of a plain deny entry.
pub const ACCESS_DENIED_ACE_TYPE: u8 = 1;

/// One entry of a DACL, reduced to what the check looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessEntry {
    /// The entry's `AceType`.
    pub ace_type: u8,
    /// The entry's access mask (zero for a kind that is not understood).
    pub mask: u32,
    /// String SID the entry applies to (empty for such a kind).
    pub sid: String,
}

/// The owner and DACL read from a file or directory. `dacl` is `None` when
/// the object has no DACL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Security {
    /// String SID of the owner.
    pub owner_sid: String,
    /// The DACL's entries in order.
    pub dacl: Option<Vec<AccessEntry>>,
}

/// Refuses an owner outside `trust`. Pure.
pub fn judge_owner(security: &Security, trust: &Trust) -> Result<(), SecureDirError> {
    if trust.is_trusted(&security.owner_sid) {
        Ok(())
    } else {
        Err(SecureDirError::Owner { sid: security.owner_sid.clone() })
    }
}

/// Refuses a DACL that is missing, that holds an entry of a kind other than
/// plain allow or deny, or that allows any of [`WRITE_RIGHTS`] to an account
/// outside `trust`. Inherit-only entries are judged like the others: they
/// decide who can change what is created inside. Pure.
pub fn judge_dacl(security: &Security, trust: &Trust) -> Result<(), SecureDirError> {
    let entries = security.dacl.as_ref().ok_or(SecureDirError::NoDacl)?;
    for entry in entries {
        match entry.ace_type {
            ACCESS_DENIED_ACE_TYPE => {}
            ACCESS_ALLOWED_ACE_TYPE => {
                if entry.mask & WRITE_RIGHTS != 0 && !trust.is_trusted(&entry.sid) {
                    let (sid, mask) = (entry.sid.clone(), entry.mask);
                    return Err(SecureDirError::Writable { sid, mask });
                }
            }
            ace_type => return Err(SecureDirError::UnknownAce { ace_type }),
        }
    }
    Ok(())
}

/// Reads the owner and DACL of the file or directory behind `handle`, which
/// must have been opened with `READ_CONTROL`.
fn read_security(handle: HANDLE) -> Result<Security, SecureDirError> {
    const CALL: &str = "GetSecurityInfo";
    let mut owner = PSID::default();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the three out-pointers are writable locals; Windows fills them
    // with pointers into one allocation returned through `descriptor`.
    let status = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut dacl),
            None,
            Some(&mut descriptor),
        )
    };
    if status != ERROR_SUCCESS {
        let code = HRESULT::from_win32(status.0).0 as u32;
        return Err(SecureDirError::Api { call: CALL, code });
    }
    // `owner` and `dacl` point into this allocation; it outlives their use.
    let _free = LocalMem(descriptor.0);
    // SAFETY: `owner` is null or points at the owner SID inside the security
    // descriptor, which stays allocated until `_free` drops.
    let owner_sid = unsafe { token::sid_to_string(owner, CALL) }?;
    if dacl.is_null() {
        return Ok(Security { owner_sid, dacl: None });
    }
    // SAFETY: a non-null DACL pointer from GetSecurityInfo points at an ACL
    // header inside the security descriptor.
    let count = unsafe { dacl.read_unaligned() }.AceCount;
    let sid_offset = offset_of!(ACCESS_ALLOWED_ACE, SidStart);
    let mut entries = Vec::with_capacity(usize::from(count));
    for index in 0..u32::from(count) {
        let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: `dacl` is a valid ACL and `ace` is a writable pointer that
        // receives the address of entry `index` inside it.
        unsafe { GetAce(dacl, index, &mut ace) }.map_err(|e| api_err("GetAce", &e))?;
        if ace.is_null() {
            return Err(SecureDirError::Malformed);
        }
        // SAFETY: every ACE starts with an ACE_HEADER; GetAce returned the
        // address of one inside the ACL.
        let header = unsafe { ace.cast::<ACE_HEADER>().read_unaligned() };
        if !matches!(header.AceType, ACCESS_ALLOWED_ACE_TYPE | ACCESS_DENIED_ACE_TYPE) {
            entries.push(AccessEntry { ace_type: header.AceType, mask: 0, sid: String::new() });
            continue;
        }
        if usize::from(header.AceSize) < sid_offset + 8 {
            return Err(SecureDirError::Malformed);
        }
        // SAFETY: allow and deny ACEs share the ACCESS_ALLOWED_ACE layout
        // and `AceSize` (checked above) covers the fixed part read here.
        let mask = unsafe { ace.cast::<ACCESS_ALLOWED_ACE>().read_unaligned() }.Mask;
        // SAFETY: the SID starts `sid_offset` bytes into the ACE, inside the
        // ACL, which stays allocated until `_free` drops; `sid_to_string`
        // validates it before use.
        let sid = unsafe {
            let start = ace.cast::<u8>().add(sid_offset);
            token::sid_to_string(PSID(start.cast()), CALL)
        }?;
        entries.push(AccessEntry { ace_type: header.AceType, mask, sid });
    }
    Ok(Security { owner_sid, dacl: Some(entries) })
}

fn check_kind(attributes: u32, directory: bool) -> Result<(), SecureDirError> {
    let expected = if directory { "directory" } else { "file" };
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(SecureDirError::ReparsePoint { expected });
    }
    if (attributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory {
        return Err(SecureDirError::WrongKind { expected });
    }
    Ok(())
}

/// Reads the owner and DACL of the directory at `path` itself (a junction or
/// link is opened, not followed) after confirming it is a real directory.
pub fn dir_security(path: &Path) -> Result<Security, SecureDirError> {
    let dir = OpenOptions::new()
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(SecureDirError::Open)?;
    let attributes = dir.metadata().map_err(SecureDirError::Open)?.file_attributes();
    check_kind(attributes, true)?;
    read_security(HANDLE(dir.as_raw_handle()))
}

/// Confirms that `path` is a real directory (not a junction or link), owned
/// by an account in `trust`, that no other account can write to. Read-only.
pub fn check_dir(path: &Path, trust: &Trust) -> Result<(), SecureDirError> {
    let security = dir_security(path)?;
    judge_owner(&security, trust)?;
    judge_dacl(&security, trust)
}

/// Opens the file at `path` for reading without following a link, confirms
/// it is a plain file owned by an account in `trust`, and returns it with
/// its size in bytes. The checks are made on the opened handle, so they
/// describe the very file that is then read. The outer error is the open
/// itself failing (for example the file not being there).
pub fn open_trusted_file(
    path: &Path,
    trust: &Trust,
) -> std::io::Result<Result<(File, u64), SecureDirError>> {
    let file =
        OpenOptions::new().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
    let metadata = file.metadata()?;
    let checked = check_kind(metadata.file_attributes(), false)
        .and_then(|()| read_security(HANDLE(file.as_raw_handle())))
        .and_then(|security| judge_owner(&security, trust));
    Ok(checked.map(|()| (file, metadata.len())))
}
