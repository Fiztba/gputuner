//! Where the app's folders are. Nothing here creates a folder, and nothing
//! here reads an environment variable: an unprivileged process can change
//! the environment of a later elevated one, so a path taken from it could
//! send the service or install anywhere.
//!
//! - The data folder is `\ProgramData\GPUTuner2` on the volume of the
//!   Windows directory. The known-folder API is not used for it, because
//!   Windows expands `%SystemDrive%` from the caller's environment when it
//!   answers for ProgramData. The old app's folders are found the same way.
//! - The program folder is `GPUTuner2` under the known folder
//!   `FOLDERID_ProgramFiles`, whose location Windows keeps as a literal.
//! - The folder each of them sits in must pass
//!   [`secure_dir::check_parent`]. Otherwise the path is refused.
//!
//! A path that cannot be resolved is an error, never a fallback.
//!
//! References (Microsoft Learn):
//! - `GetSystemWindowsDirectoryW`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-getsystemwindowsdirectoryw>
//! - `SHGetKnownFolderPath`; the string is freed with `CoTaskMemFree`
//!   whether the call succeeds or not.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/shlobj_core/nf-shlobj_core-shgetknownfolderpath>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/combaseapi/nf-combaseapi-cotaskmemfree>
//! - `GetDriveTypeW`: `DRIVE_FIXED` is a disk inside this computer.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getdrivetypew>
//! - `FILE_FLAG_OPEN_REPARSE_POINT`, `FILE_FLAG_BACKUP_SEMANTICS`,
//!   `SECURITY_IDENTIFICATION`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew>

use std::fs::OpenOptions;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use windows::core::{GUID, HSTRING};
use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
use windows::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_ProgramFiles, SHGetKnownFolderPath, KF_FLAG_DEFAULT,
};

use crate::file_info::file_info;
use crate::secure_dir::{self, SecureDirError};
use crate::{DATA_DIR_NAME, PROGRAM_DIR_NAME};

/// Folders owned by the old app. This app never writes under them.
pub const LEGACY_DIR_NAMES: [&str; 2] = ["GPUTuner", "NvVoltApp"];

/// Name of the machine-wide data root on the Windows volume.
const MACHINE_ROOT_NAME: &str = "ProgramData";

// Values from the Microsoft Learn pages listed above.
const DRIVE_FIXED: u32 = 3;
const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;

/// Why a folder's path could not be given.
#[derive(Debug, thiserror::Error)]
pub enum DirsError {
    /// A Windows API call failed.
    #[error("{call} failed with code {code:#010x}")]
    Api {
        /// Name of the failing function.
        call: &'static str,
        /// HRESULT of the failure.
        code: u32,
    },
    /// Windows named a folder that is not on a disk of this computer.
    #[error("Windows gave '{path}' as the {what}, which is not a folder on a local drive")]
    NotLocalDrive {
        /// Which folder was asked for.
        what: &'static str,
        /// What Windows answered.
        path: String,
    },
    /// The folder the result would sit in fails [`secure_dir::check_parent`].
    #[error("the folder {} cannot be used ({source})", .path.display())]
    Parent {
        /// The folder that was judged.
        path: PathBuf,
        /// What is wrong with it.
        source: SecureDirError,
    },
}

/// The root of the drive `path` is on (`X:\`), when `path` starts with a
/// drive letter, a colon and a backslash. Pure.
fn volume_root(path: &str) -> Option<String> {
    let mut chars = path.chars();
    let letter = chars.next().filter(char::is_ascii_alphabetic)?;
    (chars.next() == Some(':') && chars.next() == Some('\\')).then(|| format!("{letter}:\\"))
}

