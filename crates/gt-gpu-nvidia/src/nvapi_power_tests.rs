//! Tests of the power policy decoders. Every buffer is built in memory.

use super::fixture::*;
use super::*;

const BAD: NvapiError = NvapiError::MalformedData;

/// One byte too short, one byte too long, empty, and another version word.
fn wrong_shapes(good: &[u8]) -> Vec<Vec<u8>> {
    let mut longer = good.to_vec();
    longer.push(0);
    let mut other_version = good.to_vec();
    other_version[2] ^= 0x01;
    let mut other_size = good.to_vec();
    other_size[0] ^= 0x04;
    vec![good[..good.len() - 1].to_vec(), longer, Vec::new(), other_version, other_size]
}

#[test]
fn the_sizes_are_the_ones_the_contract_gives() {
    assert_eq!(POLICY_INFO_LEN, 2_727_984);
    assert_eq!(MONITOR_INFO_LEN, 3_240);
    assert_eq!(POLICY_LIMITS_LEN, 2_393_824);
    // The last place of each table lies inside its buffer.
    assert!(0x4B0 + 255 * 0x296C <= POLICY_INFO_LEN);
    assert!(0x34 + 32 * 0x3C <= MONITOR_INFO_LEN);
    assert!(0xA68 + 255 * 0x2448 <= POLICY_LIMITS_LEN);
}

#[test]
fn a_mask_names_policy_i_at_bit_i_mod_32_of_word_i_div_32() {
    let mask = PolicyMask::naming([0, 31, 32, 200, 254]);
    assert_eq!(mask.words(), [0x8000_0001, 1, 0, 0, 0, 0, 1 << 8, 1 << 30]);
    assert_eq!(mask.indices().collect::<Vec<_>>(), [0, 31, 32, 200, 254]);
    assert_eq!(mask.count(), 5);
    assert!(mask.contains(200) && !mask.contains(199) && !mask.contains(255));
    assert!(!mask.contains(256) && !mask.contains(u32::MAX));
    assert!(!mask.is_empty() && PolicyMask::default().is_empty());
    assert_eq!(PolicyMask::from_words(mask.words()), (mask, false));
}

#[test]
fn a_mask_never_names_index_255() {
    // Asked for by index: left out, like anything above it.
    let asked = PolicyMask::naming([3, 255, 256, 1000, u32::MAX]);
    assert_eq!(asked, PolicyMask::naming([3]));
    assert_eq!(asked.words()[7], 0);
    // Read from a driver's words: dropped, and reported.
    let (mask, named_last_place) = PolicyMask::from_words([0, 0, 0, 0, 0, 0, 0, 0xC000_0000]);
    assert!(named_last_place);
    assert_eq!(mask, PolicyMask::naming([254]));
    assert_eq!(mask.indices().collect::<Vec<_>>(), [254]);
}

#[test]
fn policy_info_needs_its_exact_length_and_version() {
    let good = info_buffer(&[policy(2, 0, 0, 0, (5_000, 150_000, 175_000), 0)]);
    assert!(decode_policy_info(&good).is_ok());
    for wrong in wrong_shapes(&good) {
        assert_eq!(decode_policy_info(&wrong), Err(BAD), "{} bytes", wrong.len());
    }
    // The other two buffers are not policy info either.
    assert_eq!(decode_policy_info(&empty_limits_buffer()), Err(BAD));
    assert_eq!(decode_policy_info(&monitor_buffer(&[])), Err(BAD));
}

#[test]
fn the_policy_mask_selects_the_records() {
    let named = policy(9, 0x04, 5, 1, (1_000, 12_434, 12_434), 0);
    let last = policy(254, 0x11, 31, 0, (7, 8, 9), 0);
    let unnamed = policy(10, 0x0E, 1, 0, (1, 2, 3), 0);
    let mut buf = info_buffer(&[named, last]);
    // A record the mask does not name is not a policy, whatever it holds.
    write_info_record(&mut buf, &unnamed);
    let info = decode_policy_info(&buf).unwrap();
    assert_eq!(info.mask, PolicyMask::naming([9, 254]));
    assert!(!info.last_place_named);
    let expected = [
        PolicyRecord {
            index: 9,
            policy_type: 0x04,
            channel: 5,
            unit_code: 1,
            min: 1_000,
            default: 12_434,
            max: 12_434,
        },
        PolicyRecord {
            index: 254,
            policy_type: 0x11,
            channel: 31,
            unit_code: 0,
            min: 7,
            default: 8,
            max: 9,
        },
    ];
    assert_eq!(info.policies, expected);
    // No policy at all is an answer, not an error.
    let none = decode_policy_info(&empty_info_buffer()).unwrap();
    assert!(none.policies.is_empty() && none.mask.is_empty() && !none.last_place_named);
}

