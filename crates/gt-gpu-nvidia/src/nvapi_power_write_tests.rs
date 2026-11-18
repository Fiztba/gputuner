//! Tests of the buffer a policy limit write would send. Every buffer is
//! built in memory; no test calls `PhysicalGpu::set_power_policy_limit`, so
//! the set call is never made.

use super::super::fixture::*;
use super::*;
use crate::nvapi::power::decode_policy_limits;

/// The laptop's `total_board_power` policy: index 2, type 0, 5 to 175 W.
const BOARD: Policy = LAPTOP_POLICIES[2];

/// The limits buffer as the get call returns it for `policy` alone, with
/// `limit` in its record.
fn read_for(policy: Policy, limit: u32) -> Vec<u8> {
    limits_buffer(&[Policy { limit, ..policy }])
}

/// The laptop's board policy holding 175 W of its own, as it did on
/// 2026-11-18 after the development probe.
fn board_read() -> Vec<u8> {
    read_for(BOARD, 175_000)
}

fn refused(refusal: PolicyLimitRefusal) -> NvapiResult<Vec<u8>> {
    Err(NvapiError::PolicyLimitRefused(refusal))
}

/// The positions at which two buffers of one length differ.
fn differing(a: &[u8], b: &[u8]) -> Vec<usize> {
    assert_eq!(a.len(), b.len());
    (0..a.len()).filter(|&i| a[i] != b[i]).collect()
}

/// Where the limit of the policy at `index` lies: the interface fact as a
/// literal, not the encoder's constants.
fn limit_field(index: u32) -> std::ops::Range<usize> {
    let at = 0xA68 + index as usize * 0x2448 + 0x44;
    at..at + 4
}

#[test]
fn only_the_four_bytes_of_the_limit_differ_from_what_was_read() {
    let read = board_read();
    // 175 W to 170 W: 98 AB 02 00 becomes 10 98 02 00.
    let send = policy_limits_to_send(&read, 2, 0, 170_000).unwrap();
    assert_eq!(send.len(), read.len());
    let field = limit_field(2);
    assert_eq!(differing(&read, &send), [field.start, field.start + 1]);
    assert_eq!(&send[field.clone()], &[0x10, 0x98, 0x02, 0x00]);
    assert_eq!(get_u32(&send, field.start), 170_000);
    let decoded = decode_policy_limits(&send).unwrap();
    assert_eq!(decoded.limit_of(2).unwrap().limit, Some(170_000));
    assert_eq!(decoded.mask, PolicyMask::naming([2]));
    // Whatever the value, nothing outside its own four bytes moves.
    for limit in [1, 5_000, 100_000, 174_999, 175_001, 400_000, 0xFFFF_FFFE] {
        let send = policy_limits_to_send(&read, 2, 0, limit).unwrap();
        assert!(differing(&read, &send).iter().all(|i| field.contains(i)), "{limit}");
        assert_eq!(get_u32(&send, field.start), limit);
    }
}

#[test]
fn a_policy_with_no_limit_of_its_own_takes_one_and_nothing_else_moves() {
    // After a driver load the laptop's board policy reads "none".
    let read = read_for(BOARD, NO_LIMIT);
    let send = policy_limits_to_send(&read, 2, 0, 175_000).unwrap();
    let field = limit_field(2);
    assert!(differing(&read, &send).iter().all(|i| field.contains(i)));
    assert_eq!(get_u32(&send, field.start), 175_000);
}

#[test]
fn the_limit_that_is_there_sends_the_buffer_unchanged() {
    let read = board_read();
    assert_eq!(policy_limits_to_send(&read, 2, 0, 175_000), Ok(read.clone()));
    // Any policy, at any place, in either unit.
    for policy in [LAPTOP_POLICIES[6], LAPTOP_POLICIES[8], policy(254, 0x11, 3, 0, (1, 2, 3), 9)] {
        let read = limits_buffer(&[policy]);
        let send = policy_limits_to_send(&read, policy.index, policy.policy_type, policy.limit);
        assert_eq!(send, Ok(read), "policy {}", policy.index);
    }
}

#[test]
fn unknown_bytes_anywhere_go_back_exactly_as_they_were_read() {
    // Whatever a driver puts in the bytes this app does not know: the rest
    // of the header, the other places of the table, the rest of the
    // policy's own record, to the last byte of the buffer.
    let mut read = board_read();
    for (i, byte) in read.iter_mut().enumerate().skip(4) {
        *byte = 0xA0 ^ (i as u8) ^ ((i >> 8) as u8) ^ ((i >> 16) as u8);
    }
    // The mask names policy 2 alone, and its record is of type 0.
    for word in 0..8 {
        put_u32(&mut read, 0x88 + word * 4, if word == 0 { 1 << 2 } else { 0 });
    }
    let record = 0xA68 + 2 * 0x2448;
    put_u32(&mut read, record, 0);
    assert_ne!(read[read.len() - 1], 0);
    let send = policy_limits_to_send(&read, 2, 0, 150_000).unwrap();
    let field = limit_field(2);
    assert_eq!(send[..field.start], read[..field.start]);
    assert_eq!(send[field.end..], read[field.end..]);
    assert_eq!(get_u32(&send, field.start), 150_000);
}

