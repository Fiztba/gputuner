//! Windows' Compression API (LZMS, buffer mode), taken from `cabinet.dll`
//! loaded at run time, behind two small traits so that the payload's code
//! can be tested with any implementation.
//!
//! Every program of this crate takes the functions this way, the pack tool
//! included, so that `cabinet.dll` is in no import table of the crate.
//!
//! References (Microsoft Learn):
//! - The Compression API and its algorithms; LZMS for large data.
//!   <https://learn.microsoft.com/en-us/windows/win32/cmpapi/-compression-portal>
//! - Buffer mode: the compressed data carries what `Decompress` needs; a
//!   `Compress` call with no output buffer fails with
//!   `ERROR_INSUFFICIENT_BUFFER` and gives the size it needs.
//!   <https://learn.microsoft.com/en-us/windows/win32/cmpapi/using-the-compression-api-in-buffer-mode>
//! - `CreateCompressor`, `Compress`, `CloseCompressor`, `CreateDecompressor`,
//!   `Decompress`, `CloseDecompressor` (compressapi.h): each returns a
//!   `BOOL`, with the reason in `GetLastError`; the handles are pointers.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/compressapi/nf-compressapi-createcompressor>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/compressapi/nf-compressapi-compress>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/compressapi/nf-compressapi-closecompressor>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/compressapi/nf-compressapi-createdecompressor>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/compressapi/nf-compressapi-decompress>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/compressapi/nf-compressapi-closedecompressor>

use std::cell::Cell;
use std::ffi::{c_void, CStr};

use windows::core::BOOL;
use windows::Win32::Foundation::{GetLastError, ERROR_INSUFFICIENT_BUFFER};
use windows::Win32::Storage::Compression::COMPRESS_ALGORITHM_LZMS;

use crate::loader::{Library, DECOMPRESSION_LIBRARY};

/// Turns compressed pieces back into bytes.
pub trait Decompress {
    /// Decompresses `input` into `output`, which is as long as the piece
    /// was before compression; returns how many bytes were written.
    fn decompress(&self, input: &[u8], output: &mut [u8]) -> Result<usize, String>;
}

/// Compresses pieces.
pub trait Compress {
    /// Compresses `input` whole into a new buffer.
    fn compress(&self, input: &[u8]) -> Result<Vec<u8>, String>;
}

type CreateFn = unsafe extern "system" fn(u32, *const c_void, *mut *mut c_void) -> BOOL;
type CloseFn = unsafe extern "system" fn(*mut c_void) -> BOOL;
type ProcessFn = unsafe extern "system" fn(
    *mut c_void,
    *const c_void,
    usize,
    *mut c_void,
    usize,
    *mut usize,
) -> BOOL;

/// The names of the six functions, in the order [`Cabinet`] resolves them.
pub const CABINET_FUNCTIONS: [&CStr; 6] = [
    c"CreateDecompressor",
    c"Decompress",
    c"CloseDecompressor",
    c"CreateCompressor",
    c"Compress",
    c"CloseCompressor",
];

/// The Compression API from `cabinet.dll`, loaded from the system folder.
/// One compressor and one decompressor are made on first use and closed
/// when this is dropped. Not for use from two threads at once (the
/// handles are not), which the raw pointers inside already rule out.
pub struct Cabinet {
    library: Library,
    create_decompressor: CreateFn,
    decompress: ProcessFn,
    close_decompressor: CloseFn,
    create_compressor: CreateFn,
    compress: ProcessFn,
    close_compressor: CloseFn,
    decompressor: Cell<*mut c_void>,
    compressor: Cell<*mut c_void>,
}

/// What looking for each function of a library found, for the preview's
/// check: the library's path and, per function, whether it is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// The full path of the file that was loaded.
    pub path: Result<std::path::PathBuf, String>,
    /// Each function's name and whether it was found.
    pub functions: Vec<(String, bool)>,
}

impl Resolved {
    /// Whether every function was found.
    pub fn all_found(&self) -> bool {
        self.functions.iter().all(|(_, found)| *found)
    }
}

/// Loads `cabinet.dll` and reports each of [`CABINET_FUNCTIONS`], without
/// keeping anything. For the preview's check.
pub fn resolve_cabinet() -> Result<Resolved, String> {
    let library = Library::load_from_system(DECOMPRESSION_LIBRARY)?;
    let functions = CABINET_FUNCTIONS
        .iter()
        .map(|name| (name.to_string_lossy().into_owned(), library.symbol(name).is_some()))
        .collect();
    Ok(Resolved { path: library.path(), functions })
}

fn last_error(call: &str) -> String {
    // SAFETY: reads this thread's last-error value; no arguments.
    let code = unsafe { GetLastError() };
    format!("{call} failed with Windows error {}", code.0)
}

