//! The file check: judging a file on its open handle, so the answer
//! describes the very file that is then read or written. Read-only.
//!
//! A file is opened without following a link (`FILE_FLAG_OPEN_REPARSE_POINT`)
//! and at the identification security level: if the name leads to a named
//! pipe after all, its server learns who the caller is but cannot act as it.
//!
//! References (Microsoft Learn):
//! - `GetFileType`: `FILE_TYPE_DISK` is a file on a disk; pipes and devices
//!   answer otherwise.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getfiletype>
//! - `GetFileInformationByHandle`: attributes, size, number of links.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getfileinformationbyhandle>
//! - `SECURITY_SQOS_PRESENT`, `SECURITY_IDENTIFICATION` (std's
//!   `security_qos_flags` adds the first).
//!   <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew>
//!   <https://learn.microsoft.com/en-us/windows/win32/secauthz/impersonation-levels>
//! - File access rights (`FILE_APPEND_DATA`) and share modes.
//!   <https://learn.microsoft.com/en-us/windows/win32/fileio/file-access-rights-constants>

use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{GetFileType, FILE_TYPE_DISK};

use super::check::{
    check_kind, judge_dacl, judge_owner, read_security, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, READ_CONTROL, SECURITY_IDENTIFICATION,
};
use super::{SecureDirError, Security, Trust};
use crate::file_info::file_info;

// Values from the Microsoft Learn pages listed above.
const FILE_APPEND_DATA: u32 = 0x0000_0004;
const SYNCHRONIZE: u32 = 0x0010_0000;
const FILE_SHARE_READ: u32 = 0x0000_0001;
const FILE_SHARE_WRITE: u32 = 0x0000_0002;
const FILE_SHARE_DELETE: u32 = 0x0000_0004;

/// The file check, on an open handle (which needs `READ_CONTROL`): a plain
/// file on a disk (not a pipe, device, directory, junction or link), with
/// exactly one name (no further hard links), owned by an account in `trust`,
/// that no other account can write. Returns the file's size in bytes.
pub fn check_open_file(file: &File, trust: &Trust) -> Result<u64, SecureDirError> {
    judge_open_file(file, trust, false)
}

/// [`check_open_file`], with the rule about a single name left out when
/// `further_names` is true.
fn judge_open_file(file: &File, trust: &Trust, further_names: bool) -> Result<u64, SecureDirError> {
    judge_open_handle(file, trust, further_names).map(|(size, _)| size)
}

/// [`judge_open_file`], returning the owner and DACL the judgement was made
/// on along with the size, so that a caller can act on exactly what was
/// judged.
pub(super) fn judge_open_handle(
    file: &File,
    trust: &Trust,
    further_names: bool,
) -> Result<(u64, Security), SecureDirError> {
    let handle = HANDLE(file.as_raw_handle());
    // First of all, and before anything is asked that a pipe could stall.
    // SAFETY: the handle belongs to `file`, borrowed for the whole call.
    if unsafe { GetFileType(handle) } != FILE_TYPE_DISK {
        return Err(SecureDirError::WrongKind { expected: "file" });
    }
    let info = file_info(file).map_err(SecureDirError::Open)?;
    check_kind(info.attributes, false)?;
    if info.links != 1 && !further_names {
        return Err(SecureDirError::HardLinks { count: info.links });
    }
    let security = read_security(handle)?;
    judge_owner(&security, trust)?;
    judge_dacl(&security, trust)?;
    Ok((info.size, security))
}

/// Opens the file at `path` for reading, without following a link and at
/// the identification security level, runs [`check_open_file`] on the
/// handle, and returns the file with its size in bytes. The outer error is
/// the open itself failing (for example the file not being there). The
/// caller must have checked the folder with [`super::check_dir`].
pub fn open_trusted_file(
    path: &Path,
    trust: &Trust,
) -> std::io::Result<Result<(File, u64), SecureDirError>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(path)?;
    Ok(check_open_file(&file, trust).map(|size| (file, size)))
}

/// The file check for a path: opens `path` without following a link, asking
/// only for the right to read its attributes and security (so a file that
/// is in use, or whose contents the caller may not read, can still be
/// judged), runs [`check_open_file`], and returns the size in bytes. A file
/// that is not there is [`SecureDirError::Open`]; see
/// [`SecureDirError::is_not_found`]. Read-only.
pub fn check_file(path: &Path, trust: &Trust) -> Result<u64, SecureDirError> {
    let file = OpenOptions::new()
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(path)
        .map_err(SecureDirError::Open)?;
    check_open_file(&file, trust)
}

/// Reads the owner and DACL of the file at `path` itself (a link is opened,
/// not followed, and refused) after confirming it is not a folder. Asks
/// only for the rights to read its attributes and security, so a file
/// another program holds open without sharing can still be read. Read-only.
pub fn file_security(path: &Path) -> Result<Security, SecureDirError> {
    let file = OpenOptions::new()
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(path)
        .map_err(SecureDirError::Open)?;
    check_kind(file_info(&file).map_err(SecureDirError::Open)?.attributes, false)?;
    read_security(HANDLE(file.as_raw_handle()))
}

/// [`check_file`] for a file that is only read from a folder the caller has
/// checked with [`super::check_dir`] under the same `trust`: the folder
/// install runs from. Every rule of the file check applies but one: the file
/// may have further names (hard links). A second name does not let another
/// account change the file, because owner and DACL belong to the file and
/// not to a name; and nobody outside `trust` can add a name in a folder that
/// passed the check. Build tools give each program they produce a second
/// name, so the single-name rule would refuse every build folder. The rule
/// stays for files in the data and program folders. Read-only.
pub fn check_source_file(path: &Path, trust: &Trust) -> Result<u64, SecureDirError> {
    let file = OpenOptions::new()
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(path)
        .map_err(SecureDirError::Open)?;
    judge_open_file(&file, trust, true)
}

/// [`open_trusted_file`] under the rules of [`check_source_file`]: the file
/// may have further names. For reading a program from the folder install
/// runs from.
pub fn open_source_file(
    path: &Path,
    trust: &Trust,
) -> std::io::Result<Result<(File, u64), SecureDirError>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(path)?;
    Ok(judge_open_file(&file, trust, true).map(|size| (file, size)))
}

/// Opens the existing file at `path` for appending only, without following
/// a link and at the identification level. Every write through the handle
/// lands at the end of the file, so two handles appending at once do not
/// overwrite each other. Others may read, append to or rename the file
/// meanwhile. Nothing is created.
pub(super) fn open_for_append(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_APPEND_DATA | READ_CONTROL | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(path)
}