/// Whether `path` is a plain absolute path on a drive letter: `X:\` followed
/// by ordinary folder names. No device or network form, no `.` or `..`, no
/// second colon, no wildcard or control character. Pure.
fn is_drive_path(path: &str) -> bool {
    let Some(root) = volume_root(path) else {
        return false;
    };
    let rest = &path[root.len()..];
    let plain = |name: &str| {
        !matches!(name, "" | "." | "..")
            && !name.chars().any(|c| c.is_control() || r#"/:*?"<>|"#.contains(c))
    };
    rest.is_empty() || rest.strip_suffix('\\').unwrap_or(rest).split('\\').all(plain)
}

/// The root (`X:\`) of the volume Windows itself is installed on, from
/// `GetSystemWindowsDirectoryW`, which does not consult the environment.
fn windows_volume() -> Result<String, DirsError> {
    const CALL: &str = "GetSystemWindowsDirectoryW";
    const WHAT: &str = "Windows folder";
    let mut buffer = vec![0u16; 512];
    // Two passes: when the buffer is too small Windows returns the size it
    // needs, including the terminating NUL.
    for _ in 0..2 {
        // SAFETY: the slice is writable for its whole length, which is what
        // the binding passes as the buffer size.
        let len = unsafe { GetSystemWindowsDirectoryW(Some(&mut buffer)) } as usize;
        if len == 0 {
            let code = windows::core::Error::from_thread().code().0 as u32;
            return Err(DirsError::Api { call: CALL, code });
        }
        if len < buffer.len() {
            let path = String::from_utf16_lossy(&buffer[..len]);
            return match volume_root(&path) {
                Some(root) if is_drive_path(&path) => Ok(root),
                _ => Err(DirsError::NotLocalDrive { what: WHAT, path }),
            };
        }
        buffer = vec![0u16; len + 1];
    }
    Err(DirsError::NotLocalDrive { what: WHAT, path: String::new() })
}

/// `\ProgramData` on the Windows volume, after confirming that it passes
/// [`secure_dir::check_parent`].
fn machine_root() -> Result<PathBuf, DirsError> {
    let root = PathBuf::from(format!("{}{MACHINE_ROOT_NAME}", windows_volume()?));
    checked_parent(root)
}

fn checked_parent(path: PathBuf) -> Result<PathBuf, DirsError> {
    match secure_dir::check_parent(&path) {
        Ok(()) => Ok(path),
        Err(source) => Err(DirsError::Parent { path, source }),
    }
}

/// The data folder, `\ProgramData\GPUTuner2` on the Windows volume:
/// baseline, machine settings and the service log. The folder itself may not
/// exist yet and is not judged here (see [`secure_dir::check_dir`]); the
/// folder it sits in is, and a failure there is an error.
pub fn machine_data_dir() -> Result<PathBuf, DirsError> {
    Ok(machine_root()?.join(DATA_DIR_NAME))
}

/// The old app's two folders, for read-only lookups of its journal. They
/// may not exist, and each must pass the trust check before it is opened.
pub fn legacy_data_dirs() -> Result<Vec<PathBuf>, DirsError> {
    let root = machine_root()?;
    Ok(LEGACY_DIR_NAMES.iter().map(|name| root.join(name)).collect())
}

/// A folder as the known-folder API gives it; `what` names it in an error.
fn known_folder(id: &GUID, what: &'static str) -> Result<String, DirsError> {
    const CALL: &str = "SHGetKnownFolderPath";
    // SAFETY: the folder id outlives the call; no token means the current
    // user, and the call hands back one allocation or an error.
    let text = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }
        .map_err(|e| DirsError::Api { call: CALL, code: e.code().0 as u32 })?;
    // SAFETY: on success the pointer is a NUL-terminated UTF-16 string that
    // stays allocated until the CoTaskMemFree below.
    let path = unsafe { text.to_string() };
    // SAFETY: the string was allocated by SHGetKnownFolderPath, which names
    // CoTaskMemFree as its release; it is freed once and not used again.
    unsafe { CoTaskMemFree(Some(text.0.cast_const().cast())) };
    path.map_err(|_| DirsError::NotLocalDrive { what, path: String::new() })
}

