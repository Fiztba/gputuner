//! Tests of the reconciliation of an image with what the driver reports:
//! one position, none, several, and a geometry like the development
//! laptop's. What the values in the key do to it is in `tests_key`, and
//! their decoding in `tests_values`. Every image is assembled in memory: no
//! test needs a real firmware file or a GPU.

use gt_core::ceiling::MapFieldKind;
use gt_core::power_policy::PowerPolicyRole::{BoardInputCurrent, CoreRail, Other, TotalBoardPower};
use gt_core::power_policy::PowerPolicyUnit::{Milliampere, Milliwatt};

use super::tests_values::unversioned;
use super::*;
use crate::backend::policies::policy_entries;
use crate::firmware::fixture::{Built, Parts};
use crate::firmware::walk;
use crate::nvapi::power::fixture::{
    info_buffer, monitor_buffer, put_u32, LAPTOP_CHANNELS, LAPTOP_POLICIES,
};
use crate::nvapi::power::{decode_monitor_info, decode_policy_info};

// Where the small file's table has its fields: a header of 8 bytes at
// 0x1000, entries of 16 bytes, the minimum 3 bytes into an entry.
pub(super) const P0_MIN: u32 = 0x100B;
pub(super) const P0_DEFAULT: u32 = 0x100F;
pub(super) const P0_MAX: u32 = 0x1013;
pub(super) const P1_MAX: u32 = 0x1023;
/// The first byte of entry 2, which no policy the driver reports uses.
pub(super) const ENTRY_2: u32 = 0x1028;

/// A policy as a driver reports it, with no role.
pub(super) fn policy(index: u32, values: (u32, u32, u32)) -> DriverPolicy {
    let (min, default, max) = values;
    DriverPolicy { index, role: Other, unit: Milliwatt, min, default, max }
}

/// What a driver at factory reports for the small file: its three rows.
pub(super) fn factory() -> Vec<DriverPolicy> {
    vec![
        policy(0, (5_000, 150_000, 175_000)),
        policy(1, (1, 2_000, 3_000)),
        policy(3, (100, 12_434, 12_434)),
    ]
}

/// The factory report with the maximum of the policy at `index` replaced.
pub(super) fn with_max(index: u32, max: u32) -> Vec<DriverPolicy> {
    let mut policies = factory();
    policies.iter_mut().filter(|policy| policy.index == index).for_each(|policy| policy.max = max);
    policies
}

/// Reconciles a built file with what a driver reports and a key holds.
pub(super) fn mapped(
    parts: &Parts,
    built: &Built,
    policies: &[DriverPolicy],
    values: &[OverrideValue],
) -> Result<PowerMap, MapError> {
    let version = parts.version_text();
    let table = walk(&built.bytes, parts.device_id, &version).unwrap().table;
    reconcile(built.image(), &version, &table, policies, values)
}

/// Reconciles the small file.
pub(super) fn small(policies: &[DriverPolicy], values: &[OverrideValue]) -> Result<PowerMap, MapError> {
    let parts = Parts::small();
    mapped(&parts, &parts.build(), policies, values)
}

/// The sentence of a file that is this GPU's and gives no map.
pub(super) fn no_map(result: Result<PowerMap, MapError>) -> String {
    match result.unwrap_err() {
        MapError::DoesNotReconcile(text) => text,
        other => panic!("{other:?}"),
    }
}

/// Which fields of `map` are not confirmed, as index and kind.
pub(super) fn unconfirmed(map: &PowerMap) -> Vec<(u32, MapFieldKind)> {
    let mut open = Vec::new();
    for policy in &map.policies {
        let kinds = MapFieldKind::ALL.into_iter().filter(|kind| !policy.field(*kind).confirmed);
        open.extend(kinds.map(|kind| (policy.index, kind)));
    }
    open
}

/// The policies of slice 1's fixture as the backend hands them over: with
/// the roles the driver's channels give them.
pub(super) fn laptop_policies() -> Vec<DriverPolicy> {
    let info = decode_policy_info(&info_buffer(&LAPTOP_POLICIES)).unwrap();
    let monitor = decode_monitor_info(&monitor_buffer(&LAPTOP_CHANNELS)).unwrap();
    let entries = policy_entries(&info, Ok(monitor), None);
    assert!(entries.is_complete(), "{:?}", entries.errors);
    entries.value.iter().map(|entry| DriverPolicy::from_entry(entry).unwrap()).collect()
}

