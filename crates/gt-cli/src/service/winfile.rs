//! The file operations install needs that `gt-platform` does not offer:
//! the lock file that is deleted when it is closed, moving a finished
//! program over the installed one, and looking whether an installed program
//! can be replaced at all. They act only inside the program folder, after
//! it passed the trust check.
//!
//! Sharing: an open that asks for `DELETE` is refused with a sharing
//! violation (error 32) while another handle on the file does not share
//! deletion and holds read, write or delete access; a file that cannot be
//! opened that way cannot be renamed or replaced either (`gt-platform`'s
//! `secure_dir` tests show the rule on real files).
//!
//! References (Microsoft Learn):
//! - `CreateFileW`: `CREATE_NEW` fails when anything of that name exists; a
//!   share mode of zero keeps every other open out; `FILE_FLAG_DELETE_ON_CLOSE`
//!   deletes the file when its last handle closes, also when the process
//!   dies; `FILE_FLAG_OPEN_REPARSE_POINT` keeps a link from being followed;
//!   the security descriptor is used only for a file the call creates;
//!   `OPEN_EXISTING` opens only what is there; `FILE_FLAG_BACKUP_SEMANTICS`
//!   is needed to open a folder; the share mode.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew>
//! - File access rights (`DELETE`).
//!   <https://learn.microsoft.com/en-us/windows/win32/fileio/file-access-rights-constants>
//! - `ConvertStringSecurityDescriptorToSecurityDescriptorW`: the descriptor
//!   is freed with `LocalFree`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/sddl/nf-sddl-convertstringsecuritydescriptortosecuritydescriptorw>
//! - `MoveFileExW`: `MOVEFILE_REPLACE_EXISTING` replaces a file;
//!   `MOVEFILE_WRITE_THROUGH` returns once the move is on disk. Without
//!   `MOVEFILE_COPY_ALLOWED` (never passed) nothing is ever copied, so the
//!   file keeps the security descriptor it was created with.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexw>

use std::fs::File;
use std::os::windows::io::FromRawHandle;
use std::path::Path;

use windows::core::HSTRING;
use windows::Win32::Foundation::{LocalFree, GENERIC_READ, GENERIC_WRITE, HLOCAL};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, MoveFileExW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_NONE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    OPEN_EXISTING, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};

/// Windows error 5: access denied. Also what replacing a program that is
/// running returns.
pub const ERROR_ACCESS_DENIED: u32 = 5;
/// Windows error 32: another process has the file open in a way that does
/// not allow this.
pub const ERROR_SHARING_VIOLATION: u32 = 32;
/// Windows error 80: the file exists.
pub const ERROR_FILE_EXISTS: u32 = 80;
/// Windows error 183: something of that name exists.
pub const ERROR_ALREADY_EXISTS: u32 = 183;

/// The Windows error code of a failed call: the low 16 bits when the
/// HRESULT wraps a Windows error, otherwise the HRESULT itself.
fn win32_code(error: &windows::core::Error) -> u32 {
    let hresult = error.code().0 as u32;
    if hresult & 0xffff_0000 == 0x8007_0000 {
        hresult & 0xffff
    } else {
        hresult
    }
}

/// A security descriptor built from SDDL, freed on drop.
struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    fn from_sddl(sddl: &str) -> Result<Self, u32> {
        let sddl = HSTRING::from(sddl);
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `sddl` is a NUL-terminated string that outlives the call,
        // and `descriptor` is a writable pointer that receives one
        // allocation, which `Drop` frees.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &sddl,
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .map_err(|e| win32_code(&e))?;
        Ok(Self(descriptor))
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        if !self.0 .0.is_null() {
            // SAFETY: the pointer came from
            // ConvertStringSecurityDescriptorToSecurityDescriptorW, which
            // names LocalFree as its release; it is freed exactly once.
            let _ = unsafe { LocalFree(Some(HLOCAL(self.0 .0))) };
        }
    }
}