/// The folder of this Windows user's own choices, `GPUTuner2` in the local
/// application data. The programs that run with the user's rights keep
/// files there; the service never reads it.
pub fn user_data_dir() -> Result<PathBuf, DirsError> {
    let local = known_folder(&FOLDERID_LocalAppData, "local application data folder")?;
    Ok(PathBuf::from(local).join(DATA_DIR_NAME))
}

/// The program folder, `GPUTuner2` in the Program Files folder, where
/// install puts the two programs. The Program Files folder must be a plain
/// path on a disk of this computer and must pass
/// [`secure_dir::check_parent`]; the program folder itself may not exist yet
/// and is not judged here.
pub fn program_dir() -> Result<PathBuf, DirsError> {
    const WHAT: &str = "Program Files folder";
    let path = known_folder(&FOLDERID_ProgramFiles, WHAT)?;
    let refused = |path: String| DirsError::NotLocalDrive { what: WHAT, path };
    let Some(root) = volume_root(&path).filter(|_| is_drive_path(&path)) else {
        return Err(refused(path));
    };
    // The Windows volume is local by definition. Any other drive letter may
    // be a network or removable drive, which could answer anything.
    if !root.eq_ignore_ascii_case(&windows_volume()?) {
        // SAFETY: the argument is a NUL-terminated string that outlives the
        // call, which only reads it.
        let kind = unsafe { GetDriveTypeW(&HSTRING::from(root.as_str())) };
        if kind != DRIVE_FIXED {
            return Err(refused(path));
        }
    }
    Ok(checked_parent(PathBuf::from(path))?.join(PROGRAM_DIR_NAME))
}

/// The folders between `\ProgramData` and the all-users Start menu's
/// programs folder.
const START_MENU_LEVELS: [&str; 3] = ["Microsoft", "Windows", "Start Menu"];

/// Name of the all-users Start menu's programs folder, in `Start Menu`.
const START_MENU_PROGRAMS_NAME: &str = "Programs";

/// The all-users Start menu's programs folder, where install writes the
/// Start menu shortcut: `\ProgramData\Microsoft\Windows\Start Menu\Programs`
/// on the Windows volume, built from `\ProgramData` as the data folder's
/// path is (no known-folder API, no environment variable). Every level is
/// judged, read-only: `\ProgramData`, `Microsoft`, `Windows` and
/// `Start Menu` must pass [`secure_dir::check_parent`], so that no other
/// account can remove or swap the level below; `Programs` itself must pass
/// [`secure_dir::check_shortcut_folder`], which tolerates other accounts'
/// delete rights there and nothing else that changes it. A level that fails
/// is the error, with that level's path and the reason.
pub fn common_start_menu_programs() -> Result<PathBuf, DirsError> {
    let mut path = machine_root()?;
    for name in START_MENU_LEVELS {
        path = checked_parent(path.join(name))?;
    }
    let programs = path.join(START_MENU_PROGRAMS_NAME);
    match secure_dir::check_shortcut_folder(&programs) {
        Ok(()) => Ok(programs),
        Err(source) => Err(DirsError::Parent { path: programs, source }),
    }
}

/// Whether `a` and `b` are the same file or folder, judged by identity (the
/// volume serial number and the file index), not by the text of the paths:
/// another spelling, a short name or a path through a junction all lead to
/// the same identity. Both must exist. Each is opened without following a
/// link in its last component, so a link is compared as the link itself.
/// Read-only.
pub fn same_file(a: &Path, b: &Path) -> std::io::Result<bool> {
    let open = |path: &Path| {
        OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(path)
    };
    // Both stay open until the comparison is done: an index is only unique
    // among files that exist at the same time.
    let (first, second) = (open(a)?, open(b)?);
    Ok(file_info(&first)?.same_identity(&file_info(&second)?))
}

#[cfg(test)]
mod tests;
