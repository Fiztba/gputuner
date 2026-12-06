//! Judging a directory that is already on disk, and reading the owner and
//! DACL that the judgement rests on. Read-only.

use std::fs::OpenOptions;
use std::mem::offset_of;
use std::os::windows::fs::OpenOptionsExt;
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
use crate::file_info::{file_info, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT};
use crate::token::{self, ADMINISTRATORS_GROUP_SID, LOCAL_SYSTEM_SID};

// Values from the Microsoft Learn pages listed in the parent module.
pub(super) const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
pub(super) const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
pub(super) const READ_CONTROL: u32 = 0x0002_0000;
pub(super) const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;
pub(super) const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
/// `AceType` of a plain allow entry.
pub const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
/// `AceType` of a plain deny entry.
pub const ACCESS_DENIED_ACE_TYPE: u8 = 1;
/// `AceFlags` bit of an entry that does not apply to the object it is on,
/// only to what is created inside it.
pub const INHERIT_ONLY_ACE: u8 = 0x08;

/// String SID of the TrustedInstaller service account, which owns the
/// Program Files folder.
/// <https://learn.microsoft.com/en-us/windows/win32/secauthz/well-known-sids>
pub const TRUSTED_INSTALLER_SID: &str =
    "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";

/// The rights that let their holder delete or rename the entries of a
/// folder, or take the folder over: `FILE_DELETE_CHILD`, `DELETE`,
/// `WRITE_DAC`, `WRITE_OWNER` and `GENERIC_ALL`.
pub const PARENT_FORBIDDEN_RIGHTS: u32 =
    0x0040 | 0x0001_0000 | 0x0004_0000 | 0x0008_0000 | 0x1000_0000;

/// One entry of a DACL, reduced to what the check looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessEntry {
    /// The entry's `AceType`.
    pub ace_type: u8,
    /// The entry's `AceFlags` (inheritance; see [`INHERIT_ONLY_ACE`]).
    pub flags: u8,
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

/// Judges the folder that one of the app's folders sits in (`\ProgramData`,
/// the Program Files folder). The owner must be SYSTEM, Administrators or
/// TrustedInstaller, and no other account may hold any of
/// [`PARENT_FORBIDDEN_RIGHTS`] through an entry that applies to the folder
/// itself: with those it could rename the app's folder away and put its own
/// in its place. Inherit-only entries are ignored, because they say nothing
/// about the folder they are on; that every user may add entries is
/// expected and is what the trust check on the app's own folder answers.
/// Pure.
pub fn judge_parent(security: &Security) -> Result<(), SecureDirError> {
    let trusted =
        |sid: &str| [LOCAL_SYSTEM_SID, ADMINISTRATORS_GROUP_SID, TRUSTED_INSTALLER_SID].contains(&sid);
    if !trusted(&security.owner_sid) {
        return Err(SecureDirError::ParentOwner { sid: security.owner_sid.clone() });
    }
    let entries = security.dacl.as_ref().ok_or(SecureDirError::NoDacl)?;
    for entry in entries.iter().filter(|entry| entry.flags & INHERIT_ONLY_ACE == 0) {
        match entry.ace_type {
            ACCESS_DENIED_ACE_TYPE => {}
            ACCESS_ALLOWED_ACE_TYPE => {
                if entry.mask & PARENT_FORBIDDEN_RIGHTS != 0 && !trusted(&entry.sid) {
                    let (sid, mask) = (entry.sid.clone(), entry.mask);
                    return Err(SecureDirError::Removable { sid, mask });
                }
            }
            ace_type => return Err(SecureDirError::UnknownAce { ace_type }),
        }
    }
    Ok(())
}

/// The rights that no account but SYSTEM, Administrators and TrustedInstaller
/// may hold on the all-users Start menu's programs folder: every one of
/// [`WRITE_RIGHTS`] except the two delete rights. That is `FILE_ADD_FILE`,
/// `FILE_ADD_SUBDIRECTORY`, `FILE_WRITE_EA`, `FILE_WRITE_ATTRIBUTES`,
/// `WRITE_DAC`, `WRITE_OWNER`, `GENERIC_ALL` and `GENERIC_WRITE`
/// (`0x500c0116`).
pub const SHORTCUT_FOLDER_FORBIDDEN_RIGHTS: u32 = WRITE_RIGHTS & !(0x0040 | 0x0001_0000);

