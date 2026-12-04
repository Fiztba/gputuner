//! `gputuner override image <file>`: reads one firmware image file and
//! hands it over; and `gputuner override image` without a file, which asks
//! the service to read the image from the driver itself ([`read`]).
//!
//! The file is read once, whole, and refused before anything is sent when
//! it cannot be read, is empty, or is longer than
//! [`gt_core::FIRMWARE_IMAGE_MAX_BYTES`]. Through the service it goes in
//! pieces of at most [`FIRMWARE_PIECE_MAX_BYTES`] bytes, as hexadecimal
//! text, in order, on the one connection, each with the size of the whole
//! file and its SHA-256; the answer to the last piece is the override's
//! state. The in-process engine of `--direct` takes the bytes whole and
//! stores nothing ([`crate::source::Source::put_firmware_image`]).

use std::fs::File;
use std::io::Read as _;
use std::path::Path;

use gt_core::FIRMWARE_IMAGE_MAX_BYTES;
use gt_ipc::methods::FIRMWARE_PIECE_MAX_BYTES;
use gt_ipc::Method;
use serde_json::{json, Value};

use super::{state_of, text};
use crate::commands::pretty;
use crate::source::{CliError, Source, DIRECT};
use crate::tune::Gpu;

/// Reads the firmware image file at `path`, once and whole. A file that
/// cannot be read, that is empty, or that is longer than
/// [`FIRMWARE_IMAGE_MAX_BYTES`] is refused with a sentence that says so.
/// Never more than one byte beyond the limit is read.
pub(crate) fn load(path: &Path) -> Result<Vec<u8>, CliError> {
    let shown = path.display();
    let unreadable = |e: std::io::Error| {
        CliError::Image(format!("the firmware image file '{shown}' could not be read: {e}"))
    };
    let file = File::open(path).map_err(unreadable)?;
    let limit = u64::try_from(FIRMWARE_IMAGE_MAX_BYTES).unwrap_or(u64::MAX);
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes).map_err(unreadable)?;
    if bytes.is_empty() {
        return Err(CliError::Image(format!(
            "the file '{shown}' is empty, so it holds no firmware image"
        )));
    }
    if bytes.len() > FIRMWARE_IMAGE_MAX_BYTES {
        return Err(CliError::Image(format!(
            "the file '{shown}' is longer than a firmware image file may be: at most \
             {FIRMWARE_IMAGE_MAX_BYTES} bytes (2 MiB)"
        )));
    }
    Ok(bytes)
}

/// `bytes` as lowercase hexadecimal text.
pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    text
}

/// What the user is told when the service refuses `put_firmware_image`.
///
/// - `access_denied`: this account does not hold `override`; reported as
///   a terminal that is not elevated is (exit code 3).
/// - `invalid_params`: the service's sentence (an image that is not this
///   GPU's, for example), as it is.
/// - `unknown_method`: the installed service is older than this command.
/// - A connection lost before the last answer: whether the image was taken
///   is not known.
pub(crate) fn explain_put(error: CliError) -> CliError {
    match error {
        CliError::Service { method, code, .. } if code == "unknown_method" => {
            CliError::ImageServiceTooOld { method }
        }
        CliError::Service { code, message, .. } if code == "access_denied" => {
            CliError::OverrideNeedsElevation { command: super::IMAGE_COMMAND, said: Some(message) }
        }
        CliError::Service { code, message, .. } if code == "invalid_params" => {
            CliError::Refused(message)
        }
        CliError::Pipe(reason) => CliError::Pipe(format!(
            "{reason}. Whether the firmware image was taken is not known: 'gputuner override' \
             shows it"
        )),
        other => other,
    }
}

