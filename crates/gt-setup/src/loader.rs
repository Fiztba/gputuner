//! The library search, narrowed to the system folder, and the two libraries
//! the setup loads at run time by name: the task dialog's (`comctl32.dll`)
//! and the decompression library (`cabinet.dll`).
//!
//! Neither is named in the setup's import table: Windows does not treat
//! them as known libraries, so a name in the table would be looked for
//! beside the setup first, before `main` runs, in a folder the person's own
//! account can write (Downloads). Loaded here, after the search has been
//! narrowed, they come from the system folder; `comctl32.dll` comes in
//! version 6 because the program's manifest names that version as a
//! dependency, and that redirection is applied before the search.
//!
//! References (Microsoft Learn):
//! - `SetDefaultDllDirectories` with `LOAD_LIBRARY_SEARCH_SYSTEM32`: from
//!   then on the process's libraries, and their dependencies, are looked
//!   for in the system folder only.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/libloaderapi/nf-libloaderapi-setdefaultdlldirectories>
//! - `LoadLibraryExW` with `LOAD_LIBRARY_SEARCH_SYSTEM32`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/libloaderapi/nf-libloaderapi-loadlibraryexw>
//! - The search order, and that side-by-side redirection by a manifest
//!   comes before it ("Factors that affect searching").
//!   <https://learn.microsoft.com/en-us/windows/win32/dlls/dynamic-link-library-search-order>
//! - `GetProcAddress`, `GetModuleFileNameW`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/libloaderapi/nf-libloaderapi-getprocaddress>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/libloaderapi/nf-libloaderapi-getmodulefilenamew>

use std::ffi::CStr;
use std::path::PathBuf;

use windows::core::{HSTRING, PCSTR};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetProcAddress, LoadLibraryExW, SetDefaultDllDirectories,
    LOAD_LIBRARY_SEARCH_SYSTEM32,
};

/// File name of the library that draws the task dialog.
pub const DIALOG_LIBRARY: &str = "comctl32.dll";

/// File name of the library that holds Windows' Compression API.
pub const DECOMPRESSION_LIBRARY: &str = "cabinet.dll";

/// Narrows the search for every library loaded from now on to the system
/// folder. The setup's step 1, the first thing its `main` does.
pub fn narrow_library_search() -> Result<(), String> {
    // SAFETY: a plain call with a documented flag value; it changes only
    // this process's search for libraries.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) }
        .map_err(|e| format!("SetDefaultDllDirectories failed with code {:#010x}", e.code().0))
}

/// A library loaded from the system folder. It stays loaded for the rest of
/// the process: the functions taken from it are kept in plain pointers.
#[derive(Debug)]
pub struct Library {
    name: &'static str,
    module: HMODULE,
}

impl Library {
    /// Loads `name` (a plain file name) from the system folder.
    pub fn load_from_system(name: &'static str) -> Result<Self, String> {
        let wide = HSTRING::from(name);
        // SAFETY: `wide` is a NUL-terminated file name that outlives the
        // call; no file handle is passed, as the function requires.
        let module = unsafe { LoadLibraryExW(&wide, None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
            .map_err(|e| format!("{name} could not be loaded: code {:#010x}", e.code().0))?;
        Ok(Self { name, module })
    }

    /// The library's file name as it was asked for.
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// The full path of the file Windows loaded.
    pub fn path(&self) -> Result<PathBuf, String> {
        let mut buffer = vec![0u16; 1024];
        for _ in 0..3 {
            // SAFETY: the module handle is a loaded library's; the slice is
            // writable for its whole length, which the binding passes.
            let len = unsafe { GetModuleFileNameW(Some(self.module), &mut buffer) } as usize;
            if len == 0 {
                return Err(format!("GetModuleFileNameW failed for {}", self.name));
            }
            // A result as long as the buffer means it was cut short.
            if len < buffer.len() {
                return Ok(PathBuf::from(String::from_utf16_lossy(&buffer[..len])));
            }
            buffer = vec![0u16; buffer.len() * 4];
        }
        Err(format!("the path of {} is too long", self.name))
    }

    /// The address of the exported function `symbol`, when there is one.
    /// The caller turns it into a function pointer of the type Microsoft's
    /// header gives that function.
    pub fn symbol(&self, symbol: &CStr) -> Option<unsafe extern "system" fn() -> isize> {
        // SAFETY: the module is loaded and `symbol` is a NUL-terminated
        // name that outlives the call.
        unsafe { GetProcAddress(self.module, PCSTR(symbol.as_ptr().cast())) }
    }
}