#[test]
fn exactly_one_position_gives_a_map_with_what_the_file_holds() {
    // Given out of order: the map is in table order.
    let mut policies = factory();
    policies.reverse();
    policies[0].role = CoreRail;
    policies[0].unit = Milliampere;
    let map = small(&policies, &[]).unwrap();
    assert_eq!(map.firmware_version, "11.22.33.44.5A");
    assert_eq!((map.table_offset, map.entry_bytes, map.entries), (0x1000, 16, 4));
    assert_eq!(map.field_position, 3);
    assert_eq!(map.key_effect, KeyEffect::NoValues);
    assert!(map.proves_factory());
    let indices: Vec<u32> = map.policies.iter().map(|policy| policy.index).collect();
    assert_eq!(indices, [0, 1, 3]);
    let first = &map.policies[0];
    assert_eq!(first.min, MapField { offset: P0_MIN, factory: 5_000, confirmed: true });
    assert_eq!(first.default, MapField { offset: P0_DEFAULT, factory: 150_000, confirmed: true });
    assert_eq!(first.max, MapField { offset: P0_MAX, factory: 175_000, confirmed: true });
    assert_eq!((first.role, first.unit), (Other, Milliwatt));
    let last = &map.policies[2];
    assert_eq!((last.role, last.unit), (CoreRail, Milliampere));
    assert_eq!((last.min.offset, last.default.offset, last.max.offset), (0x103B, 0x103F, 0x1043));
    assert_eq!((last.min.factory, last.max.factory), (100, 12_434));
    let found = map.field_at(P1_MAX).map(|(policy, kind)| (policy.index, kind));
    assert_eq!(found, Some((1, MapFieldKind::Maximum)));
    // Bytes before the first image change nothing: offsets count from the
    // image, not from the file.
    let before = Parts { blocks_before: 5, ..Parts::small() };
    let moved = mapped(&before, &before.build(), &factory(), &[]).unwrap();
    assert_eq!(moved, small(&factory(), &[]).unwrap());
}

#[test]
fn no_position_means_no_map_and_the_reason_says_how_close_it_came() {
    let text = no_map(small(&with_max(1, 3_001), &[]));
    assert!(text.starts_with("the firmware image does not hold what the driver reports"), "{text}");
    assert!(text.contains("(3 bytes into an entry) 2 of the 3 power policies"), "{text}");
    assert!(text.contains("a restart of Windows is pending"), "{text}");
    assert!(text.contains("not the firmware this GPU runs"), "{text}");
    assert!(!text.contains("driver key"), "{text}");
    // Nothing in common at all.
    let strangers = [policy(0, (9, 9, 9)), policy(1, (8, 8, 8))];
    assert!(no_map(small(&strangers, &[])).contains(" 0 of the 2 power policies"));
}

#[test]
fn two_positions_that_both_fit_mean_no_map() {
    // One reported policy whose three values are alike, with a fourth like
    // them behind: the minimum could sit at 0 or at 4.
    let mut parts = Parts::small();
    parts.table.position = 0;
    parts.table.rows = vec![(0, 7, 7, 7), (1, 5, 6, 7)];
    let mut built = parts.build();
    put_u32(&mut built.bytes, 0x1008 + 12, 7);
    let alike = [policy(0, (7, 7, 7))];
    let text = no_map(mapped(&parts, &built, &alike, &[]));
    assert!(text.starts_with("the firmware image holds what the driver reports"), "{text}");
    assert!(text.contains("at more than one place of an entry (0 and 4 bytes into it)"), "{text}");
    // A second policy tells the two apart.
    let both = [policy(0, (7, 7, 7)), policy(1, (5, 6, 7))];
    assert_eq!(mapped(&parts, &built, &both, &[]).unwrap().field_position, 0);
    // Three positions are listed as such.
    let mut wide = Parts::small();
    wide.table.head = [0x10, 8, 20, 2];
    wide.table.position = 0;
    wide.table.rows = vec![(0, 7, 7, 7)];
    let mut built = wide.build();
    put_u32(&mut built.bytes, 0x1008 + 12, 7);
    put_u32(&mut built.bytes, 0x1008 + 16, 7);
    let text = no_map(mapped(&wide, &built, &alike, &[]));
    assert!(text.contains("(0, 4 and 8 bytes into it)"), "{text}");
}

#[test]
fn a_policy_whose_index_is_beyond_the_table_means_no_map() {
    let mut policies = factory();
    policies.push(policy(4, (1, 2, 3)));
    let text = no_map(small(&policies, &[]));
    assert!(text.contains("3 of the 4 power policies"), "{text}");
    let beyond = "the driver reports a policy at index 4, and the image's table has 4 entries";
    assert!(text.contains(beyond), "{text}");
    policies.push(policy(200, (1, 2, 3)));
    assert!(no_map(small(&policies, &[])).contains("at index 4 and 200"));
    // The last entry there is belongs to the table.
    assert!(small(&factory(), &[]).unwrap().policies.iter().any(|policy| policy.index == 3));
}