#[test]
fn index_255_is_ignored_and_reported() {
    let mut buf = info_buffer(&[policy(0, 0x0E, 1, 0, (1, 2, 3), 0)]);
    // The driver names place 255 and even fills a record there.
    set_mask_bit(&mut buf, 0x04, 255);
    write_info_record(&mut buf, &policy(255, 0x0D, 1, 0, (4, 5, 6), 0));
    let info = decode_policy_info(&buf).unwrap();
    assert!(info.last_place_named);
    assert_eq!(info.policies.iter().map(|p| p.index).collect::<Vec<_>>(), [0]);
    assert!(!info.mask.contains(255));
}

#[test]
fn units_and_channels_are_kept_as_read() {
    let policies = [
        policy(0, 1, 0, 0, (1, 2, 3), 0),
        policy(1, 1, 0, 1, (1, 2, 3), 0),
        policy(2, 1, -1, 2, (1, 2, 3), 0),
        policy(3, 1, 40, 0xFFFF_FFFF, (1, 2, 3), 0),
    ];
    let info = decode_policy_info(&info_buffer(&policies)).unwrap();
    let units: Vec<_> = info.policies.iter().map(PolicyRecord::unit).collect();
    use PowerPolicyUnit::{Milliampere, Milliwatt, Other};
    assert_eq!(units, [Milliwatt, Milliampere, Other, Other]);
    // The code itself is not lost.
    assert_eq!(info.policies[2].unit_code, 2);
    // A negative or out-of-range channel is for the caller to judge.
    assert_eq!(info.policies.iter().map(|p| p.channel).collect::<Vec<_>>(), [0, 0, -1, 40]);
}

#[test]
fn monitor_info_needs_its_exact_length_and_version() {
    let good = monitor_buffer(&[(0, 1, 0xF5)]);
    assert!(decode_monitor_info(&good).is_ok());
    for wrong in wrong_shapes(&good) {
        assert_eq!(decode_monitor_info(&wrong), Err(BAD), "{} bytes", wrong.len());
    }
}

#[test]
fn the_channel_mask_selects_the_channels() {
    let mut buf = monitor_buffer(&[(0, 1, 0xF5), (19, 6, 0x01), (31, -2, -3)]);
    // A record the mask does not name is not a channel.
    put_u32(&mut buf, 0x34 + 7 * 0x3C, 8);
    put_u32(&mut buf, 0x38 + 7 * 0x3C, 0xDA);
    let info = decode_monitor_info(&buf).unwrap();
    assert_eq!(info.mask, 0x8008_0001);
    let expected = [
        MonitorChannel { index: 0, kind: 1, id: 0xF5 },
        MonitorChannel { index: 19, kind: 6, id: 0x01 },
        MonitorChannel { index: 31, kind: -2, id: -3 },
    ];
    assert_eq!(info.channels, expected);
    assert_eq!(info.channel(19), Some(&expected[1]));
    assert_eq!(info.channel(7), None);
    assert_eq!(info.channel(32), None);
    let none = decode_monitor_info(&monitor_buffer(&[])).unwrap();
    assert!(none.channels.is_empty() && none.mask == 0);
}

#[test]
fn policy_limits_need_their_exact_length_and_version() {
    let good = limits_buffer(&[policy(2, 0, 0, 0, (0, 0, 0), 150_000)]);
    assert!(decode_policy_limits(&good).is_ok());
    for wrong in wrong_shapes(&good) {
        assert_eq!(decode_policy_limits(&wrong), Err(BAD), "{} bytes", wrong.len());
    }
    assert_eq!(decode_policy_limits(&empty_info_buffer()), Err(BAD));
}