#[test]
fn a_buffer_of_another_length_or_version_is_refused() {
    let bad = Err(NvapiError::MalformedData);
    let read = board_read();
    assert_eq!(policy_limits_to_send(&read[..read.len() - 1], 2, 0, 170_000), bad);
    let mut longer = read.clone();
    longer.push(0);
    assert_eq!(policy_limits_to_send(&longer, 2, 0, 170_000), bad);
    assert_eq!(policy_limits_to_send(&[], 2, 0, 170_000), bad);
    // The other two policy buffers are not this one.
    assert_eq!(policy_limits_to_send(&info_buffer(&[BOARD]), 2, 0, 170_000), bad);
    // Another version word: another structure, and another size in it.
    for (byte, flip) in [(2, 0x01), (0, 0x04), (3, 0x80)] {
        let mut other = read.clone();
        other[byte] ^= flip;
        assert_eq!(policy_limits_to_send(&other, 2, 0, 170_000), bad, "byte {byte}");
    }
}

#[test]
fn a_mask_that_is_not_exactly_this_policys_bit_is_refused() {
    let not_one = refused(PolicyLimitRefusal::NotOnePolicy(2));
    // Every policy the laptop reports, as the read for all of them returns.
    let all = limits_buffer(&LAPTOP_POLICIES);
    assert_eq!(policy_limits_to_send(&all, 2, 0, 170_000), not_one);
    // Policy 2 and one more, wherever the other bit is.
    for other in [0, 3, 31, 32, 200, 254, 255] {
        let mut read = board_read();
        set_mask_bit(&mut read, 0x88, other);
        assert_eq!(policy_limits_to_send(&read, 2, 0, 170_000), not_one, "bit {other}");
    }
    // Another policy's bit alone, and no bit at all.
    let other = read_for(LAPTOP_POLICIES[3], 5_001_000);
    assert_eq!(policy_limits_to_send(&other, 2, 0, 170_000), not_one);
    let mut empty = empty_limits_buffer();
    write_limit_record(&mut empty, &Policy { limit: 175_000, ..BOARD });
    assert_eq!(policy_limits_to_send(&empty, 2, 0, 170_000), not_one);
}

#[test]
fn a_record_of_another_type_is_refused() {
    let read = board_read();
    for expected in [1, 0x0E, 0xFFFF_FFFF] {
        let other = PolicyLimitRefusal::OtherType { index: 2, expected, found: 0 };
        assert_eq!(policy_limits_to_send(&read, 2, expected, 170_000), refused(other));
    }
    let core = read_for(LAPTOP_POLICIES[8], 189_000);
    let other = PolicyLimitRefusal::OtherType { index: 13, expected: 0x04, found: 0x0D };
    assert_eq!(policy_limits_to_send(&core, 13, 0x04, 188_000), refused(other));
}

#[test]
fn zero_no_limit_and_no_place_are_refused_before_the_buffer_is_looked_at() {
    let read = board_read();
    assert_eq!(policy_limits_to_send(&read, 2, 0, 0), refused(PolicyLimitRefusal::Zero));
    assert_eq!(policy_limits_to_send(&read, 2, 0, NO_LIMIT), refused(PolicyLimitRefusal::NoLimit));
    for index in [255, 256, 1_000, u32::MAX] {
        let no_place = refused(PolicyLimitRefusal::NoSuchPlace(index));
        assert_eq!(policy_limits_to_send(&read, index, 0, 170_000), no_place, "{index}");
    }
    // Even with a buffer that would be refused for its own reasons.
    assert_eq!(policy_limits_to_send(&[], 2, 0, 0), refused(PolicyLimitRefusal::Zero));
    assert_eq!(policy_limits_to_send(&[], 2, 0, NO_LIMIT), refused(PolicyLimitRefusal::NoLimit));
    let no_place = refused(PolicyLimitRefusal::NoSuchPlace(255));
    assert_eq!(policy_limits_to_send(&[], 255, 0, 1), no_place);
    // The last place of the table is a place.
    let last = read_for(policy(254, 7, 0, 0, (1, 2, 3), 2), 2);
    assert!(policy_limits_to_send(&last, 254, 7, 3).is_ok());
}

#[test]
fn the_refusals_read_as_plain_sentences() {
    use PolicyLimitRefusal::*;
    let cases = [
        (Zero, "a power policy limit of 0 is never set"),
        (
            NoLimit,
            "a power policy cannot be set back to \"no limit of its own\"; the driver does not \
             take that value",
        ),
        (NoSuchPlace(255), "255 is not a place in the driver's power policy table"),
        (
            NotOnePolicy(2),
            "the power policy limits read for policy 2 did not name that policy alone",
        ),
        (
            OtherType { index: 2, expected: 0, found: 0x0d },
            "the limit record of policy 2 is of type 0x0d, and policy info reported type 0x00",
        ),
    ];
    for (refusal, sentence) in cases {
        assert_eq!(refusal.to_string(), sentence);
        assert_eq!(NvapiError::from(refusal).to_string(), sentence);
    }
}

#[test]
fn the_statuses_of_the_set_call_are_told_apart() {
    // What the set call answered on the development laptop on 2026-11-18:
    // success, -1 for a limit of "none", -137 to a process not elevated.
    assert_eq!(crate::nvapi::map_status(0), Ok(()));
    assert_eq!(crate::nvapi::map_status(-1), Err(NvapiError::Other(-1)));
    assert_eq!(crate::nvapi::map_status(-137), Err(NvapiError::NoPermission));
}

/// Asking whether the driver offers the set call looks the function up and
/// calls nothing. Machine independent.
#[test]
fn asking_for_the_set_call_calls_nothing() {
    let Ok(api) = crate::nvapi::Nvapi::load() else { return };
    let Ok(gpus) = api.physical_gpus() else { return };
    for gpu in gpus {
        let offered = gpu.can_set_power_policy_limit();
        assert_eq!(gpu.can_set_power_policy_limit(), offered);
    }
}