/// Creates the lock file `path` new, with the security descriptor `sddl`
/// set in the creating call, no sharing, and deletion when the returned
/// handle closes (also when this process dies). Never opens a file that is
/// already there and never follows a link. The error is the Windows error
/// code; [`ERROR_FILE_EXISTS`], [`ERROR_SHARING_VIOLATION`] and (for a file
/// that is being deleted) [`ERROR_ACCESS_DENIED`] mean that another process
/// holds the lock.
pub fn create_lock(path: &Path, sddl: &str) -> Result<File, u32> {
    let descriptor = Descriptor::from_sddl(sddl)?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0 .0,
        bInheritHandle: false.into(),
    };
    let wide = HSTRING::from(path.as_os_str());
    let flags = FILE_ATTRIBUTE_NORMAL
        | FILE_FLAG_DELETE_ON_CLOSE
        | FILE_FLAG_OPEN_REPARSE_POINT
        | SECURITY_SQOS_PRESENT
        | SECURITY_IDENTIFICATION;
    // SAFETY: `wide` is NUL-terminated and `attributes` points at a security
    // descriptor that stays allocated until `descriptor` drops, after the
    // call.
    let handle = unsafe {
        CreateFileW(
            &wide,
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_NONE,
            Some(&attributes),
            CREATE_NEW,
            flags,
            None,
        )
    }
    .map_err(|e| win32_code(&e))?;
    // SAFETY: the handle was just returned by a successful CreateFileW, is
    // owned by nobody else, and is closed exactly once by the `File`.
    Ok(unsafe { File::from_raw_handle(handle.0) })
}

/// Moves the file `from` over `to` in the same folder, replacing a file
/// that is there, and returns once the move is on disk. Never copies. The
/// error is the Windows error code: [`ERROR_ACCESS_DENIED`] and
/// [`ERROR_SHARING_VIOLATION`] mean the file at `to` is in use.
pub fn move_over(from: &Path, to: &Path) -> Result<(), u32> {
    let (from, to) = (HSTRING::from(from.as_os_str()), HSTRING::from(to.as_os_str()));
    // SAFETY: both arguments are NUL-terminated strings that outlive the
    // call, which only reads them.
    unsafe { MoveFileExW(&from, &to, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) }
        .map_err(|e| win32_code(&e))
}

/// Whether a Windows error code from [`move_over`] or from removing a file
/// means "in use by a process". A program that is running answers 5, a
/// file another program has open answers 32.
pub fn is_in_use(code: u32) -> bool {
    matches!(code, ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)
}

/// Whether `error` is Windows error 32, a sharing violation: another
/// program has the file or folder open in a way that does not allow this.
pub fn is_sharing_violation(error: &std::io::Error) -> bool {
    error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32)
}

/// What a sharing violation on `path` means, said for what it is:
/// another program has it open in a way that keeps it from being
/// `kept_from` (a participle: "replaced", "listed", "removed"), and when it
/// is free again. One sentence each, ending with a full stop.
pub fn held_open(path: &Path, kept_from: &str) -> String {
    format!(
        "Another program has {} open in a way that keeps it from being {kept_from}. It is free \
         again when that program closes it or its user signs out.",
        path.display()
    )
}

/// Opens the file or folder `path` itself (a link is opened, not followed)
/// for `DELETE` access, sharing everything, and closes it again: whether it
/// could be renamed or replaced at this moment. Nothing is changed. The
/// error is the Windows error code; [`ERROR_SHARING_VIOLATION`] means
/// another program has it open without letting it be deleted or renamed.
pub fn try_open_for_delete(path: &Path) -> Result<(), u32> {
    const DELETE: u32 = 0x0001_0000;
    let wide = HSTRING::from(path.as_os_str());
    // SAFETY: `wide` is NUL-terminated and outlives the call; no security
    // attributes or template are passed. OPEN_EXISTING creates nothing.
    let handle = unsafe {
        CreateFileW(
            &wide,
            DELETE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT
                | FILE_FLAG_BACKUP_SEMANTICS
                | SECURITY_SQOS_PRESENT
                | SECURITY_IDENTIFICATION,
            None,
        )
    }
    .map_err(|e| win32_code(&e))?;
    // SAFETY: the handle was just returned by a successful CreateFileW, is
    // owned by nobody else, and is closed exactly once by the `File`.
    drop(unsafe { File::from_raw_handle(handle.0) });
    Ok(())
}

/// A Windows error code as text, with the system's own message.
pub fn describe(code: u32) -> String {
    match i32::try_from(code) {
        Ok(raw) => std::io::Error::from_raw_os_error(raw).to_string(),
        Err(_) => format!("Windows error {code:#010x}"),
    }
}
