//! NVIDIA's information table (the "BIT") inside the PC-compatible image:
//! its header, its tokens, and the two tokens this build reads.
//!
//! The layout is NVIDIA's published one (open-gpu-doc, "BIOS Information
//! Table"). The header is found by its id and signature and proved by its
//! checksum. Tokens follow it. A token points at its data with a 16-bit
//! pointer that counts from the start of the PC-compatible image.
//!
//! Every function here takes the bytes of the PC-compatible image alone, so
//! nothing it reads can lie outside that image. Pure, and without `unsafe`:
//! every read is bounds-checked, the search is bounded by the image's
//! length, and a table holds 255 tokens at most because its count is one
//! byte.

use gt_core::decode::{read_u16_le, read_u32_le};

use super::WalkError;

/// Id of the token that holds the BIOS data.
pub const TOKEN_BIOS_DATA: u8 = 0x42;
/// Id of the token that holds the performance table pointers.
pub const TOKEN_PERFORMANCE: u8 = 0x50;
/// The most tokens one table can hold: its count is one byte.
pub const MAX_TOKENS: usize = 255;

/// What a header starts with: the id `0xB8FF`, then the signature `BIT\0`.
const HEADER_MARK: [u8; 6] = [0xFF, 0xB8, 0x42, 0x49, 0x54, 0x00];
// Fields of the header, counted from its start.
const HEADER_SIZE: usize = 8;
const TOKEN_SIZE: usize = 9;
const TOKEN_COUNT: usize = 10;
/// The documented header is this long, checksum byte included. A header
/// that says it is shorter cannot hold the fields above, and its checksum
/// would prove nothing.
const HEADER_MIN_BYTES: usize = 12;
/// The documented token is this long: id, data version, size, pointer.
const TOKEN_MIN_BYTES: usize = 6;
// Fields of a token, counted from its start.
const TOKEN_ID: usize = 0;
const TOKEN_DATA_VERSION: usize = 1;
const TOKEN_DATA_SIZE: usize = 2;
const TOKEN_DATA_POINTER: usize = 4;

/// The data version of both tokens that this build knows.
const KNOWN_DATA_VERSION: u8 = 2;
// BIOS data, version 2: the version and the OEM version byte.
const BIOS_VERSION: usize = 0;
const BIOS_OEM_VERSION: usize = 4;
const BIOS_DATA_MIN_BYTES: u16 = 5;
// Performance pointers, version 2: the Power Policy Table pointer.
const POWER_POLICY_TABLE_POINTER: usize = 0x2C;
const PERFORMANCE_DATA_MIN_BYTES: u16 = 0x30;

/// One token of the information table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    /// What the token is about.
    pub id: u8,
    /// Version of the data it points at.
    pub data_version: u8,
    /// Size of that data in bytes.
    pub data_size: u16,
    /// Where that data is, counted from the start of the PC-compatible
    /// image. Zero means that there is none.
    pub data_pointer: u16,
}

/// The information table of a PC-compatible image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InformationTable {
    /// Where its header starts, counted from the start of the
    /// PC-compatible image.
    pub header_offset: usize,
    /// Size of the header in bytes, as the header gives it.
    pub header_bytes: u8,
    /// Size of one token in bytes, as the header gives it.
    pub token_bytes: u8,
    /// The tokens, in table order.
    pub tokens: Vec<Token>,
}

impl InformationTable {
    /// The first token with `id`.
    pub fn token(&self, id: u8) -> Option<&Token> {
        self.tokens.iter().find(|token| token.id == id)
    }
}

/// True when `candidate` starts with a header whose bytes, as many as the
/// header says it has, sum to zero modulo 256.
fn checksum_holds(candidate: &[u8]) -> bool {
    let Some(size) = candidate.get(HEADER_SIZE).map(|size| usize::from(*size)) else {
        return false;
    };
    if size < HEADER_MIN_BYTES {
        return false;
    }
    let Some(header) = candidate.get(..size) else {
        return false;
    };
    header.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)) == 0
}

/// Finds the one header in `image`, the bytes of the PC-compatible image:
/// the place that starts with the id and the signature and whose checksum
/// holds. No such place, or more than one, is refused.
fn find_header(image: &[u8]) -> Result<usize, WalkError> {
    let marks = image.windows(HEADER_MARK.len()).enumerate();
    let marked = marks.filter(|(_, window)| *window == HEADER_MARK).map(|(at, _)| at);
    let (mut signatures, mut passing, mut first) = (0usize, 0usize, None);
    for at in marked {
        signatures += 1;
        if image.get(at..).is_some_and(checksum_holds) {
            passing += 1;
            first = first.or(Some(at));
        }
    }
    match (first, passing) {
        (Some(at), 1) => Ok(at),
        (Some(_), _) => Err(WalkError::SeveralInformationTables { count: passing }),
        (None, _) => Err(WalkError::NoInformationTable { signatures }),
    }
}

