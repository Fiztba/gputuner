//! Tests of what the two override writes would do, decided before anything
//! is written. Every test here is on pure inputs or on a backend with no
//! adapter and no libraries, which has no key to reach. No test here, or
//! anywhere, writes or deletes a registry value.

use gt_core::backend::GpuBackend;
use gt_core::ceiling::OverrideRecord;
use gt_core::identity::GpuId;

use super::tests::without_libraries;
use super::*;
use crate::firmware_map::encode_record;

/// A firmware version a value can name.
const VERSION: &str = "95.06.25.00.4A";

/// A value as the encoder makes it: named `name`, putting `value` at
/// `offset` of the image of [`VERSION`].
fn value(name: &str, offset: u32, value: u32) -> OverrideValue {
    decode_value(name, &encode_record(VERSION, offset, value).unwrap())
}

/// Three good values, in the order they are given.
fn three() -> Vec<OverrideValue> {
    vec![
        value("romOverride00", 0x9_7a00, 174_000),
        value("romOverride01", 0x9_7a5b, 250_000),
        value("romOverride02", 0x9_7ab6, 17_800),
    ]
}

/// The bytes a value's text stands for.
fn bytes(value: &OverrideValue) -> Vec<u8> {
    (0..value.data_hex.len() / 2)
        .map(|i| u8::from_str_radix(&value.data_hex[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

/// The refusal's sentence for `values`.
fn refusal(values: &[OverrideValue]) -> String {
    override_writes(values).unwrap_err().to_string()
}

#[test]
fn good_values_are_written_in_the_order_given_with_exactly_their_bytes() {
    let values = three();
    let writes = override_writes(&values).unwrap();
    let names: Vec<&str> = writes.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["romOverride00", "romOverride01", "romOverride02"]);
    for ((_, data), value) in writes.iter().zip(&values) {
        assert_eq!(data.len(), 14);
        assert_eq!(*data, bytes(value));
    }
    // The order is the caller's, not the names'.
    let mut reversed = three();
    reversed.reverse();
    let writes = override_writes(&reversed).unwrap();
    assert_eq!(writes[0].0, "romOverride02");
    assert_eq!(writes[2].0, "romOverride00");
    // Every name this app writes passes, up to romOverride09.
    let ten: Vec<OverrideValue> =
        (0..10).map(|i| value(&format!("romOverride{i:02}"), 0x100 + 4 * i, 1)).collect();
    assert_eq!(override_writes(&ten).unwrap().len(), 10);
}

#[test]
fn a_value_without_a_record_is_checked_on_its_bytes_alone() {
    let mut values = three();
    values[1].record = None;
    assert_eq!(override_writes(&values).unwrap()[1].1, bytes(&three()[1]));
}

#[test]
fn a_bad_name_anywhere_means_nothing_is_written() {
    for bad in ["romOverride10", "romoverride01", "ROMOVERRIDE01", "romOverride1", "romOverride001",
        "romOverride0a", "xromOverride01", "romOverride01x", "", "DriverDesc"]
    {
        for position in 0..3 {
            let mut values = three();
            values[position].name = bad.to_owned();
            let text = refusal(&values);
            assert!(text.contains(&format!("\"{bad}\" was not written")), "{text}");
            assert!(text.contains("romOverride00 to romOverride09"), "{text}");
        }
    }
}

#[test]
fn data_that_is_not_fourteen_bytes_means_nothing_is_written() {
    let good = three()[1].data_hex.clone();
    for (hex, held) in [(&good[..26], 13), (&format!("{good}00")[..], 15), ("", 0)] {
        let mut values = three();
        values[1].data_hex = hex.to_owned();
        values[1].record = None;
        let text = refusal(&values);
        assert!(text.contains("romOverride01 was not written"), "{text}");
        assert!(text.contains(&format!("holds {held} bytes")), "{text}");
    }
}

#[test]
fn data_that_is_not_lowercase_hexadecimal_means_nothing_is_written() {
    let good = three()[2].data_hex.clone();
    for hex in [good.to_uppercase(), good[..27].to_owned(), format!("{}zz", &good[..26]),
        format!("{}+1", &good[..26]), format!("{} ", &good[..27])]
    {
        let mut values = three();
        values[2].data_hex = hex.clone();
        let text = refusal(&values);
        assert!(text.contains("romOverride02 was not written"), "{hex}: {text}");
        assert!(text.contains("not lowercase hexadecimal"), "{hex}: {text}");
    }
}

#[test]
fn bytes_that_do_not_read_back_as_the_record_mean_nothing_is_written() {
    let mut values = three();
    let record = values[0].record.clone().unwrap();
    values[0].record = Some(OverrideRecord { value: record.value + 1, ..record.clone() });
    let text = refusal(&values);
    assert!(text.contains("romOverride00 was not written"), "{text}");
    assert!(text.contains("do not decode to"), "{text}");
    values[0].record = Some(OverrideRecord { offset: record.offset + 4, ..record.clone() });
    assert!(refusal(&values).contains("do not decode to"));
    values[0].record = Some(OverrideRecord { version_hex: Some("950625004b".into()), ..record });
    assert!(refusal(&values).contains("do not decode to"));
}

#[test]
fn bytes_of_an_unknown_form_or_for_any_version_mean_nothing_is_written() {
    // A length byte other than 4.
    let mut values = three();
    let mut data = bytes(&values[1]);
    data[9] = 2;
    values[1] = decode_value("romOverride01", &data);
    let text = refusal(&values);
    assert!(text.contains("romOverride01 was not written"), "{text}");
    assert!(text.contains("not in the form"), "{text}");
    // Zeros for the version: the driver would apply it to any firmware.
    let mut values = three();
    let mut data = bytes(&values[2]);
    data[..5].fill(0);
    values[2] = decode_value("romOverride02", &data);
    assert!(values[2].record.is_some());
    let text = refusal(&values);
    assert!(text.contains("romOverride02 was not written"), "{text}");
    assert!(text.contains("any firmware"), "{text}");
}

#[test]
fn no_value_or_a_name_twice_means_nothing_is_written() {
    assert!(refusal(&[]).contains("no override value was given"));
    let mut values = three();
    values[2] = value("romOverride00", 0x9_7ab6, 17_800);
    let text = refusal(&values);
    assert!(text.contains("romOverride00 was given twice"), "{text}");
}

#[test]
fn deletions_are_the_names_in_order_and_refuse_any_other_name() {
    let names: Vec<String> =
        ["romOverride03", "romOverride00", "romOverride09"].map(String::from).to_vec();
    assert_eq!(override_deletions(&names).unwrap(), names);
    assert_eq!(override_deletions(&[]).unwrap(), Vec::<String>::new());
    for bad in ["romOverride10", "RomOverride00", "romOverride", "romOverride0F", "DriverVersion"] {
        let mut names = names.clone();
        names[1] = bad.to_owned();
        let text = override_deletions(&names).unwrap_err().to_string();
        assert!(text.contains(&format!("\"{bad}\" was not deleted")), "{text}");
    }
}

#[test]
fn both_writes_refuse_another_gpus_id_before_anything_else() {
    // No adapter and no libraries: this backend has no key it could reach.
    let b = without_libraries();
    let other = GpuId::new("someone-else");
    assert_eq!(b.write_override_values(&other, &three()), Err(GpuError::DeviceNotFound));
    assert_eq!(b.write_override_values(&other, &[]), Err(GpuError::DeviceNotFound));
    let names = vec!["romOverride00".to_owned()];
    assert_eq!(b.delete_override_values(&other, &names), Err(GpuError::DeviceNotFound));
    // Even with this GPU's id there is no adapter, so nothing is reached;
    // the checks still come first.
    let id = b.id().clone();
    let mut bad = three();
    bad[0].name = "romOverride10".into();
    let refused = b.write_override_values(&id, &bad).unwrap_err().to_string();
    assert!(refused.contains("\"romOverride10\" was not written"), "{refused}");
    let refused = b.write_override_values(&id, &three()).unwrap_err().to_string();
    assert!(refused.contains("display adapter was not found"), "{refused}");
    let refused = b.delete_override_values(&id, &["x".to_owned()]).unwrap_err().to_string();
    assert!(refused.contains("\"x\" was not deleted"), "{refused}");
    let refused = b.delete_override_values(&id, &names).unwrap_err().to_string();
    assert!(refused.contains("display adapter was not found"), "{refused}");
}
