//! Narrowing the access list of an entry of the program folder that is
//! already on disk, so that a machine installed by an earlier build ends up
//! with the lists a new install writes. The one place where this crate
//! changes the access list of something it did not create in the same call.
//!
//! The rule, for a folder ([`narrow_dir`]) or a file ([`narrow_file`]):
//!
//! - The entry itself is opened (a junction or link is opened, not
//!   followed) asking for `READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES`
//!   and nothing else. None of those joins sharing, so this open neither
//!   waits for nor blocks anyone who has the entry open.
//! - On that handle the same judgement is made as [`super::check_dir`] and
//!   [`super::check_open_file`] make: a real folder, or a plain disk file
//!   with one name; a trusted owner; a DACL that lets no other account
//!   write. What fails it is not changed (fail closed): its permissions are
//!   never reset, because whatever another account put there would then
//!   pass the check.
//! - Only then, on the same handle, the DACL read there is compared with
//!   the rule ([`grants_more`]) and replaced when, and only when, it grants
//!   an account outside the trust more than the rule does. It is never
//!   widened: a list that grants no more is left exactly as it is. The
//!   owner is never touched. The new DACL is protected (nothing inherited
//!   from the parent) and is exactly the one [`Trust::dacl_sddl`] gives a
//!   new folder or file of that kind.
//!
//! Which call writes the DACL. `SetSecurityInfo` and `SetNamedSecurityInfo`
//! propagate inheritable entries to the existing children of a folder
//! ("the system automatically propagates any inheritable access control
//! entries (ACEs) to existing child objects"), which would rewrite, by
//! path, the lists of what is inside. `SetKernelObjectSecurity` sets the
//! security descriptor of the one object behind the handle and does none of
//! that. Its page advises the higher-level functions for files because they
//! compute inherited entries from the parent and propagate them to the
//! children; here the list is protected, so there is nothing to take from
//! the parent, and the children are deliberately left alone. Only the DACL
//! is set (`DACL_SECURITY_INFORMATION`), which needs `WRITE_DAC` and leaves
//! the owner, group and SACL as they are. The tests show on real folders
//! that a child keeps its list (a protected one and an inheriting one
//! alike), that the folder's list reads back protected with exactly the
//! wanted entries, and that the owner is unchanged. They compare a child's
//! descriptor as stored (`GetKernelObjectSecurity`), because
//! `GetSecurityInfo` reports an entry inherited from a parent whose list
//! has since changed as the child's own, which looks like a change that the
//! file system did not make.
//!
//! References (Microsoft Learn):
//! - `SetKernelObjectSecurity`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/securitybaseapi/nf-securitybaseapi-setkernelobjectsecurity>
//! - `SetSecurityInfo`, its remark on propagation to existing children.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/aclapi/nf-aclapi-setsecurityinfo>
//! - `SECURITY_INFORMATION`: `DACL_SECURITY_INFORMATION` needs `WRITE_DAC`
//!   to set.
//!   <https://learn.microsoft.com/en-us/windows/win32/secauthz/security-information>
//! - The SDDL format (`D:P` is a protected DACL).
//!   <https://learn.microsoft.com/en-us/windows/win32/secauthz/security-descriptor-string-format>
//! - `CreateFileW`: `FILE_FLAG_OPEN_REPARSE_POINT`, `FILE_FLAG_BACKUP_SEMANTICS`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew>

use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::{SetKernelObjectSecurity, DACL_SECURITY_INFORMATION};

use super::check::{
    check_kind, judge_dacl, judge_owner, read_security, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, READ_CONTROL, SECURITY_IDENTIFICATION,
};
use super::create::Descriptor;
use super::file::judge_open_handle;
use super::{
    api_err, Kind, SecureDirError, Security, Trust, ACCESS_ALLOWED_ACE_TYPE,
    ACCESS_DENIED_ACE_TYPE, USERS_GROUP_SID, WRITE_RIGHTS,
};
use crate::file_info::file_info;

// Values from the Microsoft Learn pages listed above.
const WRITE_DAC: u32 = 0x0004_0000;
const FILE_SHARE_ALL: u32 = 0x0000_0001 | 0x0000_0002 | 0x0000_0004;

