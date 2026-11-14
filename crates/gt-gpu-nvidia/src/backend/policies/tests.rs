//! Tests of the role and placeholder rules and of how the entries are put
//! together. Every buffer is built in memory.

use gt_core::power_policy::PowerPolicyRole::{
    BoardInputCurrent, CoreRail, MemoryRail, Other, TotalBoardPower,
};
use gt_core::power_policy::PowerPolicyUnit::{self, Milliampere, Milliwatt};

use super::*;
use crate::nvapi::power::fixture::{
    info_buffer, limits_buffer, monitor_buffer, policy, set_mask_bit, write_limit_record, Policy,
    LAPTOP_CHANNELS, LAPTOP_POLICIES,
};
use crate::nvapi::power::{decode_monitor_info, decode_policy_info, decode_policy_limits};

/// Channels of every kind the rules name: number, kind, id.
const CHANNELS: [(u32, i32, i32); 6] =
    [(0, 1, 0xF5), (1, 1, 0xF6), (2, 8, 0xDA), (3, 8, 0xF7), (4, 6, 0x01), (5, 6, 0x10)];

/// An entry as the rules see it: a unit, what its channel measures, and
/// minimum, default and maximum.
fn entry(
    index: u32,
    unit: PowerPolicyUnit,
    measured: Option<(u32, u32)>,
    range: (u32, u32, u32),
) -> PowerPolicyEntry {
    PowerPolicyEntry {
        index,
        policy_type: 0,
        unit,
        min_raw: Some(range.0),
        default_raw: Some(range.1),
        max_raw: Some(range.2),
        current_raw: Some(range.1),
        channel: Some(0),
        monitor_kind: measured.map(|(kind, _)| kind),
        monitor_id: measured.map(|(_, id)| id),
        // Wrong on purpose: the rules must overwrite both.
        role: CoreRail,
        placeholder: true,
    }
}

const REAL: (u32, u32, u32) = (5_000, 150_000, 175_000);
const NO_LIMIT_VALUES: (u32, u32, u32) = (1, 5_001_000, 5_001_000);

fn roles_of(mut entries: Vec<PowerPolicyEntry>) -> Vec<PowerPolicyRole> {
    assign_roles(&mut entries);
    entries.iter().map(|entry| entry.role).collect()
}

/// The entries the three buffers decode to.
fn entries_from(policies: &[Policy], channels: &[(u32, i32, i32)]) -> Partial<Vec<PowerPolicyEntry>> {
    let info = decode_policy_info(&info_buffer(policies)).unwrap();
    let monitor = decode_monitor_info(&monitor_buffer(channels)).unwrap();
    let limits = decode_policy_limits(&limits_buffer(policies)).unwrap();
    policy_entries(&info, Ok(monitor), Some(Ok(limits)))
}

fn items(read: &Partial<Vec<PowerPolicyEntry>>) -> Vec<&str> {
    read.errors.iter().map(|error| error.item.as_str()).collect()
}

#[test]
fn one_candidate_gets_the_role() {
    let entries = vec![
        entry(0, Milliwatt, Some((1, 0xF5)), REAL),
        entry(1, Milliampere, Some((8, 0xDA)), REAL),
        entry(2, Milliampere, Some((6, 0x01)), REAL),
        entry(3, Milliampere, Some((6, 0x10)), REAL),
        entry(4, Milliwatt, Some((1, 0xF6)), REAL),
    ];
    let roles = [TotalBoardPower, BoardInputCurrent, CoreRail, MemoryRail, Other];
    assert_eq!(roles_of(entries), roles);
    // The board input channel is known by its kind alone, whatever its id.
    let any_id = vec![entry(0, Milliampere, Some((8, 0x1234_5678)), REAL)];
    assert_eq!(roles_of(any_id), [BoardInputCurrent]);
}

