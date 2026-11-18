//! The values in the GPU's driver key, decoded (`docs/ARCHITECTURE.md`,
//! "The mechanism"). The graphics driver reads binary values from the key
//! when it loads and applies each to its own copy of the firmware image. A
//! value is 14 bytes: five bytes of firmware version to match, or zeros for
//! any version; a 32-bit offset from the start of the PC-compatible image; a
//! length byte of 4; and the four bytes to put there.
//!
//! Pure. Nothing here reads the registry, and nothing anywhere in this
//! crate writes it: the bytes are handed in by the caller.

use std::cmp::Ordering;

use gt_core::ceiling::{OverrideRecord, OverrideValue};
use gt_core::decode::read_u32_le;

/// Size of a value in the one form this build knows.
const VALUE_BYTES: usize = 14;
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