#[test]
fn the_limits_mask_selects_the_records_and_no_limit_is_none() {
    let held = policy(13, 0x0D, 19, 1, (0, 0, 0), 189_000);
    let none = policy(2, 0x00, 0, 0, (0, 0, 0), 0xFFFF_FFFF);
    let zero = policy(254, 0x07, 0, 0, (0, 0, 0), 0);
    let mut buf = limits_buffer(&[held, none, zero]);
    write_limit_record(&mut buf, &policy(5, 0x0E, 1, 0, (0, 0, 0), 76_000));
    // Index 255 is no policy here either.
    set_mask_bit(&mut buf, 0x88, 255);
    write_limit_record(&mut buf, &policy(255, 0x0E, 1, 0, (0, 0, 0), 1));
    let limits = decode_policy_limits(&buf).unwrap();
    assert_eq!(limits.mask, PolicyMask::naming([2, 13, 254]));
    let expected = [
        PolicyLimit { index: 2, policy_type: 0x00, limit: None },
        PolicyLimit { index: 13, policy_type: 0x0D, limit: Some(189_000) },
        // Zero is a number the driver gave, not the "no limit" marker.
        PolicyLimit { index: 254, policy_type: 0x07, limit: Some(0) },
    ];
    assert_eq!(limits.limits, expected);
    assert_eq!(limits.limit_of(13), Some(&expected[1]));
    assert_eq!(limits.limit_of(5), None);
    assert_eq!(NO_LIMIT, u32::MAX);
}

#[test]
fn the_limits_request_is_the_version_word_the_asked_bits_and_nothing_else() {
    let asked = PolicyMask::naming([0, 2, 9, 13, 33, 254]);
    let request = policy_limits_request(&asked);
    assert_eq!(request.len(), 2_393_824);
    assert_eq!(get_u32(&request, 0), 0x0027_86E0);
    let words: Vec<u32> = (0..8).map(|n| get_u32(&request, 0x88 + n * 4)).collect();
    assert_eq!(words, [0x0000_2205, 0x0000_0002, 0, 0, 0, 0, 0, 0x4000_0000]);
    // Every byte outside the version word and the mask is zero.
    let outside = |i: &usize| !(0..4).contains(i) && !(0x88..0xA8).contains(i);
    assert!((0..request.len()).filter(outside).all(|i| request[i] == 0));
    // What goes out decodes as a buffer that names exactly what was asked.
    assert_eq!(decode_policy_limits(&request).unwrap().mask, asked);
    // Asking for nothing sends the version word alone.
    let nothing = policy_limits_request(&PolicyMask::default());
    assert_eq!(nothing, empty_limits_buffer());
}

#[test]
fn the_recorded_buffers_of_the_development_laptop_decode_to_its_table() {
    let info = decode_policy_info(&info_buffer(&LAPTOP_POLICIES)).unwrap();
    assert_eq!(info.mask.words(), [LAPTOP_POLICY_MASK_WORD_0, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(info.policies.len(), 13);
    for (record, recorded) in info.policies.iter().zip(&LAPTOP_POLICIES) {
        assert_eq!(record.index, recorded.index);
        assert_eq!(record.policy_type, recorded.policy_type);
        assert_eq!(record.channel, recorded.channel);
        assert_eq!((record.min, record.default, record.max), recorded.range);
    }
    let monitor = decode_monitor_info(&monitor_buffer(&LAPTOP_CHANNELS)).unwrap();
    assert_eq!(monitor.mask, LAPTOP_CHANNEL_MASK);
    assert_eq!(monitor.channels.len(), 8);
    assert_eq!(monitor.channel(5), Some(&MonitorChannel { index: 5, kind: 8, id: 0xDA }));
    // The request for every policy the laptop reports names the same bits.
    let request = policy_limits_request(&info.mask);
    assert_eq!(get_u32(&request, 0x88), LAPTOP_POLICY_MASK_WORD_0);
    let limits = decode_policy_limits(&limits_buffer(&LAPTOP_POLICIES)).unwrap();
    assert_eq!(limits.mask, info.mask);
    assert_eq!(limits.limit_of(2).unwrap().limit, None);
    assert_eq!(limits.limit_of(16).unwrap().limit, Some(267_000));
}

#[test]
fn a_refused_version_word_is_named_and_everything_else_is_passed_on() {
    let refused = outcome("power policy info", crate::nvapi::map_status(-9));
    assert_eq!(refused, Err(NvapiError::VersionRefused("power policy info")));
    let text = refused.unwrap_err().to_string();
    let sentence =
        "this driver refused the version of the `power policy info` buffer that this build knows";
    assert_eq!(text, sentence);
    // Success and every other answer stay what they are.
    assert_eq!(outcome("x", Ok(())), Ok(()));
    for status in [-1, -3, -4, -5, -6, -8, -10, -104, -137] {
        let answer = crate::nvapi::map_status(status);
        assert_eq!(outcome("x", answer.clone()), answer, "status {status}");
    }
}
