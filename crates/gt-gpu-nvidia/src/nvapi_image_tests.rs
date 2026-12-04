//! The firmware image read against fake functions in place of the
//! library's. Nothing here loads or calls the vendor's library.

use super::*;
use crate::nvapi::NvapiError;

/// What the fakes hand over: 666,624 bytes, as the read on the development
/// laptop did, numbered so that a shifted or cut copy shows.
const IMAGE_LEN: u32 = 666_624;

fn byte(at: usize) -> u8 {
    (at % 251) as u8
}

/// Checks what came in as the library does, then writes the image.
unsafe extern "C" fn library_like(gpu: RawGpu, params: *mut Params) -> i32 {
    if gpu.is_null() {
        return -101;
    }
    if params.is_null() {
        return -5;
    }
    // SAFETY: the test's caller passes its own live `Params`.
    let params = unsafe { &mut *params };
    if params.version != PARAMS_VERSION {
        return -9;
    }
    if params.size != BUFFER_LEN || params.buffer.is_null() {
        params.size = BUFFER_LEN;
        return -174;
    }
    for at in 0..IMAGE_LEN as usize {
        // SAFETY: the buffer is `BUFFER_LEN` bytes, as `size` said.
        unsafe { *params.buffer.add(at) = byte(at) };
    }
    params.size = IMAGE_LEN;
    0
}

/// Answers `STATUS` and writes `SIZE` into the size.
unsafe extern "C" fn answers<const STATUS: i32, const SIZE: u32>(
    _gpu: RawGpu,
    params: *mut Params,
) -> i32 {
    // SAFETY: the test's caller passes its own live `Params`.
    unsafe { (*params).size = SIZE };
    STATUS
}

fn gpu() -> RawGpu {
    std::ptr::NonNull::<u8>::dangling().as_ptr().cast()
}

#[test]
fn the_parameters_are_sixteen_bytes_with_the_version_the_size_and_the_buffer() {
    let mut buffer = [0u8; 4];
    let made = params(buffer.as_mut_ptr());
    assert_eq!(std::mem::size_of::<Params>(), 16);
    assert_eq!(made.version, 0x0002_0010);
    assert_eq!(made.size, 0xFA000);
    assert_eq!(made.size, 1_024_000);
    assert_eq!(made.buffer, buffer.as_mut_ptr());
    // The layout the library reads: version at 0, size at 4, pointer at 8.
    assert_eq!(std::mem::offset_of!(Params, version), 0);
    assert_eq!(std::mem::offset_of!(Params, size), 4);
    assert_eq!(std::mem::offset_of!(Params, buffer), 8);
}

#[test]
fn a_returned_length_of_0_or_above_the_buffer_is_refused_with_a_sentence() {
    assert_eq!(image_length(1), Ok(1));
    assert_eq!(image_length(666_624), Ok(666_624));
    assert_eq!(image_length(0xFA000), Ok(1_024_000));
    for size in [0, 0xFA001, u32::MAX] {
        let error = image_length(size).unwrap_err();
        assert_eq!(error, NvapiError::FirmwareImage(ImageReadError::BadLength(size)));
    }
    assert_eq!(
        image_length(0).unwrap_err().to_string(),
        "the driver answered the firmware image read with a length of 0 bytes, which is not \
         between 1 and 1,024,000, so nothing it handed over was used"
    );
}

#[test]
fn the_image_is_the_first_size_bytes_of_the_buffer() {
    // SAFETY: the fake has the read's signature and contract.
    let image = unsafe { call_read(library_like, gpu()) }.unwrap();
    assert_eq!(image.len(), IMAGE_LEN as usize);
    assert!(image.iter().enumerate().all(|(at, b)| *b == byte(at)));
}

#[test]
fn each_status_of_the_read_comes_back_as_its_error() {
    // SAFETY (every call below): the fakes have the read's signature and
    // contract, and write only the size.
    let too_long = unsafe { call_read(answers::<-174, 0xFA000>, gpu()) }.unwrap_err();
    assert_eq!(too_long, NvapiError::FirmwareImage(ImageReadError::TooLong));
    assert_eq!(
        too_long.to_string(),
        "the driver's firmware image is longer than the 1,024,000 bytes its read hands over, so \
         it was not read"
    );
    let not_supported = unsafe { call_read(answers::<-104, 0>, gpu()) }.unwrap_err();
    assert_eq!(not_supported, NvapiError::NotSupported);
    let version = unsafe { call_read(answers::<-9, 0>, gpu()) }.unwrap_err();
    assert_eq!(version, NvapiError::VersionRefused(READ_FIRMWARE_IMAGE_NAME));
    let not_initialised = unsafe { call_read(answers::<-4, 0>, gpu()) }.unwrap_err();
    assert_eq!(not_initialised, NvapiError::LibraryUnavailable);
    for (status, error) in [
        (-5, unsafe { call_read(answers::<-5, 0>, gpu()) }),
        (-101, unsafe { call_read(answers::<-101, 0>, gpu()) }),
        (-130, unsafe { call_read(answers::<-130, 0>, gpu()) }),
    ] {
        assert_eq!(error.unwrap_err(), NvapiError::Other(status));
    }
}

#[test]
fn a_success_with_a_length_that_cannot_be_is_not_believed() {
    // SAFETY: the fakes have the read's signature and contract.
    let none = unsafe { call_read(answers::<0, 0>, gpu()) }.unwrap_err();
    assert_eq!(none, NvapiError::FirmwareImage(ImageReadError::BadLength(0)));
    let over = unsafe { call_read(answers::<0, 0xFA001>, gpu()) }.unwrap_err();
    assert_eq!(over, NvapiError::FirmwareImage(ImageReadError::BadLength(0xFA001)));
    let whole = unsafe { call_read(answers::<0, 0xFA000>, gpu()) }.unwrap();
    assert_eq!(whole.len(), 1_024_000);
}
