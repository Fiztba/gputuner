//! Tests of the decoding of the values in the GPU's driver key, and the
//! values the other tests of the map put into a key. The bytes are written
//! here as the form's facts, not with the decoder's constants.

use super::*;

/// The 14 bytes of a value: five of version, the offset, a length of 4,
/// and the four bytes to put.
pub(super) fn value_bytes(version: [u8; 5], offset: u32, bytes: u32) -> Vec<u8> {
    let mut data = version.to_vec();
    data.extend(offset.to_le_bytes());
    data.push(4);
    data.extend(bytes.to_le_bytes());
    data
}

/// A value that names no firmware version.
pub(super) fn unversioned(name: &str, offset: u32, bytes: u32) -> OverrideValue {
    decode_value(name, &value_bytes([0; 5], offset, bytes))
}

/// A value that names a firmware version.
pub(super) fn versioned(name: &str, offset: u32, bytes: u32) -> OverrideValue {
    decode_value(name, &value_bytes([0x11, 0x22, 0x33, 0x44, 0x5A], offset, bytes))
}

#[test]
fn a_value_of_14_bytes_with_a_length_of_4_is_decoded() {
    let any = decode_value("romOverride00", &value_bytes([0; 5], 0x0009_731B, 250_000));
    assert_eq!(any.name, "romOverride00");
    assert_eq!(any.data_hex, "00000000001b7309000490d00300");
    let record = OverrideRecord { version_hex: None, offset: 0x0009_731B, value: 250_000 };
    assert_eq!(any.record, Some(record));
    // A version field that is not all zero: ten lowercase digits.
    let version = [0x95, 0x03, 0x40, 0x00, 0xAB];
    let named = decode_value("x", &value_bytes(version, 0xFFFF_FFFF, 0x0102_0304));
    assert_eq!(named.data_hex, "95034000abffffffff0404030201");
    let record = named.record.unwrap();
    assert_eq!(record.version_hex.as_deref(), Some("95034000ab"));
    assert_eq!((record.offset, record.value), (0xFFFF_FFFF, 0x0102_0304));
    // One byte of the version field is enough to name a version.
    let last = decode_record(&value_bytes([0, 0, 0, 0, 1], 0, 0)).unwrap();
    assert_eq!(last.version_hex.as_deref(), Some("0000000001"));
    let first = decode_record(&value_bytes([0x10, 0, 0, 0, 0], 0, 0)).unwrap();
    assert_eq!(first.version_hex.as_deref(), Some("1000000000"));
    // The helpers of the other tests give what they say.
    assert_eq!(unversioned("a", 1, 2).record.unwrap().version_hex, None);
    assert_eq!(versioned("a", 1, 2).record.unwrap().version_hex.as_deref(), Some("112233445a"));
}

#[test]
fn a_value_in_any_other_form_is_kept_and_not_decoded() {
    let good = value_bytes([0; 5], 0x1000, 7);
    assert!(decode_record(&good).is_some());
    // Another length byte.
    for length in [0u8, 1, 3, 5, 8, 0xFF] {
        let mut data = good.clone();
        data[9] = length;
        let value = decode_value("romOverride01", &data);
        assert_eq!(value.record, None, "{length}");
        assert_eq!(value.data_hex.len(), 28);
    }
    // 13 and 15 bytes, and nothing at all.
    assert_eq!(decode_record(&good[..13]), None);
    let mut long = good.clone();
    long.push(0);
    assert_eq!(decode_record(&long), None);
    assert_eq!(decode_value("a", &long).data_hex.len(), 30);
    let empty = decode_value("romOverride02", &[]);
    assert_eq!((empty.data_hex.as_str(), &empty.record), ("", &None));
    assert_eq!(decode_value("b", &[0xAB, 0x01]).data_hex, "ab01");
    // A length byte of 4 in the right place of a value of another size.
    assert_eq!(decode_record(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 4]), None);
}

#[test]
fn values_come_back_sorted_by_name() {
    let data = value_bytes([0; 5], 1, 2);
    let found = ["romOverride02", "romOverride10", "romOverride00", "RomOverride01", "romOverride0A"];
    let values = decode_values(found.iter().map(|name| (*name, data.clone())));
    let names: Vec<&str> = values.iter().map(|value| value.name.as_str()).collect();
    let sorted = ["romOverride00", "RomOverride01", "romOverride02", "romOverride0A", "romOverride10"];
    assert_eq!(names, sorted);
    assert!(values.iter().all(|value| value.record.is_some()));
    assert!(decode_values(Vec::<(String, Vec<u8>)>::new()).is_empty());
    // One that is not decoded keeps its place.
    let mixed = decode_values([("b", vec![1u8, 2]), ("a", data.clone())]);
    assert_eq!((mixed[0].name.as_str(), mixed[1].name.as_str()), ("a", "b"));
    assert!(mixed[0].record.is_some() && mixed[1].record.is_none());
}