/// Sends `image` for `gpu` through `source` in pieces, and returns the
/// override's state from the answer to the last piece.
pub(crate) fn send_in_pieces<S: Source + ?Sized>(
    source: &mut S,
    gpu: &str,
    image: &[u8],
) -> Result<Value, CliError> {
    let sha256 = gt_platform::hash::sha256_hex(image).map_err(|e| {
        CliError::Image(format!("the firmware image's SHA-256 could not be computed: {e}"))
    })?;
    let total = u32::try_from(image.len())
        .map_err(|_| CliError::Image("the firmware image is too large to send".into()))?;
    let mut last = Value::Null;
    let mut offset: u32 = 0;
    for piece in image.chunks(FIRMWARE_PIECE_MAX_BYTES) {
        let params = json!({
            "gpu": gpu,
            "total_bytes": total,
            "offset": offset,
            "data_hex": hex(piece),
            "sha256": sha256,
        });
        last = source.call(Method::PutFirmwareImage, params).map_err(explain_put)?;
        // A piece is at most FIRMWARE_PIECE_MAX_BYTES, and the whole fits a u32.
        offset = offset.saturating_add(u32::try_from(piece.len()).unwrap_or(u32::MAX));
    }
    if !last["state"].is_object() {
        return Err(CliError::Data(
            "the service took every piece of the firmware image, but its last answer carries no \
             state; 'gputuner override' shows it"
                .into(),
        ));
    }
    Ok(last["state"].clone())
}

/// `override image <file>` for `gpu`: reads the file, hands it over and
/// prints what became of it, then the state.
pub(crate) fn run(
    source: &mut dyn Source,
    gpu: &Gpu,
    path: &Path,
    json: bool,
) -> Result<String, CliError> {
    let image = load(path)?;
    let state = source.put_firmware_image(&gpu.id, &image)?;
    let typed = state_of(&json!({ "state": state }), &gpu.id)?;
    if json {
        return Ok(pretty(&json!({ "gpus": [state] })));
    }
    Ok(text::taken(source.name() == DIRECT, &gpu.label(), &typed))
}

/// What the user is told when the service refuses `read_firmware_image`.
///
/// - `unknown_method`: the installed service is older than this command,
///   which is said; the file stays the way in.
/// - `access_denied`: this account does not hold `override`; reported as a
///   terminal that is not elevated is (exit code 3), as for the file.
/// - Any other refusal: `Not read: ` and the service's sentence, which ends
///   in the file as the other way in.
/// - A connection lost before the answer: whether the image was read is not
///   known.
pub(crate) fn explain_read_image(error: CliError) -> CliError {
    match error {
        CliError::Service { method, code, .. } if code == "unknown_method" => {
            CliError::ImageReadServiceTooOld { method }
        }
        CliError::Service { code, message, .. } if code == "access_denied" => {
            CliError::OverrideNeedsElevation { command: super::IMAGE_COMMAND, said: Some(message) }
        }
        CliError::Service { message, .. } => CliError::Refused(not_read(&message)),
        CliError::Pipe(reason) => CliError::Pipe(format!(
            "{reason}. Whether the firmware image was read is not known: 'gputuner override' \
             shows it"
        )),
        other => other,
    }
}

/// The line of a read the service refused or that failed. Pure.
pub(crate) fn not_read(said: &str) -> String {
    format!("Not read: {said}")
}

/// The first line of a read the service answered: what it read, or that it
/// read nothing because an image is held. Pure.
pub(crate) fn read_line(read: bool, state: &gt_core::OverrideState) -> String {
    match (&state.image, read) {
        (Some(image), true) => format!("Read from the driver: {} bytes.", image.bytes),
        (None, true) => "Read from the driver, but the state shows no image.".to_owned(),
        (_, false) => "A firmware image is already held; nothing was read.".to_owned(),
    }
}

/// `override image` without a file, for `gpu`: asks the service to read the
/// firmware image from the driver, then prints what came of it and the
/// state, as after a file was taken. Only the service reads it: `--direct`
/// never gets here.
pub(crate) fn read(source: &mut dyn Source, gpu: &Gpu, json: bool) -> Result<String, CliError> {
    let reply =
        source.call(Method::ReadFirmwareImage, json!({ "gpu": gpu.id })).map_err(explain_read_image)?;
    let typed = state_of(&reply, &gpu.id)?;
    let Some(read) = reply["read"].as_bool() else {
        return Err(CliError::Data(format!(
            "the answer to the firmware image read of {} does not say whether it read",
            gpu.id
        )));
    };
    if json {
        return Ok(pretty(&json!({ "gpus": [reply["state"].clone()], "read": read })));
    }
    let mut out = read_line(read, &typed);
    out.push('\n');
    out.push_str(&text::taken(false, &gpu.label(), &typed));
    Ok(out)
}
