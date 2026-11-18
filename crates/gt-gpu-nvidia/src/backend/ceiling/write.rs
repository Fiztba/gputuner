//! What the backend's two override writes would do, decided before anything
//! is written (`docs/ARCHITECTURE.md`, "The power-ceiling override": "What
//! this app writes", "Apply" and "Removal").
//!
//! [`override_writes`] and [`override_deletions`] are pure: they check every
//! value or name they are given and return what would be written or deleted,
//! in order, or the refusal. A refusal for one value means that none is
//! written. The backend's `write_override_values` and
//! `delete_override_values` are those two functions followed by the writes
//! in `gt_platform::adapter_registry`, one value after the other.

use gt_core::ceiling::OverrideValue;
use gt_core::error::GpuError;
use gt_platform::adapter_registry::{check_override_name, check_override_value};

use crate::firmware_map::decode_record;

/// The bytes that lowercase hexadecimal text stands for, two digits a byte.
/// `None` for anything else: an odd number of digits, a character that is
/// not a digit, or an upper-case digit (values are reported in lower case).
fn from_hex(text: &str) -> Option<Vec<u8>> {
    let digit = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    };
    let text = text.as_bytes();
    if text.len() % 2 != 0 {
        return None;
    }
    text.chunks_exact(2).map(|pair| Some(digit(pair[0])? << 4 | digit(pair[1])?)).collect()
}

/// The bytes of one value, checked: its name is one this app writes, its
/// `data_hex` is lowercase hexadecimal text for exactly 14 bytes, those
/// bytes are in the one form this build knows and name a firmware version
/// (never zeros, which would mean any version), and when the value carries
/// a record, the crate's own decoder reads the bytes back as exactly that
/// record.
fn checked_bytes(value: &OverrideValue) -> Result<Vec<u8>, GpuError> {
    let name = &value.name;
    check_override_name(name, "written").map_err(|error| GpuError::other(error.to_string()))?;
    let refused =
        |why: &str| GpuError::other(format!("the override value {name} was not written: {why}"));
    let data = from_hex(&value.data_hex)
        .ok_or_else(|| refused("its bytes are not lowercase hexadecimal text"))?;
    check_override_value(name, &data).map_err(|error| GpuError::other(error.to_string()))?;
    let Some(decoded) = decode_record(&data) else {
        return Err(refused("its bytes are not in the form of an override value this build knows"));
    };
    if decoded.version_hex.is_none() {
        return Err(refused(
            "its bytes name no firmware version, so the driver would apply it to any firmware",
        ));
    }
    if value.record.as_ref().is_some_and(|record| *record != decoded) {
        return Err(refused("its bytes do not decode to the offset, value and version it names"));
    }
    Ok(data)
}

/// What [`write_override_values`](gt_core::backend::GpuBackend::write_override_values)
/// would write for `values`: each value's name and bytes, in the order
/// given, or the refusal of the first value that does not pass. A value
/// passes when its name is one this app writes (`romOverride00` to
/// `romOverride09`, exactly), its `data_hex` is lowercase hexadecimal text
/// for exactly 14 bytes, those bytes are in the one form this build knows
/// and name a firmware version (not zeros), and, when the value carries a
/// record, the crate's decoder reads the bytes back as exactly that record.
/// Also refused: no value at all, and a name given twice. Nothing is
/// written when anything is refused. Pure.
pub fn override_writes(values: &[OverrideValue]) -> Result<Vec<(String, Vec<u8>)>, GpuError> {
    if values.is_empty() {
        return Err(GpuError::other("no override value was given, so nothing was written"));
    }
    let mut writes: Vec<(String, Vec<u8>)> = Vec::with_capacity(values.len());
    for value in values {
        let data = checked_bytes(value)?;
        if writes.iter().any(|(name, _)| *name == value.name) {
            return Err(GpuError::other(format!(
                "the override value {} was given twice, so nothing was written",
                value.name
            )));
        }
        writes.push((value.name.clone(), data));
    }
    Ok(writes)
}

/// What [`delete_override_values`](gt_core::backend::GpuBackend::delete_override_values)
/// would delete for `names`: the names, in the order given, or the refusal
/// of the first that is not an override value's name as this app writes
/// them. No name at all is nothing to delete. Nothing is deleted when
/// anything is refused. Pure.
pub fn override_deletions(names: &[String]) -> Result<Vec<String>, GpuError> {
    for name in names {
        check_override_name(name, "deleted").map_err(|error| GpuError::other(error.to_string()))?;
    }
    Ok(names.to_vec())
}
