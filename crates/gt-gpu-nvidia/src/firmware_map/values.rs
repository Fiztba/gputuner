//! The values in the GPU's driver key, decoded (`docs/ARCHITECTURE.md`,
//! "The mechanism"). The graphics driver reads binary values from the key
//! when it loads and applies each to its own copy of the firmware image. A
//! value is 14 bytes: five bytes of firmware version to match, or zeros for
//! any version; a 32-bit offset from the start of the PC-compatible image; a
//! length byte of 4; and the four bytes to put there.
//!
//! The encoder is the decoder's exact inverse: from a firmware version, an
//! offset and a value it gives the 14 bytes a value holds, and it names the
//! value at a position. It only makes bytes; nothing writes them.
//!
//! Pure. Nothing here reads or writes the registry: the bytes are handed in
//! by the caller. The backend writes values to the key only through its
//! override writes (`backend::ceiling`), which check them with this
//! decoder first.

use std::cmp::Ordering;

use gt_core::ceiling::{OverrideRecord, OverrideValue};
use gt_core::decode::read_u32_le;
use thiserror::Error;

use crate::backend::ROM_OVERRIDE_PREFIX;

/// Size of a value in the one form this build knows.
pub const VALUE_BYTES: usize = 14;
/// Size of its version field, which comes first.
const VERSION_BYTES: usize = 5;
/// Where its offset is: a little-endian `u32`.
const OFFSET_AT: usize = 5;
/// Where its length byte is.
const LENGTH_AT: usize = 9;
/// The one length this build knows: the value puts four bytes.
const LENGTH: u8 = 4;
/// Where those four bytes are.
const BYTES_AT: usize = 10;

/// Bytes as lowercase hexadecimal text, two digits each.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Decodes the data of one value. A value of exactly 14 bytes whose length
/// byte is 4 holds five bytes of firmware version (all zero means any
/// version), the offset, the length byte, and the four bytes to put there.
/// Anything else is `None`: what such a value does is not known.
pub fn decode_record(data: &[u8]) -> Option<OverrideRecord> {
    if data.len() != VALUE_BYTES || *data.get(LENGTH_AT)? != LENGTH {
        return None;
    }
    let version = data.get(..VERSION_BYTES)?;
    Some(OverrideRecord {
        version_hex: version.iter().any(|byte| *byte != 0).then(|| hex(version)),
        offset: read_u32_le(data, OFFSET_AT)?,
        value: read_u32_le(data, BYTES_AT)?,
    })
}

/// One value of the key as this app reports it: its name, its bytes as
/// lowercase hexadecimal text, and what it decodes to.
pub fn decode_value(name: impl Into<String>, data: &[u8]) -> OverrideValue {
    OverrideValue { name: name.into(), data_hex: hex(data), record: decode_record(data) }
}

/// The order of two value names: without regard to ASCII case, as the
/// registry treats names, and by the exact name where that says nothing.
pub(super) fn by_name(a: &str, b: &str) -> Ordering {
    let folded = |name: &str| name.to_ascii_lowercase();
    folded(a).cmp(&folded(b)).then_with(|| a.cmp(b))
}

/// Decodes the values found in a key, given as name and data, and returns
/// them sorted by name.
pub fn decode_values<N, D>(found: impl IntoIterator<Item = (N, D)>) -> Vec<OverrideValue>
where
    N: Into<String>,
    D: AsRef<[u8]>,
{
    let mut values: Vec<OverrideValue> =
        found.into_iter().map(|(name, data)| decode_value(name, data.as_ref())).collect();
    values.sort_by(|a, b| by_name(&a.name, &b.name));
    values
}

/// How many values can be named: `romOverride00` to `romOverride09`.
///
/// The names carry two digits after the prefix. Up to the tenth value they
/// read the same whether those digits count in decimal or in hexadecimal;
/// from the eleventh on the two readings name different values, so no name
/// is given there.
pub const OVERRIDE_NAMES: usize = 10;

/// Why no value could be encoded or named.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EncodeError {
    /// The firmware version is not five pairs of hexadecimal digits
    /// separated by dots.
    #[error(
        "the firmware version \"{0}\" is not five pairs of hexadecimal digits separated by dots, \
         so no override value can name it"
    )]
    NotAVersion(String),
    /// The firmware version is all zeros, which in a value means any
    /// version.
    #[error(
        "the firmware version {0} is all zeros, which would make an override value apply to any \
         firmware; GPUTuner only writes values that name the exact version"
    )]
    AnyVersion(String),
    /// The position is beyond the names there are.
    #[error(
        "an override value at position {0} cannot be named: there are names for {OVERRIDE_NAMES} \
         values at most"
    )]
    NoName(usize),
}

/// The five version bytes of a value for the firmware version `version`,
/// written pair by pair: "95.03.40.00.12" is `95 03 40 00 12`. Either case
/// of hexadecimal digit is accepted. Refused: anything that is not exactly
/// five pairs of hexadecimal digits separated by dots, and all zeros.
pub fn version_bytes(version: &str) -> Result<[u8; VERSION_BYTES], EncodeError> {
    let not_a_version = || EncodeError::NotAVersion(version.to_owned());
    let mut bytes = [0u8; VERSION_BYTES];
    let mut pairs = version.split('.');
    for byte in &mut bytes {
        let pair = pairs.next().ok_or_else(not_a_version)?;
        // `from_str_radix` alone would let a sign through.
        if pair.len() != 2 || !pair.bytes().all(|digit| digit.is_ascii_hexdigit()) {
            return Err(not_a_version());
        }
        *byte = u8::from_str_radix(pair, 16).map_err(|_| not_a_version())?;
    }
    if pairs.next().is_some() {
        return Err(not_a_version());
    }
    if bytes.iter().all(|byte| *byte == 0) {
        return Err(EncodeError::AnyVersion(version.to_owned()));
    }
    Ok(bytes)
}

/// The 14 bytes of a value that puts `value` at `offset` of the image of
/// firmware version `version`: the five version bytes, the offset as a
/// little-endian `u32`, the length byte 4, and `value` as a little-endian
/// `u32`. [`decode_record`] gives back exactly these three. The version is
/// refused as [`version_bytes`] refuses it. Pure: the bytes are only made.
pub fn encode_record(
    version: &str,
    offset: u32,
    value: u32,
) -> Result<[u8; VALUE_BYTES], EncodeError> {
    let mut data = [0u8; VALUE_BYTES];
    data[..VERSION_BYTES].copy_from_slice(&version_bytes(version)?);
    data[OFFSET_AT..LENGTH_AT].copy_from_slice(&offset.to_le_bytes());
    data[LENGTH_AT] = LENGTH;
    data[BYTES_AT..].copy_from_slice(&value.to_le_bytes());
    Ok(data)
}

/// The name of the value at zero-based `position` in a key that holds the
/// values numbered without gaps: `romOverride00`, `romOverride01` and so on.
/// Refused beyond [`OVERRIDE_NAMES`].
pub fn value_name(position: usize) -> Result<String, EncodeError> {
    if position >= OVERRIDE_NAMES {
        return Err(EncodeError::NoName(position));
    }
    Ok(format!("{ROM_OVERRIDE_PREFIX}{position:02}"))
}
