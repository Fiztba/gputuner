//! Tests of what the values in the GPU's driver key do to the
//! reconciliation: whether they are in effect, which fields they leave
//! unconfirmed, and the values that mean no map. Every image is assembled
//! in memory.

use gt_core::ceiling::{KeyValue, MapFieldKind};
use gt_core::power_policy::PowerPolicyRole::{CoreRail, TotalBoardPower};

use super::tests::{
    factory, laptop_policies, mapped, no_map, small, unconfirmed, with_max, ENTRY_2, P0_DEFAULT,
    P0_MAX, P0_MIN, P1_MAX,
};
use super::tests_values::{unversioned, value_bytes, versioned};
use super::*;
use crate::firmware::fixture::Parts;

#[test]
fn values_in_the_key_are_in_effect_when_only_the_image_with_them_fits() {
    let key = [unversioned("romOverride00", P0_MAX, 250_000)];
    let map = small(&with_max(0, 250_000), &key).unwrap();
    assert_eq!(map.key_effect, KeyEffect::InEffect);
    assert_eq!(map.field_position, 3);
    // The factory value is the file's, not what the driver reports and not
    // what the copy held; and only the image vouches for it.
    assert_eq!(map.policies[0].max, MapField { offset: P0_MAX, factory: 175_000, confirmed: false });
    assert_eq!(unconfirmed(&map), [(0, MapFieldKind::Maximum)]);
    assert!(!map.proves_factory());
    // What the value does can be explained from the map.
    let touched = KeyValue::explain(key[0].clone(), Some(&map)).touches.unwrap();
    assert_eq!((touched.policy, touched.field, touched.factory), (0, MapFieldKind::Maximum, 175_000));

    // Values that all name a version are either all in effect or not.
    let key = [versioned("romOverride00", P0_MAX, 250_000)];
    assert_eq!(small(&with_max(0, 250_000), &key).unwrap().key_effect, KeyEffect::InEffect);
    assert_eq!(small(&factory(), &key).unwrap().key_effect, KeyEffect::NotInEffect);
}

#[test]
fn values_in_the_key_are_not_in_effect_when_only_the_image_alone_fits() {
    let key = [unversioned("romOverride00", P0_MAX, 250_000)];
    let map = small(&factory(), &key).unwrap();
    assert_eq!(map.key_effect, KeyEffect::NotInEffect);
    // The driver reports the factory value, and the field is still marked:
    // a value in the key covers it.
    assert_eq!(map.policies[0].max, MapField { offset: P0_MAX, factory: 175_000, confirmed: false });
    assert!(!map.proves_factory());
}

#[test]
fn values_in_the_key_are_in_effect_only_when_they_name_no_version() {
    let key =
        [versioned("romOverride00", P1_MAX, 9_000), unversioned("romOverride01", P0_MAX, 250_000)];
    // The driver took the value without a version and passed over the other.
    let map = small(&with_max(0, 250_000), &key).unwrap();
    assert_eq!(map.key_effect, KeyEffect::UnversionedOnly);
    assert_eq!(unconfirmed(&map), [(0, MapFieldKind::Maximum), (1, MapFieldKind::Maximum)]);
    assert_eq!((map.policies[0].max.factory, map.policies[1].max.factory), (175_000, 3_000));
    // It took both, or neither.
    let mut both = with_max(0, 250_000);
    both[1].max = 9_000;
    assert_eq!(small(&both, &key).unwrap().key_effect, KeyEffect::InEffect);
    assert_eq!(small(&factory(), &key).unwrap().key_effect, KeyEffect::NotInEffect);
    // Only the one that names a version: no way gives that.
    let text = no_map(small(&with_max(1, 9_000), &key));
    assert!(text.contains("2 of the 3 power policies"), "{text}");
}

