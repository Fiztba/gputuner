//! Putting a firmware image together from the pieces of `put_firmware_image`
//! ("Sending an image" in `docs/ARCHITECTURE.md`). Pure: nothing here reads
//! or writes anything but memory.
//!
//! The bytes come from a client, so every size is checked before memory is
//! taken for it: the total against [`FIRMWARE_IMAGE_MAX_BYTES`], the piece
//! against [`FIRMWARE_PIECE_MAX_BYTES`] and against what is left of the
//! total, all from the length of the hexadecimal text before it is decoded.
//! A session holds at most one image in the making, and never more of it
//! than the client has sent.

use gt_core::{GpuId, FIRMWARE_IMAGE_MAX_BYTES};
use gt_ipc::methods::{PutFirmwareImageParams, FIRMWARE_PIECE_MAX_BYTES};

/// The number of hexadecimal digits of a SHA-256 hash.
const SHA256_DIGITS: usize = 64;

/// The firmware image a session is being sent: what its first piece said
/// about the whole file, and the bytes so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageInMaking {
    /// The GPU the image is for.
    pub gpu: GpuId,
    /// Size of the whole file, in bytes.
    pub total: usize,
    /// The SHA-256 the request named, in lowercase.
    pub sha256: String,
    /// The bytes received so far, in order.
    pub bytes: Vec<u8>,
}

/// What one accepted piece came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    /// More pieces are owed: how many bytes are held, of how many.
    Owed {
        /// Bytes held now.
        received: usize,
        /// Size of the whole file.
        total: usize,
    },
    /// That was the last piece: the whole file, not yet checked against
    /// its hash.
    Complete(ImageInMaking),
}

/// The value of one hexadecimal digit, either case.
fn digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Decodes hexadecimal text (either case, no separators) into bytes.
/// Fails with a sentence when the text has an odd number of characters or
/// holds anything but hexadecimal digits. The caller bounds the length.
pub fn decode_hex(text: &str) -> Result<Vec<u8>, String> {
    let raw = text.as_bytes();
    if raw.len() % 2 != 0 {
        return Err(format!(
            "`data_hex` has {} characters; hexadecimal text of whole bytes has an even number",
            raw.len()
        ));
    }
    let mut bytes = Vec::with_capacity(raw.len() / 2);
    for (index, pair) in raw.chunks_exact(2).enumerate() {
        match (digit(pair[0]), digit(pair[1])) {
            (Some(high), Some(low)) => bytes.push(high << 4 | low),
            _ => {
                return Err(format!(
                    "`data_hex` is not hexadecimal text: byte {index} of the piece is not two \
                     hexadecimal digits"
                ))
            }
        }
    }
    Ok(bytes)
}

/// Whether `text` is a SHA-256 hash as hexadecimal text: exactly 64
/// hexadecimal digits, either case.
pub fn is_sha256_hex(text: &str) -> bool {
    text.len() == SHA256_DIGITS && text.bytes().all(|byte| digit(byte).is_some())
}

/// Checks what a piece says about the whole file, and the piece's length
/// from its text, before anything is decoded or kept. Returns the size of
/// the whole file, the hash in lowercase and the length of the piece.
fn check_sizes(p: &PutFirmwareImageParams) -> Result<(usize, String, usize), String> {
    let total = usize::try_from(p.total_bytes).unwrap_or(usize::MAX);
    if total == 0 {
        return Err("the firmware image's size is 0 bytes; an image file is never empty".into());
    }
    if total > FIRMWARE_IMAGE_MAX_BYTES {
        return Err(format!(
            "the firmware image is {total} bytes long, more than the {FIRMWARE_IMAGE_MAX_BYTES} \
             bytes accepted"
        ));
    }
    if !is_sha256_hex(&p.sha256) {
        return Err(format!(
            "`sha256` must be the SHA-256 of the whole file as {SHA256_DIGITS} hexadecimal digits"
        ));
    }
    let digits = p.data_hex.len();
    if digits == 0 {
        return Err("the piece is empty; every piece carries at least one byte".into());
    }
    if digits % 2 != 0 {
        return Err(format!(
            "`data_hex` has {digits} characters; hexadecimal text of whole bytes has an even number"
        ));
    }
    let piece = digits / 2;
    if piece > FIRMWARE_PIECE_MAX_BYTES {
        return Err(format!(
            "the piece carries {piece} bytes, more than the {FIRMWARE_PIECE_MAX_BYTES} bytes one \
             piece may carry"
        ));
    }
    let offset = usize::try_from(p.offset).unwrap_or(usize::MAX);
    if offset.checked_add(piece).is_none_or(|end| end > total) {
        return Err(format!(
            "the piece of {piece} bytes at offset {offset} runs past the end of the {total}-byte \
             image"
        ));
    }
    Ok((total, p.sha256.to_ascii_lowercase(), piece))
}

/// Why a piece that does not start the image does not follow the image in
/// the making, or `None` when it does.
fn mismatch(
    held: Option<&ImageInMaking>,
    p: &PutFirmwareImageParams,
    total: usize,
    sha256: &str,
) -> Option<String> {
    let Some(held) = held else {
        return Some(
            "no firmware image is being sent on this connection; the first piece starts at \
             offset 0"
                .into(),
        );
    };
    if held.gpu != p.gpu {
        return Some("the piece names another GPU than the image being sent".into());
    }
    if held.total != total {
        return Some(format!(
            "the piece names a size of {total} bytes; the image being sent is {} bytes",
            held.total
        ));
    }
    if held.sha256 != sha256 {
        return Some("the piece names another SHA-256 than the image being sent".into());
    }
    let offset = usize::try_from(p.offset).unwrap_or(usize::MAX);
    if offset != held.bytes.len() {
        return Some(format!(
            "the piece starts at offset {offset}; the next piece must start at {}, where the \
             bytes received so far end",
            held.bytes.len()
        ));
    }
    None
}

/// Takes one piece into `making`, the session's image in the making.
///
/// A piece at offset 0 starts a new image, whatever was there. Any other
/// piece must name the same GPU, size and hash and start exactly where the
/// bytes so far end. On any refusal the sentence says why, and the image in
/// the making is dropped. With the last piece the whole file is returned
/// and `making` is left empty.
pub fn take_piece(
    making: &mut Option<ImageInMaking>,
    p: &PutFirmwareImageParams,
) -> Result<Piece, String> {
    // Dropped unless this piece carries it on.
    let held = making.take();
    let (total, sha256, _) = check_sizes(p)?;
    let mut image = if p.offset == 0 {
        drop(held);
        ImageInMaking { gpu: p.gpu.clone(), total, sha256, bytes: Vec::new() }
    } else {
        if let Some(why) = mismatch(held.as_ref(), p, total, &sha256) {
            return Err(why);
        }
        // `mismatch` is `None` only when an image is held.
        held.ok_or_else(|| "no firmware image is being sent on this connection".to_owned())?
    };
    // Bounded: `check_sizes` has seen the length of the text.
    let piece = decode_hex(&p.data_hex)?;
    image.bytes.extend_from_slice(&piece);
    if image.bytes.len() == image.total {
        return Ok(Piece::Complete(image));
    }
    let (received, total) = (image.bytes.len(), image.total);
    *making = Some(image);
    Ok(Piece::Owed { received, total })
}

#[cfg(test)]
mod tests;