/// Reads the token that starts at `at`.
fn token_at(image: &[u8], at: usize) -> Option<Token> {
    let token = image.get(at..)?.get(..TOKEN_MIN_BYTES)?;
    Some(Token {
        id: *token.get(TOKEN_ID)?,
        data_version: *token.get(TOKEN_DATA_VERSION)?,
        data_size: read_u16_le(token, TOKEN_DATA_SIZE)?,
        data_pointer: read_u16_le(token, TOKEN_DATA_POINTER)?,
    })
}

/// Finds the information table in `image`, the bytes of the PC-compatible
/// image, and reads its tokens. Every token has to lie inside the image.
pub fn find_table(image: &[u8]) -> Result<InformationTable, WalkError> {
    let header_offset = find_header(image)?;
    let cut_short = WalkError::InformationTableCutShort { header_offset };
    // The header passed its checksum, so all three are there; a miss would
    // still only be refused.
    let byte = |field: usize| {
        let read = header_offset.checked_add(field).and_then(|at| image.get(at));
        read.copied().ok_or_else(|| cut_short.clone())
    };
    let (header_bytes, token_bytes, count) = (byte(HEADER_SIZE)?, byte(TOKEN_SIZE)?, byte(TOKEN_COUNT)?);
    if usize::from(token_bytes) < TOKEN_MIN_BYTES {
        return Err(WalkError::TokenSizeTooSmall { token_bytes });
    }
    // The header lies inside the image, so its end is a number that fits.
    let first = header_offset.saturating_add(usize::from(header_bytes));
    let mut tokens = Vec::with_capacity(usize::from(count));
    for place in (0..usize::from(count)).take(MAX_TOKENS) {
        let at = first.saturating_add(place * usize::from(token_bytes));
        tokens.push(token_at(image, at).ok_or_else(|| cut_short.clone())?);
    }
    Ok(InformationTable { header_offset, header_bytes, token_bytes, tokens })
}

/// The data of the first token with `id`, as far as this build reads it:
/// `needed` bytes at the token's pointer. The token has to be of the data
/// version this build knows, point somewhere, say that it holds at least
/// `needed` bytes, and have them inside the image. `what` names the data in
/// the reason it is refused with.
fn token_data<'a>(
    image: &'a [u8],
    table: &InformationTable,
    id: u8,
    needed: u16,
    what: &'static str,
) -> Result<&'a [u8], String> {
    let Some(token) = table.token(id) else {
        return Err(format!("its information table has no token for the {what}"));
    };
    if token.data_version != KNOWN_DATA_VERSION {
        return Err(format!(
            "its {what} is of version {}, and this build reads version {KNOWN_DATA_VERSION} only",
            token.data_version
        ));
    }
    if token.data_pointer == 0 {
        return Err(format!("its token for the {what} points at nothing"));
    }
    if token.data_size < needed {
        return Err(format!(
            "its {what} is {} bytes long, and {needed} bytes are needed",
            token.data_size
        ));
    }
    let start = usize::from(token.data_pointer);
    let data = image.get(start..).and_then(|rest| rest.get(..usize::from(needed)));
    data.ok_or_else(|| format!("its {what} lies outside the PC-compatible image"))
}

/// The firmware version as text, from the version and the OEM version byte:
/// the four bytes of the version, most significant first, then the OEM
/// byte, each as two uppercase hexadecimal digits, joined by dots.
pub fn version_text(version: u32, oem_version: u8) -> String {
    let [a, b, c, d] = version.to_be_bytes();
    format!("{a:02X}.{b:02X}.{c:02X}.{d:02X}.{oem_version:02X}")
}

/// The firmware version the image carries, from its BIOS data token, in the
/// form the driver reports it (for example `95.03.40.00.12`).
pub fn firmware_version(image: &[u8], table: &InformationTable) -> Result<String, WalkError> {
    let data = token_data(image, table, TOKEN_BIOS_DATA, BIOS_DATA_MIN_BYTES, "BIOS data")
        .map_err(WalkError::NoBiosData)?;
    let version = read_u32_le(data, BIOS_VERSION);
    let oem_version = data.get(BIOS_OEM_VERSION).copied();
    match (version, oem_version) {
        (Some(version), Some(oem_version)) => Ok(version_text(version, oem_version)),
        // `token_data` gave as many bytes as were asked for.
        _ => Err(WalkError::NoBiosData("its BIOS data is cut short".into())),
    }
}

/// The Power Policy Table pointer exactly as the performance token's data
/// holds it. It counts from the start of the PC-compatible image and may
/// point past that image's end. A pointer of zero is refused: the image
/// names no such table.
pub fn power_policy_table_pointer(image: &[u8], table: &InformationTable) -> Result<u32, WalkError> {
    let what = "performance data";
    let data = token_data(image, table, TOKEN_PERFORMANCE, PERFORMANCE_DATA_MIN_BYTES, what)
        .map_err(WalkError::NoPerformanceData)?;
    match read_u32_le(data, POWER_POLICY_TABLE_POINTER) {
        Some(0) => Err(WalkError::NoPolicyTable),
        Some(pointer) => Ok(pointer),
        // `token_data` gave as many bytes as were asked for.
        None => Err(WalkError::NoPerformanceData("its performance data is cut short".into())),
    }
}