/// Judges the folder the Start menu shortcut is written into, the all-users
/// Start menu's programs folder. The owner must be SYSTEM, Administrators or
/// TrustedInstaller, and no other account may hold any of
/// [`SHORTCUT_FOLDER_FORBIDDEN_RIGHTS`] through an entry that applies to the
/// folder itself (inherit-only entries are ignored): no other account may
/// add an entry to it or change its security. Deny entries are passed over
/// and an entry of another kind is refused, as in [`judge_parent`].
///
/// `DELETE` and `FILE_DELETE_CHILD` held by another account are tolerated
/// here, and only here. An account that can delete entries there but cannot
/// add one can remove the shortcut (or the folder) and can put nothing in
/// its place, so it cannot make install's write or uninstall's removal land
/// on anything else. On the development machine Windows' own folder carries
/// exactly such a grant for the signed-in user (`DELETE` and
/// `FILE_DELETE_CHILD`, inherited from an inherit-only entry on
/// `Start Menu`), read on 2026-12-06. Pure.
pub fn judge_shortcut_folder(security: &Security) -> Result<(), SecureDirError> {
    let trusted =
        |sid: &str| [LOCAL_SYSTEM_SID, ADMINISTRATORS_GROUP_SID, TRUSTED_INSTALLER_SID].contains(&sid);
    if !trusted(&security.owner_sid) {
        return Err(SecureDirError::ParentOwner { sid: security.owner_sid.clone() });
    }
    let entries = security.dacl.as_ref().ok_or(SecureDirError::NoDacl)?;
    for entry in entries.iter().filter(|entry| entry.flags & INHERIT_ONLY_ACE == 0) {
        match entry.ace_type {
            ACCESS_DENIED_ACE_TYPE => {}
            ACCESS_ALLOWED_ACE_TYPE => {
                if entry.mask & SHORTCUT_FOLDER_FORBIDDEN_RIGHTS != 0 && !trusted(&entry.sid) {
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
pub(super) fn read_security(handle: HANDLE) -> Result<Security, SecureDirError> {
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
            let (ace_type, flags) = (header.AceType, header.AceFlags);
            entries.push(AccessEntry { ace_type, flags, mask: 0, sid: String::new() });
            continue;
        }
        if usize::from(header.AceSize) < sid_offset + 8 {
            return Err(SecureDirError::Malformed);
        }
        // The SID has to end inside its entry: a header of 8 bytes, whose
        // second byte counts the sub-authorities of 4 bytes each that
        // follow it.
        // SAFETY: `AceSize` (checked above) covers the SID's header.
        let sub_authorities = unsafe { ace.cast::<u8>().add(sid_offset + 1).read() };
        if usize::from(header.AceSize) < sid_offset + 8 + 4 * usize::from(sub_authorities) {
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
        entries.push(AccessEntry { ace_type: header.AceType, flags: header.AceFlags, mask, sid });
    }
    Ok(Security { owner_sid, dacl: Some(entries) })
}

pub(super) fn check_kind(attributes: u32, directory: bool) -> Result<(), SecureDirError> {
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
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(path)
        .map_err(SecureDirError::Open)?;
    let attributes = file_info(&dir).map_err(SecureDirError::Open)?.attributes;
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

/// Confirms that `path`, the folder one of the app's folders sits in, is a
/// real directory (not a junction or link) that passes [`judge_parent`].
/// Read-only.
pub fn check_parent(path: &Path) -> Result<(), SecureDirError> {
    judge_parent(&dir_security(path)?)
}

/// Confirms that `path`, the folder the Start menu shortcut is written
/// into, is a real directory (not a junction or any other reparse point)
/// that passes [`judge_shortcut_folder`]. Read-only.
pub fn check_shortcut_folder(path: &Path) -> Result<(), SecureDirError> {
    judge_shortcut_folder(&dir_security(path)?)
}