impl Cabinet {
    /// Loads `cabinet.dll` from the system folder and resolves the six
    /// functions. The library search must have been narrowed first.
    pub fn load() -> Result<Self, String> {
        let library = Library::load_from_system(DECOMPRESSION_LIBRARY)?;
        let find = |index: usize| {
            let name = CABINET_FUNCTIONS[index];
            library.symbol(name).ok_or_else(|| {
                format!("{DECOMPRESSION_LIBRARY} has no function {}", name.to_string_lossy())
            })
        };
        let pointers = [find(0)?, find(1)?, find(2)?, find(3)?, find(4)?, find(5)?];
        // SAFETY (all six): each address is the export of that name from
        // cabinet.dll, whose signature compressapi.h gives as the type it
        // is turned into here (`WINAPI` is the system calling convention;
        // `COMPRESSOR_HANDLE` and `DECOMPRESSOR_HANDLE` are pointers).
        unsafe {
            Ok(Self {
                create_decompressor: std::mem::transmute::<_, CreateFn>(pointers[0]),
                decompress: std::mem::transmute::<_, ProcessFn>(pointers[1]),
                close_decompressor: std::mem::transmute::<_, CloseFn>(pointers[2]),
                create_compressor: std::mem::transmute::<_, CreateFn>(pointers[3]),
                compress: std::mem::transmute::<_, ProcessFn>(pointers[4]),
                close_compressor: std::mem::transmute::<_, CloseFn>(pointers[5]),
                library,
                decompressor: Cell::new(std::ptr::null_mut()),
                compressor: Cell::new(std::ptr::null_mut()),
            })
        }
    }

    /// The loaded library, for its path.
    pub fn library(&self) -> &Library {
        &self.library
    }

    fn handle(&self, slot: &Cell<*mut c_void>, create: CreateFn, call: &str) -> Result<*mut c_void, String> {
        if slot.get().is_null() {
            let mut handle = std::ptr::null_mut();
            // SAFETY: LZMS is a documented algorithm; no allocation routines
            // (null) means the default ones; `handle` receives the handle.
            if !unsafe { create(COMPRESS_ALGORITHM_LZMS.0, std::ptr::null(), &mut handle) }.as_bool() {
                return Err(last_error(call));
            }
            slot.set(handle);
        }
        Ok(slot.get())
    }
}

impl Decompress for Cabinet {
    fn decompress(&self, input: &[u8], output: &mut [u8]) -> Result<usize, String> {
        let handle = self.handle(&self.decompressor, self.create_decompressor, "CreateDecompressor")?;
        let mut written = 0usize;
        // SAFETY: the handle is a live decompressor; `input` is readable and
        // `output` writable for the lengths passed; `written` is writable.
        let done = unsafe {
            (self.decompress)(
                handle,
                input.as_ptr().cast(),
                input.len(),
                output.as_mut_ptr().cast(),
                output.len(),
                &mut written,
            )
        };
        if !done.as_bool() {
            return Err(last_error("Decompress"));
        }
        Ok(written)
    }
}

impl Compress for Cabinet {
    fn compress(&self, input: &[u8]) -> Result<Vec<u8>, String> {
        let handle = self.handle(&self.compressor, self.create_compressor, "CreateCompressor")?;
        let mut needed = 0usize;
        // SAFETY: the handle is a live compressor; `input` is readable for
        // its length; no output buffer is given, so the call only reports
        // the size it needs in `needed`.
        let sized = unsafe {
            (self.compress)(
                handle,
                input.as_ptr().cast(),
                input.len(),
                std::ptr::null_mut(),
                0,
                &mut needed,
            )
        };
        if !sized.as_bool() {
            // SAFETY: reads this thread's last-error value.
            let code = unsafe { GetLastError() };
            if code != ERROR_INSUFFICIENT_BUFFER {
                return Err(format!("Compress failed with Windows error {}", code.0));
            }
        }
        let mut output = vec![0u8; needed];
        let mut written = 0usize;
        // SAFETY: as above, with `output` writable for its whole length.
        let done = unsafe {
            (self.compress)(
                handle,
                input.as_ptr().cast(),
                input.len(),
                output.as_mut_ptr().cast(),
                output.len(),
                &mut written,
            )
        };
        if !done.as_bool() {
            return Err(last_error("Compress"));
        }
        output.truncate(written);
        Ok(output)
    }
}

impl Drop for Cabinet {
    fn drop(&mut self) {
        // SAFETY: each handle is null or one this value created, closed
        // once, here.
        unsafe {
            if !self.decompressor.get().is_null() {
                let _ = (self.close_decompressor)(self.decompressor.get());
            }
            if !self.compressor.get().is_null() {
                let _ = (self.close_compressor)(self.compressor.get());
            }
        }
    }
}

/// A decompressor that always fails with the same reason: what the setup
/// uses when `cabinet.dll` could not be loaded, so that the failure is
/// said where the payload is first read.
pub struct Unavailable(pub String);

impl Decompress for Unavailable {
    fn decompress(&self, _input: &[u8], _output: &mut [u8]) -> Result<usize, String> {
        Err(self.0.clone())
    }
}