#[test]
fn the_unit_has_to_fit_what_the_channel_measures() {
    let entries = vec![
        // Amperes on the board power channel, watts on the input and rails.
        entry(0, Milliampere, Some((1, 0xF5)), REAL),
        entry(1, Milliwatt, Some((8, 0xDA)), REAL),
        entry(2, Milliwatt, Some((6, 0x01)), REAL),
        entry(3, Milliwatt, Some((6, 0x10)), REAL),
        // A unit this build does not know fits nothing.
        entry(4, PowerPolicyUnit::Other, Some((1, 0xF5)), REAL),
        entry(5, PowerPolicyUnit::Other, Some((6, 0x01)), REAL),
        // A rail this build has no role for, and another kind altogether.
        entry(6, Milliampere, Some((6, 0x02)), REAL),
        entry(7, Milliampere, Some((7, 0x01)), REAL),
        // A channel the driver does not describe.
        entry(8, Milliwatt, None, REAL),
    ];
    assert_eq!(roles_of(entries), [Other; 9]);
}

#[test]
fn two_candidates_get_no_role() {
    let two_inputs = vec![
        entry(0, Milliampere, Some((8, 0xDA)), REAL),
        entry(1, Milliampere, Some((8, 0xF7)), REAL),
        // The other roles are not affected by the tie.
        entry(2, Milliwatt, Some((1, 0xF5)), REAL),
        entry(3, Milliampere, Some((6, 0x01)), REAL),
    ];
    assert_eq!(roles_of(two_inputs), [Other, Other, TotalBoardPower, CoreRail]);
    let three_boards = vec![
        entry(0, Milliwatt, Some((1, 0xF5)), REAL),
        entry(1, Milliwatt, Some((1, 0xF5)), (1, 2, 3)),
        entry(2, Milliwatt, Some((1, 0xF5)), REAL),
    ];
    assert_eq!(roles_of(three_boards), [Other; 3]);
    let two_rails_each = vec![
        entry(0, Milliampere, Some((6, 0x01)), REAL),
        entry(1, Milliampere, Some((6, 0x01)), REAL),
        entry(2, Milliampere, Some((6, 0x10)), REAL),
        entry(3, Milliampere, Some((6, 0x10)), REAL),
    ];
    assert_eq!(roles_of(two_rails_each), [Other; 4]);
}

#[test]
fn a_placeholder_never_gets_a_role_and_is_no_candidate() {
    // Alone on the channel, it still gets nothing.
    let mut alone = vec![entry(0, Milliwatt, Some((1, 0xF5)), NO_LIMIT_VALUES)];
    assign_roles(&mut alone);
    assert!(alone[0].placeholder);
    assert_eq!(alone[0].role, Other);
    // Beside a real policy it does not make two candidates.
    let mut beside = vec![
        entry(12, Milliampere, Some((6, 0x01)), NO_LIMIT_VALUES),
        entry(13, Milliampere, Some((6, 0x01)), (1, 189_000, 189_000)),
        entry(18, Milliampere, Some((6, 0x01)), NO_LIMIT_VALUES),
    ];
    assign_roles(&mut beside);
    let flags: Vec<bool> = beside.iter().map(|entry| entry.placeholder).collect();
    assert_eq!(flags, [true, false, true]);
    assert_eq!(beside.iter().map(|entry| entry.role).collect::<Vec<_>>(), [Other, CoreRail, Other]);
}

#[test]
fn a_placeholder_is_a_default_equal_to_the_maximum_at_two_million_or_more() {
    let placeholder = |range: (u32, u32, u32)| {
        let mut entries = vec![entry(0, Milliwatt, Some((1, 0xF5)), range)];
        assign_roles(&mut entries);
        entries[0].placeholder
    };
    assert!(placeholder((1, 2_000_000, 2_000_000)));
    assert!(placeholder((1, 5_001_000, 5_001_000)));
    assert!(placeholder((0, u32::MAX, u32::MAX)));
    // Just below the floor, however equal.
    assert!(!placeholder((1, 1_999_999, 1_999_999)));
    assert!(!placeholder((1, 1_001_000, 1_001_000)));
    // A default below a huge maximum is a real limit with a wide range.
    assert!(!placeholder((1, 2_000_000, 5_001_000)));
    assert!(!placeholder((1, 150_000, 5_001_000)));
    // The unit plays no part.
    let mut amps = vec![entry(0, Milliampere, None, NO_LIMIT_VALUES)];
    assign_roles(&mut amps);
    assert!(amps[0].placeholder);
    // Values that are missing are not placeholders.
    let mut unknown = entry(0, Milliwatt, None, NO_LIMIT_VALUES);
    unknown.max_raw = None;
    let mut unknown = vec![unknown];
    assign_roles(&mut unknown);
    assert!(!unknown[0].placeholder);
}

