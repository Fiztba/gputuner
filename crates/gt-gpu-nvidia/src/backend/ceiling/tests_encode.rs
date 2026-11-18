//! Tests of the values a plan would write, as the backend encodes them. The
//! map is made up in memory with the offsets of the wire example
//! `schemas/plan_override.response.json`; no test needs an NVIDIA GPU, and
//! nothing is read or written.

use gt_core::backend::GpuBackend;
use gt_core::ceiling::{KeyEffect, MapField, MapPolicy, OverrideRecord};
use gt_core::identity::GpuId;
use gt_core::power_policy::{PowerPolicyRole, PowerPolicyUnit};

use super::tests::without_libraries;
use super::*;

/// The firmware version of the wire example.
const VERSION: &str = "95.06.25.00.4A";
/// The maximum of the total board power in the wire example.
const BOARD_MAX: u32 = 566_260;
/// The maximum of the core rail in the wire example.
const RAIL_MAX: u32 = 567_261;

/// A policy whose maximum is at `max`, with its minimum and default in the
/// two fields before it.
fn policy(index: u32, role: PowerPolicyRole, unit: PowerPolicyUnit, max: u32) -> MapPolicy {
    let field = |offset: u32, factory: u32| MapField { offset, factory, confirmed: true };
    MapPolicy {
        index,
        role,
        unit,
        min: field(max - 8, 5_000),
        default: field(max - 4, 100_000),
        max: field(max, 140_000),
    }
}

/// A map of the firmware version of the wire example, with the two policies
/// it touches.
fn map() -> PowerMap {
    use PowerPolicyUnit::{Milliampere, Milliwatt};
    PowerMap {
        firmware_version: VERSION.into(),
        table_offset: 0x8A000,
        entry_bytes: 91,
        entries: 20,
        field_position: 2,
        policies: vec![
            policy(2, PowerPolicyRole::TotalBoardPower, Milliwatt, BOARD_MAX),
            policy(13, PowerPolicyRole::CoreRail, Milliampere, RAIL_MAX),
        ],
        key_effect: KeyEffect::NoValues,
    }
}

/// The sentence of a refusal.
fn refused(map: &PowerMap, changes: &[(u32, u32)]) -> String {
    match override_values(map, changes).unwrap_err() {
        GpuError::Other { message } => message,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_two_values_of_the_wire_example_are_encoded_as_it_shows() {
    let values = override_values(&map(), &[(BOARD_MAX, 230_000), (RAIL_MAX, 250_000)]).unwrap();
    let names: Vec<&str> = values.iter().map(|value| value.name.as_str()).collect();
    assert_eq!(names, ["romOverride00", "romOverride01"]);
    assert_eq!(values[0].data_hex, "950625004af4a308000470820300");
    assert_eq!(values[1].data_hex, "950625004adda708000490d00300");
    let record = |offset, value| OverrideRecord {
        version_hex: Some("950625004a".into()),
        offset,
        value,
    };
    assert_eq!(values[0].record, Some(record(BOARD_MAX, 230_000)));
    assert_eq!(values[1].record, Some(record(RAIL_MAX, 250_000)));
}

#[test]
fn values_keep_the_order_given_are_named_without_gaps_and_decode_as_the_decoder_does() {
    let map = map();
    let changes = [(RAIL_MAX, 250_000), (BOARD_MAX - 4, 1), (BOARD_MAX, 230_000), (RAIL_MAX - 8, 7)];
    let values = override_values(&map, &changes).unwrap();
    assert_eq!(values.len(), changes.len());
    for (position, (value, (offset, put))) in values.iter().zip(changes).enumerate() {
        assert_eq!(value.name, format!("romOverride0{position}"));
        let data = encode_record(VERSION, offset, put).unwrap();
        assert_eq!(*value, decode_value(value.name.clone(), &data));
        let record = value.record.as_ref().unwrap();
        assert_eq!((record.offset, record.value), (offset, put));
        assert!(value.data_hex.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')));
    }
    // One change alone.
    let one = override_values(&map, &[(BOARD_MAX, 230_000)]).unwrap();
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].name, "romOverride00");
}

#[test]
fn each_refusal_is_a_sentence() {
    let map = map();
    let text = refused(&map, &[]);
    assert!(text.contains("no change was given"), "{text}");
    // An offset that is no field: one byte off, nothing at all, or a field
    // of a policy that is not in the map.
    for offset in [BOARD_MAX + 1, BOARD_MAX - 1, 0, u32::MAX, BOARD_MAX + 4] {
        let text = refused(&map, &[(BOARD_MAX, 230_000), (offset, 230_000)]);
        assert!(text.contains(&format!("the offset {offset:#x} is not")), "{text}");
    }
    let text = refused(&map, &[(BOARD_MAX, 230_000), (RAIL_MAX, 250_000), (BOARD_MAX, 240_000)]);
    assert!(text.contains(&format!("the offset {BOARD_MAX:#x} is given twice")), "{text}");
    let text = refused(&map, &[(BOARD_MAX, 230_000), (RAIL_MAX, 0)]);
    assert!(text.contains(&format!("a value of 0 at offset {RAIL_MAX:#x}")), "{text}");
    // More changes than names: eleven distinct fields.
    let mut wide = map.clone();
    wide.policies = (0..4u32)
        .map(|i| policy(i, PowerPolicyRole::TotalBoardPower, PowerPolicyUnit::Milliwatt, 1_000 + 100 * i))
        .collect();
    let fields: Vec<(u32, u32)> = wide
        .policies
        .iter()
        .flat_map(|p| [p.min.offset, p.default.offset, p.max.offset])
        .map(|offset| (offset, 1))
        .collect();
    assert_eq!(fields.len(), 12);
    assert_eq!(override_values(&wide, &fields[..10]).unwrap().len(), 10);
    let text = refused(&wide, &fields[..11]);
    assert!(text.contains("11 changes were given"), "{text}");
    assert!(text.contains("10 at most"), "{text}");
    // A map whose version a value cannot name.
    for version in ["00.00.00.00.00", "95.06.25.00", "unknown"] {
        let bad = PowerMap { firmware_version: version.into(), ..map.clone() };
        let text = refused(&bad, &[(BOARD_MAX, 230_000)]);
        assert!(text.contains(&format!("the firmware version {version}"))
            || text.contains(&format!("the firmware version \"{version}\"")), "{text}");
    }
}

#[test]
fn the_backend_encodes_without_vendor_libraries_and_for_its_own_gpu_only() {
    let b = without_libraries();
    let id = b.id().clone();
    let changes = [(BOARD_MAX, 230_000), (RAIL_MAX, 250_000)];
    let values = b.encode_override_values(&id, &map(), &changes).unwrap();
    assert_eq!(values, override_values(&map(), &changes).unwrap());
    assert_eq!(values[1].data_hex, "950625004adda708000490d00300");
    // The refusals are the same through the trait.
    let refused = b.encode_override_values(&id, &map(), &[]).unwrap_err();
    assert!(refused.to_string().contains("no change was given"), "{refused}");
    let other = GpuId::new("someone-else");
    assert_eq!(b.encode_override_values(&other, &map(), &changes), Err(GpuError::DeviceNotFound));
}