#[test]
fn ways_that_fit_at_different_positions_mean_no_map() {
    // One policy. The file holds its values at position 0. Three values in
    // the key put them at position 4 instead, which breaks position 0.
    let mut parts = Parts::small();
    parts.table.position = 0;
    parts.table.rows = vec![(0, 10, 20, 30)];
    let built = parts.build();
    let entry = 0x1008;
    let key = [
        unversioned("romOverride00", entry + 4, 10),
        unversioned("romOverride01", entry + 8, 20),
        unversioned("romOverride02", entry + 12, 30),
    ];
    let text = no_map(mapped(&parts, &built, &[policy(0, (10, 20, 30))], &key));
    assert!(text.contains("at different places"), "{text}");
    assert!(text.contains("4 bytes into an entry with every value applied"), "{text}");
    assert!(text.contains("0 bytes into an entry with no value applied"), "{text}");
}

#[test]
fn nothing_to_compare_and_tables_that_cannot_be_are_refused_without_a_panic() {
    let refused = small(&[], &[]).unwrap_err();
    assert!(matches!(&refused, MapError::CannotRead(text) if text.contains("no power policies")));
    // Geometries the walk would never hand over.
    let built = Parts::small().build();
    let image = built.image();
    let table = |offset: u32, entry_bytes: u8, entries: u8| PolicyTable {
        offset,
        header_bytes: 8,
        entry_bytes,
        entries,
    };
    let tables = [
        table(0x1000, 11, 4),
        table(0x1000, 0, 4),
        table(0x1FF0, 255, 255),
        table(u32::MAX, 255, 255),
        table(0x1000, 16, 0),
    ];
    for table in tables {
        let refused = reconcile(image, "x", &table, &factory(), &[]).unwrap_err();
        assert!(matches!(refused, MapError::DoesNotReconcile(_)), "{table:?}: {refused:?}");
    }
    assert!(reconcile(&[], "x", &tables[0], &factory(), &[]).is_err());
}

#[test]
fn a_geometry_like_the_development_laptops_reconciles_at_position_2() {
    let parts = Parts::laptop();
    let built = parts.build();
    let policies = laptop_policies();
    assert_eq!(policies.len(), 13);
    let map = mapped(&parts, &built, &policies, &[]).unwrap();
    assert_eq!(map.firmware_version, "95.03.40.00.12");
    assert_eq!((map.table_offset, map.entry_bytes, map.entries), (0x9_7227, 91, 20));
    assert_eq!(map.field_position, 2);
    assert_eq!(map.key_effect, KeyEffect::NoValues);
    assert!(map.proves_factory());
    // Every policy the driver reports, and not the entry it does not.
    let indices: Vec<u32> = map.policies.iter().map(|policy| policy.index).collect();
    assert_eq!(indices, [0, 1, 2, 3, 4, 7, 9, 12, 13, 14, 15, 16, 18]);
    let board = map.policy_with_role(TotalBoardPower).unwrap();
    assert_eq!((board.index, board.unit), (2, Milliwatt));
    let offsets = (board.min.offset, board.default.offset, board.max.offset);
    assert_eq!(offsets, (0x9_7313, 0x9_7317, 0x9_731B));
    let values = (board.min.factory, board.default.factory, board.max.factory);
    assert_eq!(values, (5_000, 150_000, 175_000));
    let core = map.policy_with_role(CoreRail).unwrap();
    assert_eq!((core.index, core.unit), (13, Milliampere));
    assert_eq!((core.max.offset, core.max.factory), (0x9_7704, 189_000));
    let input = map.policy_with_role(BoardInputCurrent).unwrap();
    assert_eq!((input.index, input.max.offset, input.max.factory), (9, 0x9_7598, 12_434));
    let found = map.field_at(0x9_7700).map(|(policy, kind)| (policy.index, kind));
    assert_eq!(found, Some((13, MapFieldKind::Default)));

    // A driver that reports the entry the table also holds at index 10
    // with other numbers does not reconcile.
    let mut with_ten = policies.clone();
    with_ten.push(policy(10, (1, 2, 3)));
    let text = no_map(mapped(&parts, &built, &with_ten, &[]));
    assert!(text.contains("(2 bytes into an entry) 13 of the 14"), "{text}");
    // And one that reports it as the table holds it does.
    with_ten[13] = policy(10, (1_000, 33_000, 44_000));
    assert_eq!(mapped(&parts, &built, &with_ten, &[]).unwrap().policies.len(), 14);
}