#[test]
fn the_table_of_the_development_laptop_gives_the_roles_the_contract_names() {
    let read = entries_from(&LAPTOP_POLICIES, &LAPTOP_CHANNELS);
    assert!(read.is_complete(), "{:?}", read.errors);
    let entries = &read.value;
    assert_eq!(entries.len(), 13);
    let with_role = |role| -> Vec<u32> {
        entries.iter().filter(|e| e.role == role).map(|e| e.index).collect()
    };
    // Policy 2 is the board's power limit, and holds no limit of its own.
    assert_eq!(with_role(TotalBoardPower), [2]);
    let board = &entries[2];
    let range = (board.min_raw, board.default_raw, board.max_raw);
    assert_eq!(range, (Some(5_000), Some(150_000), Some(175_000)));
    assert_eq!(board.current_raw, None);
    assert_eq!((board.channel, board.monitor_kind, board.monitor_id), (Some(0), Some(1), Some(0xF5)));
    assert_eq!(board.unit, Milliwatt);
    assert_eq!(with_role(BoardInputCurrent), [9]);
    assert_eq!(with_role(CoreRail), [13]);
    assert_eq!(with_role(MemoryRail), Vec::<u32>::new());
    let placeholders: Vec<u32> = entries.iter().filter(|e| e.placeholder).map(|e| e.index).collect();
    assert_eq!(placeholders, [0, 3, 4, 12, 14, 15, 18]);
    // The three real limits without a role.
    let plain: Vec<u32> =
        entries.iter().filter(|e| e.role == Other && !e.placeholder).map(|e| e.index).collect();
    assert_eq!(plain, [1, 7, 16]);
    // Every other policy's limit equals its default.
    for entry in entries.iter().filter(|entry| entry.index != 2) {
        assert_eq!(entry.current_raw, entry.default_raw, "policy {}", entry.index);
    }
    assert_eq!(entries[6].current_current_ma(), Some(12_434));
    assert_eq!(entries[8].current_current_ma(), Some(189_000));
    assert_eq!(entries[11].current_power_mw(), Some(267_000));
    assert_eq!(entries[0].current_power_mw(), None);
}

#[test]
fn a_channel_the_driver_does_not_describe_gives_no_kind_no_id_and_no_role() {
    let policies = [
        // Negative, 32, far beyond, and a number the channel mask lacks.
        policy(0, 1, -1, 0, REAL, 150_000),
        policy(1, 1, 32, 0, REAL, 150_000),
        policy(2, 1, 40, 0, REAL, 150_000),
        policy(3, 1, 9, 0, REAL, 150_000),
        policy(4, 1, i32::MIN, 0, REAL, 150_000),
        // One that is described, to show the others are the exception.
        policy(5, 1, 0, 0, REAL, 150_000),
    ];
    let read = entries_from(&policies, &CHANNELS);
    let channels: Vec<Option<u32>> = read.value.iter().map(|entry| entry.channel).collect();
    // The channel number is kept when it is not negative.
    assert_eq!(channels, [None, Some(32), Some(40), Some(9), None, Some(0)]);
    for entry in &read.value[..5] {
        assert_eq!((entry.monitor_kind, entry.monitor_id), (None, None), "policy {}", entry.index);
        assert_eq!(entry.role, Other);
        // What policy info and the limits gave is still there.
        assert_eq!(entry.default_raw, Some(150_000));
        assert_eq!(entry.current_raw, Some(150_000));
    }
    assert_eq!(read.value[5].role, TotalBoardPower);
    assert_eq!(items(&read), ["policy_0", "policy_1", "policy_2", "policy_3", "policy_4"]);
    let text = |item: &str| read.error_for(item).unwrap().to_string();
    assert_eq!(text("policy_2"), "channel 40 is not among the channels the driver describes");
    assert_eq!(text("policy_0"), "channel -1 is not among the channels the driver describes");
    assert_eq!(text("policy_3"), "channel 9 is not among the channels the driver describes");
}