#[test]
fn values_that_change_nothing_the_driver_reports_leave_it_undecided() {
    // In an entry the driver does not report.
    let elsewhere = [unversioned("romOverride00", ENTRY_2 + 3, 250_000)];
    let map = small(&factory(), &elsewhere).unwrap();
    assert_eq!(map.key_effect, KeyEffect::Undecided);
    assert!(unconfirmed(&map).is_empty());
    assert!(!map.proves_factory());
    // The same bytes the file already holds there.
    let same = [unversioned("romOverride00", P0_MAX, 175_000)];
    let map = small(&factory(), &same).unwrap();
    assert_eq!(map.key_effect, KeyEffect::Undecided);
    assert_eq!(unconfirmed(&map), [(0, MapFieldKind::Maximum)]);
    // One value that shows and one that names a version and does not show:
    // whether the second is in effect cannot be told.
    let key = [unversioned("romOverride00", P0_MAX, 250_000), versioned("romOverride01", ENTRY_2, 1)];
    assert_eq!(small(&with_max(0, 250_000), &key).unwrap().key_effect, KeyEffect::Undecided);
    assert_eq!(small(&factory(), &key).unwrap().key_effect, KeyEffect::NotInEffect);
}

#[test]
fn the_reason_for_no_map_names_the_way_that_came_closest() {
    let key = [unversioned("romOverride00", P0_MAX, 250_000)];
    let text = no_map(small(&with_max(1, 3_001), &key));
    let subject = "the firmware image and the values in the GPU's driver key do not hold";
    assert!(text.starts_with(subject), "{text}");
    assert!(text.contains("(3 bytes into an entry, with no value applied) 2 of the 3"), "{text}");
    let mut raised = with_max(1, 3_001);
    raised[0].max = 250_000;
    let text = no_map(small(&raised, &key));
    assert!(text.contains("(3 bytes into an entry, with every value applied) 2 of the 3"), "{text}");
    assert!(text.contains("a restart of Windows is pending"), "{text}");
}

#[test]
fn a_value_outside_the_file_or_not_decoded_means_no_map() {
    let parts = Parts::small();
    let built = parts.build();
    let len = built.image().len() as u32;
    // The last four bytes of the file are inside it.
    let inside = [unversioned("romOverride00", len - 4, 1)];
    let map = mapped(&parts, &built, &factory(), &inside).unwrap();
    assert_eq!(map.key_effect, KeyEffect::Undecided);
    for offset in [len - 3, len, len + 1, u32::MAX - 2, u32::MAX] {
        let key = [
            unversioned("romOverride00", P0_MAX, 175_000),
            unversioned("romOverride07", offset, 1),
        ];
        let text = no_map(mapped(&parts, &built, &factory(), &key));
        assert!(text.contains("the value romOverride07 in the GPU's driver key"), "{text}");
        assert!(text.contains("outside the firmware image"), "{text}");
    }
    // A value in another form, though the image alone would fit.
    let mut data = value_bytes([0; 5], ENTRY_2, 1);
    data[9] = 2;
    let key = [unversioned("romOverride00", ENTRY_2, 1), decode_value("romOverride01", &data)];
    let text = no_map(small(&factory(), &key));
    assert!(text.contains("the value romOverride01 in the GPU's driver key is in a form"), "{text}");
    // With bytes before the first image the bound is still the image's.
    let before = Parts { blocks_before: 2, ..Parts::small() };
    let key = [unversioned("romOverride00", len - 4, 1)];
    assert!(mapped(&before, &before.build(), &factory(), &key).is_ok());
}

#[test]
fn a_field_is_unconfirmed_when_a_value_overlaps_it_by_as_little_as_one_byte() {
    use MapFieldKind::{Default, Maximum, Minimum};
    let parts = Parts::small();
    let built = parts.build();
    // What the file holds, so that nothing the driver reports changes.
    let held = |offset: u32| {
        let at = offset as usize;
        u32::from_le_bytes(built.image()[at..at + 4].try_into().unwrap())
    };
    let open = |offset: u32| {
        let key = [unversioned("romOverride00", offset, held(offset))];
        unconfirmed(&mapped(&parts, &built, &factory(), &key).unwrap())
    };
    // Three bytes of the default and the first byte of the maximum.
    assert_eq!(open(P0_MAX - 3), [(0, Default), (0, Maximum)]);
    // The last byte of the maximum alone.
    assert_eq!(open(P0_MAX + 3), [(0, Maximum)]);
    // Directly after the maximum, and directly before the minimum: neither.
    assert!(open(P0_MAX + 4).is_empty());
    assert!(open(P0_MIN - 4).is_empty());
    // The first byte of the minimum alone, and exactly the minimum.
    assert_eq!(open(P0_MIN - 3), [(0, Minimum)]);
    assert_eq!(open(P0_MIN), [(0, Minimum)]);
    // A value that is not in effect marks its fields all the same.
    let key = [versioned("romOverride00", P0_DEFAULT - 1, 0x5555_5555)];
    let map = mapped(&parts, &built, &factory(), &key).unwrap();
    assert_eq!(map.key_effect, KeyEffect::NotInEffect);
    assert_eq!(unconfirmed(&map), [(0, Minimum), (0, Default)]);
    assert_eq!(map.policies[0].default.factory, 150_000);
}

