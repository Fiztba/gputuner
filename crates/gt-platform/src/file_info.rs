//! What Windows says about an open file or folder: its attributes, identity,
//! number of names and size. Read-only, and always asked of a handle, so the
//! answer describes the very thing that was opened.
//!
//! References (Microsoft Learn):
//! - `GetFileInformationByHandle` and `BY_HANDLE_FILE_INFORMATION`: the
//!   volume serial number and the file index together identify a file on
//!   this computer; `nNumberOfLinks` counts its names (hard links).
//!   <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getfileinformationbyhandle>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/ns-fileapi-by_handle_file_information>

use std::fs::File;
use std::os::windows::io::AsRawHandle;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};

/// `FILE_ATTRIBUTE_DIRECTORY`.
pub(crate) const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
/// `FILE_ATTRIBUTE_REPARSE_POINT`: a junction, symbolic link or similar.
pub(crate) const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;

/// The facts read from an open handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileInfo {
    /// The `FILE_ATTRIBUTE_*` bits.
    pub attributes: u32,
    /// Serial number of the volume the file is on.
    pub volume_serial: u32,
    /// The file's index on that volume.
    pub index: u64,
    /// How many names (hard links) the file has.
    pub links: u32,
    /// Size in bytes.
    pub size: u64,
}

impl FileInfo {
    /// Whether two handles are open on the same file or folder.
    pub(crate) fn same_identity(&self, other: &Self) -> bool {
        self.volume_serial == other.volume_serial && self.index == other.index
    }
}

/// Turns a `windows` crate error into the `std::io::Error` of the same
/// Windows error code, so that `kind()` works on it.
pub(crate) fn io_error(error: &windows::core::Error) -> std::io::Error {
    let code = error.code().0 as u32;
    // An HRESULT made from a Win32 error code is 0x8007xxxx.
    if code & 0xffff_0000 == 0x8007_0000 {
        std::io::Error::from_raw_os_error((code & 0xffff) as i32)
    } else {
        std::io::Error::other(error.message())
    }
}

/// Reads the facts about `file` from its handle.
pub(crate) fn file_info(file: &File) -> std::io::Result<FileInfo> {
    let mut raw = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle belongs to `file`, which is borrowed for the whole
    // call, and `raw` is a writable structure of the type the call fills.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut raw) }
        .map_err(|e| io_error(&e))?;
    Ok(FileInfo {
        attributes: raw.dwFileAttributes,
        volume_serial: raw.dwVolumeSerialNumber,
        index: (u64::from(raw.nFileIndexHigh) << 32) | u64::from(raw.nFileIndexLow),
        links: raw.nNumberOfLinks,
        size: (u64::from(raw.nFileSizeHigh) << 32) | u64::from(raw.nFileSizeLow),
    })
}