/// Whether the DACL in `security` grants an account outside `trust` more
/// than the rule for a folder (`directory`) or file of `kind` does: an allow
/// entry for an account the rule names with a right beyond the rule's mask
/// or an `AceFlags` bit the rule's entry does not have (inheritance, or the
/// mark of an entry inherited from the parent), or any allow entry for an
/// account outside the trust that the rule does not name. Deny entries take
/// rights away and never count. A missing DACL, or an entry of a kind that
/// is not understood, counts as more (the trust judgement refuses both
/// before this is asked). Pure.
pub fn grants_more(security: &Security, trust: &Trust, kind: Kind, directory: bool) -> bool {
    let Some(entries) = &security.dacl else {
        return true;
    };
    entries.iter().any(|entry| match entry.ace_type {
        ACCESS_DENIED_ACE_TYPE => false,
        ACCESS_ALLOWED_ACE_TYPE if trust.is_trusted(&entry.sid) => false,
        ACCESS_ALLOWED_ACE_TYPE => match kind.users_entry(directory) {
            Some((mask, flags)) if entry.sid == USERS_GROUP_SID => {
                entry.mask & !mask != 0 || entry.flags & !flags != 0
            }
            _ => true,
        },
        _ => true,
    })
}

/// Opens the entry at `path` itself, not following a link, for reading its
/// attributes and its security and writing its DACL, at the identification
/// security level. Nothing asked for joins sharing; every kind of sharing is
/// offered all the same.
fn open_itself(path: &Path, directory: bool) -> Result<File, SecureDirError> {
    let mut flags = FILE_FLAG_OPEN_REPARSE_POINT;
    if directory {
        flags |= FILE_FLAG_BACKUP_SEMANTICS;
    }
    OpenOptions::new()
        .access_mode(READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_ALL)
        .custom_flags(flags)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(path)
        .map_err(SecureDirError::Open)
}

/// Compares the judged `security` of the entry behind `file` with the rule
/// and, when it grants more, sets the rule's protected DACL on that handle.
/// `true` when the DACL was replaced.
fn narrow_judged(
    file: &File,
    security: &Security,
    trust: &Trust,
    kind: Kind,
    directory: bool,
) -> Result<bool, SecureDirError> {
    if !grants_more(security, trust, kind, directory) {
        return Ok(false);
    }
    // The rule's entries leave every write right to the trusted accounts.
    debug_assert!(kind.users_entry(directory).is_none_or(|(mask, _)| mask & WRITE_RIGHTS == 0));
    let descriptor = Descriptor::from_sddl(&trust.dacl_sddl(kind, directory))?;
    // SAFETY: the handle belongs to `file`, which outlives the call and was
    // opened with WRITE_DAC; the descriptor is a valid self-relative
    // security descriptor that stays allocated until `descriptor` drops,
    // after the call, which only reads it.
    unsafe {
        SetKernelObjectSecurity(
            HANDLE(file.as_raw_handle()),
            DACL_SECURITY_INFORMATION,
            descriptor.as_descriptor(),
        )
    }
    .map_err(|e| api_err("SetKernelObjectSecurity", &e))?;
    Ok(true)
}

/// Narrows the access list of the folder at `path` to the rule for a folder
/// of `kind`, in place, as the module describes. `true` when it was
/// replaced, `false` when it already granted no more than the rule. A folder
/// that fails the trust check is refused with the reason and not changed;
/// one that is not there is [`SecureDirError::Open`] (see
/// [`SecureDirError::is_not_found`]). The lists of what is inside are not
/// touched.
pub fn narrow_dir(path: &Path, trust: &Trust, kind: Kind) -> Result<bool, SecureDirError> {
    let dir = open_itself(path, true)?;
    let attributes = file_info(&dir).map_err(SecureDirError::Open)?.attributes;
    check_kind(attributes, true)?;
    let security = read_security(HANDLE(dir.as_raw_handle()))?;
    judge_owner(&security, trust)?;
    judge_dacl(&security, trust)?;
    narrow_judged(&dir, &security, trust, kind, true)
}

/// [`narrow_dir`] for the file at `path`, under the rule for a file of
/// `kind`, after the whole file check ([`super::check_open_file`]) on the
/// handle: a plain disk file with one name, a trusted owner, writable by no
/// other account. The caller must have checked the folder with
/// [`super::check_dir`].
pub fn narrow_file(path: &Path, trust: &Trust, kind: Kind) -> Result<bool, SecureDirError> {
    let file = open_itself(path, false)?;
    let (_, security) = judge_open_handle(&file, trust, false)?;
    narrow_judged(&file, &security, trust, kind, false)
}
