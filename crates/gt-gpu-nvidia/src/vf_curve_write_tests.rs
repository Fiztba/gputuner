use super::*;
use crate::vf_curve::tests::build;

/// A table like the development laptop's: 127 graphics-core slots, 0 to
/// 126, then six slots of another domain, 127 to 132; every byte the build
/// does not set filled with a pattern, so that a byte changed by mistake
/// shows.
pub(crate) fn laptop_tables() -> (SlotMask, Vec<u8>, Vec<u8>) {
    let mut rows = Vec::new();
    for i in 0..127u32 {
        let voltage = (450 + 10 * i.min(32) + 5 * i.saturating_sub(32)) * 1000;
        let frequency = (210 + 15 * (i * 159 / 126)) * 1000;
        rows.push((i, 0, frequency as i32, voltage as i32, 0));
    }
    for i in 127..133u32 {
        rows.push((i, 1, 405_000 + i as i32 * 1000, 650_000, 0));
    }
    let (mask, status, mut control) = build(&rows);
    // The pattern goes everywhere but the version word, the mask, the
    // domain words and the offset fields the rows filled.
    let kept: Vec<std::ops::Range<usize>> = (0..133u32)
        .flat_map(|i| {
            let slot = CONTROL_SLOT_BASE + i as usize * CONTROL_SLOT_STRIDE;
            let mut kept = vec![slot..slot + 4];
            kept.extend(control_delta_offset(i).map(|at| at..at + 4));
            kept
        })
        .chain([0..4, 4..36])
        .collect();
    for (at, byte) in control.iter_mut().enumerate() {
        if !kept.iter().any(|range| range.contains(&at)) {
            *byte = (at % 251) as u8 ^ 0x5A;
        }
    }
    (mask, status, control)
}

/// The byte positions where `a` and `b` differ.
fn differences(a: &[u8], b: &[u8]) -> Vec<usize> {
    a.iter().zip(b).enumerate().filter(|(_, (x, y))| x != y).map(|(at, _)| at).collect()
}

#[test]
fn only_the_offset_fields_of_the_named_points_change() {
    let (mask, status, read) = laptop_tables();
    let offsets: Vec<(u32, i32)> = (1..127).map(|i| (i, 15_000 + i as i32 * 1000)).collect();
    let send = control_to_send(&read, &mask, &offsets).unwrap();
    assert_eq!(send.len(), read.len());
    let allowed: Vec<usize> = offsets
        .iter()
        .flat_map(|&(i, _)| {
            let at = control_delta_offset(i).unwrap();
            at..at + 4
        })
        .collect();
    let changed = differences(&read, &send);
    assert!(!changed.is_empty());
    assert!(changed.iter().all(|at| allowed.contains(at)), "a byte outside the offsets changed");
    // The curve the buffer stands for has those offsets, and the slots of
    // the other domain are as they were.
    let curve = crate::vf_curve::decode_curve(&mask, &status, &send).unwrap();
    assert_eq!(curve.editable_count(), 126);
    for &(i, offset) in &offsets {
        assert_eq!(curve.point(i).unwrap().delta_khz, Some(offset));
    }
    for i in 127..133 {
        let at = control_delta_offset(i).unwrap();
        assert_eq!(send[at..at + 4], read[at..at + 4]);
    }
}

#[test]
fn a_part_of_the_curve_changes_that_part_alone() {
    let (mask, _, read) = laptop_tables();
    let send = control_to_send(&read, &mask, &[(5, -25_000)]).unwrap();
    let at = control_delta_offset(5).unwrap();
    assert_eq!(differences(&read, &send), (at..at + 4).collect::<Vec<_>>());
    assert_eq!(send[at..at + 4], (-25_000i32).to_le_bytes());
}

#[test]
fn offsets_already_there_give_the_buffer_back_unchanged() {
    let (mask, _, read) = laptop_tables();
    let offsets: Vec<(u32, i32)> = (1..127).map(|i| (i, 0)).collect();
    assert_eq!(control_to_send(&read, &mask, &offsets).unwrap(), read);
    assert_eq!(control_to_send(&read, &mask, &[]).unwrap(), read);
}

#[test]
fn a_slot_of_another_domain_is_never_changed() {
    let (mask, _, read) = laptop_tables();
    let refused = control_to_send(&read, &mask, &[(1, 15_000), (128, 15_000)]);
    assert_eq!(
        refused,
        Err(NvapiError::VfTableRefused(VfTableRefusal::OtherDomain { index: 128, domain: 1 }))
    );
    assert_eq!(
        refused.unwrap_err().to_string(),
        "slot 128 of the driver's V/F table belongs to another part of the GPU (domain 1), and is \
         never changed"
    );
}

#[test]
fn what_cannot_be_a_point_of_the_curve_is_refused() {
    let (mask, _, read) = laptop_tables();
    let refused = |offsets: &[(u32, i32)]| control_to_send(&read, &mask, offsets).unwrap_err();
    // The fixed first point, and past the table.
    assert_eq!(refused(&[(0, 0)]), VfTableRefusal::NoOffset(0).into());
    assert_eq!(refused(&[(255, 0)]), VfTableRefusal::NoOffset(255).into());
    // Not marked present.
    assert_eq!(refused(&[(200, 0)]), VfTableRefusal::NotPresent(200).into());
    // Twice.
    assert_eq!(refused(&[(3, 0), (4, 0), (3, 0)]), VfTableRefusal::Twice(3).into());
}

#[test]
fn a_buffer_this_build_does_not_know_is_never_built_on() {
    let (mask, status, read) = laptop_tables();
    let malformed = Err(NvapiError::MalformedData);
    assert_eq!(control_to_send(&read[..CONTROL_SIZE - 1], &mask, &[(1, 0)]), malformed);
    assert_eq!(control_to_send(&status, &mask, &[(1, 0)]), malformed);
    let mut other_version = read.clone();
    other_version[2] = 2;
    assert_eq!(control_to_send(&other_version, &mask, &[(1, 0)]), malformed);
}