#[test]
fn values_are_applied_in_the_order_of_their_names() {
    // Two values for one place: the later name is what the driver holds.
    let first = unversioned("romOverride00", P0_MAX, 111);
    let second = unversioned("romOverride01", P0_MAX, 250_000);
    for key in [[first.clone(), second.clone()], [second, first]] {
        assert_eq!(small(&with_max(0, 250_000), &key).unwrap().key_effect, KeyEffect::InEffect);
        assert!(small(&with_max(0, 111), &key).is_err());
    }
}

#[test]
fn values_like_the_ones_another_tool_left_on_the_laptop_are_told_in_effect_or_not() {
    use MapFieldKind::{Default, Maximum};
    let parts = Parts::laptop();
    let built = parts.build();
    // Default, maximum and a value at the end of the board power entry,
    // and default and maximum of the two rails, all without a version.
    let key = [
        unversioned("romOverride00", 0x9_7317, 250_000),
        unversioned("romOverride01", 0x9_731B, 250_000),
        unversioned("romOverride02", 0x9_7368, 250_000),
        unversioned("romOverride03", 0x9_7700, 270_000),
        unversioned("romOverride04", 0x9_7704, 270_000),
        unversioned("romOverride05", 0x9_7594, 17_800),
        unversioned("romOverride06", 0x9_7598, 17_800),
    ];
    let factory = laptop_policies();
    let mut raised = factory.clone();
    for policy in raised.iter_mut() {
        match policy.index {
            2 => (policy.default, policy.max) = (250_000, 250_000),
            13 => (policy.default, policy.max) = (270_000, 270_000),
            9 => (policy.default, policy.max) = (17_800, 17_800),
            _ => {}
        }
    }
    let in_effect = mapped(&parts, &built, &raised, &key).unwrap();
    assert_eq!(in_effect.key_effect, KeyEffect::InEffect);
    let touched =
        [(2, Default), (2, Maximum), (9, Default), (9, Maximum), (13, Default), (13, Maximum)];
    assert_eq!(unconfirmed(&in_effect), touched);
    // The factory values are the file's own.
    let board = in_effect.policy_with_role(TotalBoardPower).unwrap();
    assert_eq!((board.default.factory, board.max.factory), (150_000, 175_000));
    assert_eq!(in_effect.policy_with_role(CoreRail).unwrap().max.factory, 189_000);
    // Each value is explained by the field it points at, and the one at
    // the end of the entry by none.
    let explain = |value: &OverrideValue| KeyValue::explain(value.clone(), Some(&in_effect)).touches;
    let maximum = explain(&key[1]).unwrap();
    assert_eq!((maximum.policy, maximum.field, maximum.factory), (2, Maximum, 175_000));
    assert_eq!(explain(&key[2]), None);
    // The same key after the values were put there and before the driver
    // loaded again: it still reports factory values.
    let pending = mapped(&parts, &built, &factory, &key).unwrap();
    assert_eq!(pending.key_effect, KeyEffect::NotInEffect);
    assert_eq!(pending.policies, in_effect.policies);
    // The values gone and the driver not yet loaded again: no map, and the
    // reason says what that usually means.
    let text = no_map(mapped(&parts, &built, &raised, &[]));
    assert!(text.contains("(2 bytes into an entry) 10 of the 13 power policies"), "{text}");
    assert!(text.contains("a restart of Windows is pending"), "{text}");
}