#[test]
fn an_unknown_unit_is_kept_as_other_and_gets_no_role() {
    let policies = [policy(0, 1, 0, 2, REAL, 150_000), policy(1, 1, 4, 0xFFFF_FFFF, REAL, 150_000)];
    let read = entries_from(&policies, &CHANNELS);
    assert!(read.is_complete());
    for entry in &read.value {
        assert_eq!(entry.unit, PowerPolicyUnit::Other);
        assert_eq!(entry.role, Other);
        // The raw values are kept, and belong to neither typed accessor.
        assert_eq!(entry.current_raw, Some(150_000));
        assert_eq!((entry.current_power_mw(), entry.current_current_ma()), (None, None));
    }
    assert_eq!(read.value[0].monitor_id, Some(0xF5));
}

#[test]
fn a_limit_of_all_ones_is_no_limit_and_no_error() {
    let policies = [policy(2, 0, 0, 0, REAL, 0xFFFF_FFFF), policy(3, 0, 1, 0, REAL, 0)];
    let read = entries_from(&policies, &CHANNELS);
    assert!(read.is_complete(), "{:?}", read.errors);
    assert_eq!(read.value[0].current_raw, None);
    assert_eq!(read.value[0].role, TotalBoardPower);
    // Zero is a number the driver gave; it is not turned into "none".
    assert_eq!(read.value[1].current_raw, Some(0));
}

#[test]
fn a_limit_of_another_policy_type_is_not_used() {
    let asked = [policy(2, 0x00, 0, 0, REAL, 0), policy(9, 0x04, 2, 1, (1_000, 12_434, 12_434), 0)];
    // The limits buffer answers policy 9 with a record of another type.
    let answered =
        [policy(2, 0x00, 0, 0, REAL, 150_000), policy(9, 0x0D, 2, 1, (0, 0, 0), 12_434)];
    let info = decode_policy_info(&info_buffer(&asked)).unwrap();
    let monitor = decode_monitor_info(&monitor_buffer(&CHANNELS)).unwrap();
    let limits = decode_policy_limits(&limits_buffer(&answered)).unwrap();
    let read = policy_entries(&info, Ok(monitor), Some(Ok(limits)));
    assert_eq!(read.value[0].current_raw, Some(150_000));
    assert_eq!(read.value[1].current_raw, None);
    // The policy keeps everything else, its role included.
    assert_eq!(read.value[1].role, BoardInputCurrent);
    assert_eq!(read.value[1].default_raw, Some(12_434));
    assert_eq!(items(&read), ["policy_9"]);
    let text = read.error_for("policy_9").unwrap().to_string();
    assert!(text.contains("type 0x0d") && text.contains("type 0x04"), "{text}");
    assert!(text.ends_with("so it is not used"), "{text}");
}

#[test]
fn a_policy_the_limits_buffer_does_not_name_has_no_limit_and_says_so() {
    let asked = [policy(2, 0x00, 0, 0, REAL, 150_000), policy(7, 0x0F, 3, 0, REAL, 76_000)];
    let info = decode_policy_info(&info_buffer(&asked)).unwrap();
    let monitor = decode_monitor_info(&monitor_buffer(&CHANNELS)).unwrap();
    // The driver answers with policy 2 only, though a record for 7 is there.
    let mut buffer = limits_buffer(&asked[..1]);
    write_limit_record(&mut buffer, &asked[1]);
    let limits = decode_policy_limits(&buffer).unwrap();
    let read = policy_entries(&info, Ok(monitor), Some(Ok(limits)));
    assert_eq!(read.value[0].current_raw, Some(150_000));
    assert_eq!(read.value[1].current_raw, None);
    assert_eq!(items(&read), ["policy_7"]);
    let text = read.error_for("policy_7").unwrap().to_string();
    assert_eq!(text, "the driver returned no limit for this policy");
}

