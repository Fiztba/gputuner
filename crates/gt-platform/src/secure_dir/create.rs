//! Creating a folder or a file with its owner and a protected DACL in the
//! one call that creates it, so there is no moment at which it carries
//! permissions inherited from its parent.
//!
//! References (Microsoft Learn):
//! - `CreateDirectoryW`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createdirectoryw>
//! - `CreateFileW`: with `CREATE_NEW` the call fails when anything of that
//!   name exists, and the security descriptor is only used for a file the
//!   call creates. `FILE_FLAG_OPEN_REPARSE_POINT` keeps a link of that name
//!   from being followed to a file that does not exist yet.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew>
//! - `ConvertStringSecurityDescriptorToSecurityDescriptorW`: the descriptor
//!   is freed with `LocalFree`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/sddl/nf-sddl-convertstringsecuritydescriptortosecuritydescriptorw>

use std::fs::File;
use std::os::windows::io::FromRawHandle;
use std::path::Path;

use windows::core::{HRESULT, HSTRING};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, GENERIC_READ, GENERIC_WRITE,
    WIN32_ERROR,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    CreateDirectoryW, CreateFileW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_NONE, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};

use super::check::check_dir;
use super::file::check_open_file;
use super::{api_err, Kind, LocalMem, SecureDirError, Trust};

/// A security descriptor built from SDDL, kept allocated for as long as the
/// `SECURITY_ATTRIBUTES` made from it are in use.
pub(super) struct Descriptor(LocalMem);

impl Descriptor {
    pub(super) fn from_sddl(sddl: &str) -> Result<Self, SecureDirError> {
        let sddl = HSTRING::from(sddl);
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `sddl` is a NUL-terminated string that outlives the call
        // and `descriptor` is a writable pointer that receives the allocation.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &sddl,
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .map_err(|e| api_err("ConvertStringSecurityDescriptorToSecurityDescriptorW", &e))?;
        Ok(Self(LocalMem(descriptor.0)))
    }

    /// The descriptor itself, for a call that reads it. It must not
    /// outlive `self`.
    pub(super) fn as_descriptor(&self) -> PSECURITY_DESCRIPTOR {
        PSECURITY_DESCRIPTOR(self.0 .0)
    }

    /// Attributes that point at this descriptor. They must not outlive it.
    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0 .0,
            bInheritHandle: false.into(),
        }
    }
}

/// Creates the folder `path` with the security descriptor `sddl` in one
/// step. `true` when it was created, `false` when something of that name
/// was already there.
pub(super) fn create_dir_with_sddl(path: &Path, sddl: &str) -> Result<bool, SecureDirError> {
    let descriptor = Descriptor::from_sddl(sddl)?;
    let attributes = descriptor.attributes();
    let wide = HSTRING::from(path.as_os_str());
    // SAFETY: `wide` is NUL-terminated and `attributes` points at a security
    // descriptor that stays allocated until `descriptor` drops after the call.
    match unsafe { CreateDirectoryW(&wide, Some(&attributes)) } {
        Ok(()) => Ok(true),
        Err(e) if e.code() == HRESULT::from_win32(ERROR_ALREADY_EXISTS.0) => Ok(false),
        Err(e) => Err(api_err("CreateDirectoryW", &e)),
    }
}

/// Creates the folder `path` with the owner and the protected DACL that
/// `trust` gives a folder of `kind`, in a single step, so there is no moment
/// at which it carries inherited permissions. Returns `true` when it was
/// created and `false` when something of that name was already there (which
/// [`check_dir`] must then judge; [`ensure_dir`] does both). The parent must
/// exist. Fails for a caller that may not assign the owner, leaving nothing
/// behind.
pub fn create_protected_dir(path: &Path, trust: &Trust, kind: Kind) -> Result<bool, SecureDirError> {
    create_dir_with_sddl(path, &trust.dir_sddl(kind))
}

/// Makes sure the app's folder `path` is there and trusted: creates it
/// protected when it is missing (returning `true`), then always runs
/// [`check_dir`] on it, whether it was just made or found. Nothing else may
/// create the data folder or the program folder. A folder that is found and
/// fails the check is left exactly as it is.
pub fn ensure_dir(path: &Path, trust: &Trust, kind: Kind) -> Result<bool, SecureDirError> {
    let created = create_protected_dir(path, trust, kind)?;
    check_dir(path, trust)?;
    Ok(created)
}

/// Creates the file `path` new with the security descriptor `sddl`, with
/// read and write access and no sharing. Fails with
/// [`SecureDirError::AlreadyExists`] when anything of that name is there,
/// a link included.
pub(super) fn create_file_with_sddl(path: &Path, sddl: &str) -> Result<File, SecureDirError> {
    let descriptor = Descriptor::from_sddl(sddl)?;
    let attributes = descriptor.attributes();
    let wide = HSTRING::from(path.as_os_str());
    let flags = FILE_ATTRIBUTE_NORMAL
        | FILE_FLAG_OPEN_REPARSE_POINT
        | SECURITY_SQOS_PRESENT
        | SECURITY_IDENTIFICATION;
    // SAFETY: `wide` is NUL-terminated and `attributes` points at a security
    // descriptor that stays allocated until `descriptor` drops after the call.
    let created = unsafe {
        CreateFileW(
            &wide,
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_NONE,
            Some(&attributes),
            CREATE_NEW,
            flags,
            None,
        )
    };
    match created {
        // SAFETY: the handle was just returned by a successful CreateFileW,
        // is owned by nobody else, and is closed exactly once by the `File`.
        Ok(handle) => Ok(unsafe { File::from_raw_handle(handle.0) }),
        Err(e) => {
            let is = |code: WIN32_ERROR| e.code() == HRESULT::from_win32(code.0);
            // A folder (or junction) of that name is reported as "access
            // denied", which says less than is known: tell it apart by
            // looking at the name itself, without following a link.
            let taken = is(ERROR_FILE_EXISTS)
                || is(ERROR_ALREADY_EXISTS)
                || (is(ERROR_ACCESS_DENIED) && std::fs::symlink_metadata(path).is_ok());
            Err(if taken { SecureDirError::AlreadyExists } else { api_err("CreateFileW", &e) })
        }
    }
}

/// Creates the file `path` new, with the owner and the protected DACL that
/// `trust` gives a file in a folder of `kind`, set in the creating call.
/// The file is opened for reading and writing with no sharing. It never
/// opens something that already exists: a file, folder or link of that name
/// gives [`SecureDirError::AlreadyExists`]. The caller must have checked the
/// folder with [`check_dir`]. What was created is judged once more on the
/// handle; if a file system ignored the descriptor, the file is removed and
/// the failure returned.
pub fn create_new_file(path: &Path, trust: &Trust, kind: Kind) -> Result<File, SecureDirError> {
    let file = create_file_with_sddl(path, &trust.file_sddl(kind))?;
    match check_open_file(&file, trust) {
        Ok(_) => Ok(file),
        Err(refused) => {
            drop(file);
            // The name is the one this call created a moment ago.
            let _ = std::fs::remove_file(path);
            Err(refused)
        }
    }
}
