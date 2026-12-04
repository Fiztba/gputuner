//! The NVAPI call that hands over the driver's copy of the GPU's firmware
//! image ("Reading the firmware image through the vendor's library" in
//! `docs/ARCHITECTURE.md`).
//!
//! It is a read: it sets nothing in the driver. It does wake a sleeping GPU,
//! so it is made only when a user asks for it (rule 1 of "The service reads
//! the firmware image itself"); nothing in this crate calls it on its own.
//! [`PhysicalGpu::read_firmware_image`] is called by the backend's
//! `read_firmware_image`, for the engine's read, and by nothing else. The
//! tests drive [`call_read`] with fake functions in place of the library's;
//! one ignored test (`backend/ceiling/tests_machine_read.rs`) asks the real
//! driver, and runs only when somebody runs it on purpose.
//!
//! The call takes the GPU's handle and 16 bytes of parameters ([`Params`]):
//! a version word, a 32-bit size and a pointer to a buffer. The buffer must
//! be exactly [`BUFFER_LEN`] bytes and the size must say so going in. On
//! status 0 the library has written the image's real length into the size
//! and that many bytes into the buffer; the image is the first `size` bytes,
//! once [`image_length`] has accepted the size. Its other answers: -174 the
//! buffer is too small for the image, -104 not supported, -4 not
//! initialised, -5 no parameters, -9 another version word, -101 no handle,
//! -130 no memory.

use std::ffi::c_void;

use crate::nvapi::{map_status, Nvapi, NvapiError, NvapiResult, PhysicalGpu, RawGpu};

/// The function id of the read.
const ID_READ_FIRMWARE_IMAGE: u32 = 0xFC13_EE11;
/// The name used for it in errors.
pub const READ_FIRMWARE_IMAGE_NAME: &str = "firmware image read";
/// The version word of [`Params`].
pub const PARAMS_VERSION: u32 = 0x0002_0010;
/// The only buffer length the call takes, and the longest image it hands
/// over: 1,024,000 bytes.
pub const BUFFER_LEN: u32 = 0xFA000;
/// The answer that says the buffer is too small for the image.
const STATUS_BUFFER_TOO_SMALL: i32 = -174;
/// The answer to a version word the library does not know.
const STATUS_VERSION_REFUSED: i32 = -9;

/// The 16 bytes of parameters the call takes.
#[repr(C)]
#[derive(Debug)]
pub struct Params {
    /// [`PARAMS_VERSION`].
    pub version: u32,
    /// The buffer's length going in; the image's length coming out.
    pub size: u32,
    /// The buffer, [`BUFFER_LEN`] bytes.
    pub buffer: *mut u8,
}

const _: () = assert!(std::mem::size_of::<Params>() == 16);

/// Why an answer of the read is not believed, or what the library's own
/// answer means. Nothing of the image is used then. The texts are plain
/// sentences.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ImageReadError {
    /// Status -174: the image does not fit in the buffer the call takes.
    #[error(
        "the driver's firmware image is longer than the 1,024,000 bytes its read hands over, so \
         it was not read"
    )]
    TooLong,
    /// Status 0 with a length of 0 or above [`BUFFER_LEN`].
    #[error(
        "the driver answered the firmware image read with a length of {0} bytes, which is not \
         between 1 and 1,024,000, so nothing it handed over was used"
    )]
    BadLength(u32),
}

/// The parameters for a buffer at `buffer` of [`BUFFER_LEN`] bytes. Pure.
pub fn params(buffer: *mut u8) -> Params {
    Params { version: PARAMS_VERSION, size: BUFFER_LEN, buffer }
}

/// The image's length from the size the library wrote, once the call
/// answered 0: refused when 0 or above [`BUFFER_LEN`]. Pure.
pub fn image_length(size: u32) -> NvapiResult<usize> {
    if size == 0 || size > BUFFER_LEN {
        return Err(ImageReadError::BadLength(size).into());
    }
    Ok(size as usize)
}

/// What a status of the read means: -174 and -9 have their own errors here,
/// every other status is mapped as elsewhere ([`map_status`]). Pure.
fn read_status(status: i32) -> NvapiResult<()> {
    match status {
        STATUS_BUFFER_TOO_SMALL => Err(ImageReadError::TooLong.into()),
        STATUS_VERSION_REFUSED => Err(NvapiError::VersionRefused(READ_FIRMWARE_IMAGE_NAME)),
        other => map_status(other),
    }
}

/// The signature of the read: `int (hGpu, *mut Params)`.
pub(crate) type FnReadImage = unsafe extern "C" fn(RawGpu, *mut Params) -> i32;

/// Calls `read` for the GPU `gpu` with a fresh buffer and gives back the
/// image, the first `size` bytes of it. The one place the read is called;
/// the tests give it fake functions.
///
/// # Safety
///
/// `read` must be the library's read (or a function with its signature and
/// its contract: it writes at most `size` bytes into the buffer and an
/// unsigned length into `size`), and `gpu` a handle it accepts.
pub(crate) unsafe fn call_read(read: FnReadImage, gpu: RawGpu) -> NvapiResult<Vec<u8>> {
    let mut buffer = vec![0u8; BUFFER_LEN as usize];
    let mut params = params(buffer.as_mut_ptr());
    // SAFETY: by this function's contract `read` has the signature
    // `int (hGpu, *mut Params)` and `gpu` is a handle it accepts. `params`
    // is a live, writable 16-byte value whose layout is the library's
    // (`#[repr(C)]`, checked to be 16 bytes); its pointer is to `buffer`, a
    // live heap buffer of exactly `BUFFER_LEN` bytes, the length `size`
    // says, which the library writes inside. Both outlive the call, and
    // nothing else touches them during it.
    let status = unsafe { read(gpu, &mut params) };
    read_status(status)?;
    let length = image_length(params.size)?;
    buffer.truncate(length);
    Ok(buffer)
}

impl Nvapi {
    /// Whether this driver offers the firmware image read: `Ok` when it
    /// does, [`NvapiError::FunctionUnavailable`] when not. Only looks the
    /// id up in the library; nothing is called, and no GPU is asked.
    pub fn can_read_firmware_image(&self) -> NvapiResult<()> {
        self.resolve(ID_READ_FIRMWARE_IMAGE, READ_FIRMWARE_IMAGE_NAME).map(|_| ())
    }
}

impl PhysicalGpu<'_> {
    /// Reads the driver's copy of this GPU's firmware image. Sets nothing,
    /// but wakes a sleeping GPU: only the backend's `read_firmware_image`
    /// calls it, when a user asked for the read. A driver without the id
    /// answers [`NvapiError::FunctionUnavailable`].
    pub(crate) fn read_firmware_image(&self) -> NvapiResult<Vec<u8>> {
        let p = self.api.resolve(ID_READ_FIRMWARE_IMAGE, READ_FIRMWARE_IMAGE_NAME)?;
        // SAFETY: non-null; the id maps to `int (hGpu, *mut Params)`.
        let read: FnReadImage = unsafe { std::mem::transmute::<*mut c_void, FnReadImage>(p) };
        // SAFETY: `read` is the library's read, resolved just now through
        // this library, which stays loaded while `self` exists; the handle
        // came from enumeration on the same library.
        unsafe { call_read(read, self.raw) }
    }
}

#[cfg(test)]
#[path = "nvapi_image_tests.rs"]
mod tests;