#[test]
fn a_failed_read_is_reported_once_and_leaves_its_part_empty() {
    let info = decode_policy_info(&info_buffer(&LAPTOP_POLICIES)).unwrap();
    let monitor = || decode_monitor_info(&monitor_buffer(&LAPTOP_CHANNELS)).unwrap();
    let limits = || decode_policy_limits(&limits_buffer(&LAPTOP_POLICIES)).unwrap();
    let lost = GpuError::DeviceNotFound;

    // No monitor info: no kind, no id and so no role, and one error only.
    let read = policy_entries(&info, Err(lost.clone()), Some(Ok(limits())));
    assert_eq!(items(&read), ["monitor_info"]);
    assert_eq!(read.error_for(MONITOR_INFO_ITEM), Some(&lost));
    assert_eq!(read.value.len(), 13);
    assert!(read.value.iter().all(|e| e.monitor_kind.is_none() && e.monitor_id.is_none()));
    assert!(read.value.iter().all(|e| e.role == Other));
    // Channel numbers, limits and placeholders do not need monitor info.
    assert_eq!(read.value[2].channel, Some(0));
    assert_eq!(read.value[6].current_raw, Some(12_434));
    assert_eq!(read.value.iter().filter(|e| e.placeholder).count(), 7);

    // No limits: every limit in force is empty, roles are still given.
    let read = policy_entries(&info, Ok(monitor()), Some(Err(lost.clone())));
    assert_eq!(items(&read), ["policy_limits"]);
    assert_eq!(read.error_for(POLICY_LIMITS_ITEM), Some(&lost));
    assert!(read.value.iter().all(|e| e.current_raw.is_none()));
    assert_eq!(read.value[2].role, TotalBoardPower);
    assert_eq!(read.value[8].role, CoreRail);

    // Neither: both are named, in that order, and the table is still listed.
    let read = policy_entries(&info, Err(lost.clone()), Some(Err(lost)));
    assert_eq!(items(&read), ["monitor_info", "policy_limits"]);
    assert_eq!(read.value.len(), 13);
    assert_eq!(read.value[2].default_raw, Some(150_000));
}

#[test]
fn index_255_is_reported_and_has_no_entry() {
    let policies = [policy(0, 1, 0, 0, REAL, 150_000)];
    let mut buffer = info_buffer(&policies);
    set_mask_bit(&mut buffer, 0x04, 255);
    let info = decode_policy_info(&buffer).unwrap();
    let monitor = decode_monitor_info(&monitor_buffer(&CHANNELS)).unwrap();
    let limits = decode_policy_limits(&limits_buffer(&policies)).unwrap();
    let read = policy_entries(&info, Ok(monitor), Some(Ok(limits)));
    assert_eq!(read.value.iter().map(|e| e.index).collect::<Vec<_>>(), [0]);
    assert_eq!(items(&read), ["policy_255"]);
    let text = read.error_for("policy_255").unwrap().to_string();
    assert!(text.contains("index 255") && text.contains("never a policy"), "{text}");
    assert_eq!(policy_item(255), "policy_255");
}

#[test]
fn a_table_without_policies_is_empty_and_not_an_error() {
    let info = decode_policy_info(&info_buffer(&[])).unwrap();
    let monitor = decode_monitor_info(&monitor_buffer(&CHANNELS)).unwrap();
    // No limit was asked for, because there was no policy to ask about.
    let read = policy_entries(&info, Ok(monitor), None);
    assert!(read.value.is_empty() && read.is_complete());
}

#[test]
fn channel_codes_are_shown_bit_for_bit() {
    // A code the driver gives as a negative number is not dropped.
    let policies = [policy(0, 1, 6, 1, REAL, 150_000)];
    let read = entries_from(&policies, &[(6, 8, -3)]);
    assert!(read.is_complete());
    assert_eq!(read.value[0].monitor_kind, Some(8));
    assert_eq!(read.value[0].monitor_id, Some(0xFFFF_FFFD));
    assert_eq!(read.value[0].role, BoardInputCurrent);
}
