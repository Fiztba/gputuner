//! Tests of the encoding of a value and of the names of values. The bytes
//! of the worked examples are written out here by hand, not with the
//! encoder's constants.

use super::*;

#[test]
fn encoding_then_decoding_gives_back_version_offset_and_value() {
    let versions = [
        ("95.03.40.00.12", "9503400012"),
        ("95.06.25.00.4A", "950625004a"),
        ("95.06.25.00.4a", "950625004a"),
        ("00.00.00.00.01", "0000000001"),
        ("FF.ff.Ab.cD.00", "ffffabcd00"),
    ];
    let offsets = [0, 1, 0x0009_731B, 0x0008_A3F4, u32::MAX];
    let values = [1, 230_000, 250_000, 0x0102_0304, u32::MAX, 0];
    for (version, version_hex) in versions {
        for offset in offsets {
            for value in values {
                let data = encode_record(version, offset, value).unwrap();
                let record = decode_record(&data).unwrap();
                assert_eq!(record.version_hex.as_deref(), Some(version_hex), "{version}");
                assert_eq!((record.offset, record.value), (offset, value));
            }
        }
    }
}

#[test]
fn one_worked_example_gives_these_14_bytes() {
    let data = encode_record("95.03.40.00.12", 0x0009_731B, 250_000).unwrap();
    let by_hand = [
        0x95, 0x03, 0x40, 0x00, 0x12, // the version, pair by pair
        0x1B, 0x73, 0x09, 0x00, // the offset, little-endian
        0x04, // the length
        0x90, 0xD0, 0x03, 0x00, // 250000, little-endian
    ];
    assert_eq!(data, by_hand);
    assert_eq!(decode_value("romOverride00", &data).data_hex, "95034000121b7309000490d00300");
}

#[test]
fn the_values_of_the_wire_example_encode_to_its_data() {
    let version = "95.06.25.00.4A";
    let board = encode_record(version, 566_260, 230_000).unwrap();
    let rail = encode_record(version, 567_261, 250_000).unwrap();
    let hex = |data: &[u8]| decode_value("x", data).data_hex;
    assert_eq!(hex(&board), "950625004af4a308000470820300");
    assert_eq!(hex(&rail), "950625004adda708000490d00300");
}

#[test]
fn a_version_that_is_not_five_hexadecimal_pairs_is_refused() {
    let refused = [
        "",
        "95.03.40.00",
        "95.03.40.00.12.00",
        "95.03.40.00.12.",
        ".95.03.40.00.12",
        "95.03.40.00.1",
        "95.03.40.00.123",
        "95.03.40.0.012",
        "95.03.4G.00.12",
        "95.03.+4.00.12",
        "95.03.-4.00.12",
        "95-03-40-00-12",
        "9503400012",
        " 95.03.40.00.12",
        "95.03.40.00.12 ",
        "95..03.40.00.12",
        "95.03.40.00.１２",
    ];
    for version in refused {
        let error = encode_record(version, 1, 1).unwrap_err();
        assert_eq!(error, EncodeError::NotAVersion(version.to_owned()));
        assert_eq!(version_bytes(version).unwrap_err(), error);
        assert!(error.to_string().contains("five pairs of hexadecimal digits"), "{error}");
    }
}

#[test]
fn a_version_of_all_zeros_is_refused() {
    let error = encode_record("00.00.00.00.00", 1, 1).unwrap_err();
    assert_eq!(error, EncodeError::AnyVersion("00.00.00.00.00".into()));
    assert!(error.to_string().contains("any firmware"), "{error}");
    // One digit that is not zero is a version.
    assert_eq!(version_bytes("00.00.00.00.01"), Ok([0, 0, 0, 0, 1]));
    assert_eq!(version_bytes("95.06.25.00.4A"), Ok([0x95, 0x06, 0x25, 0x00, 0x4A]));
}

#[test]
fn values_are_named_with_two_digits_and_no_more_than_there_are_names() {
    assert_eq!(value_name(0).unwrap(), "romOverride00");
    assert_eq!(value_name(1).unwrap(), "romOverride01");
    assert_eq!(value_name(9).unwrap(), "romOverride09");
    assert_eq!(OVERRIDE_NAMES, 10);
    for position in [10, 11, 99, 100, usize::MAX] {
        let error = value_name(position).unwrap_err();
        assert_eq!(error, EncodeError::NoName(position));
        assert!(error.to_string().contains("10 values at most"), "{error}");
    }
}
