//! Power policy buffers built in memory for tests. No test needs an NVIDIA
//! GPU.
//!
//! The offsets, sizes and version words written here are the interface facts
//! as literal numbers, and deliberately not the decoder's constants: a
//! decoder constant that is wrong then fails a test instead of agreeing with
//! itself.

/// One policy as a test wants the driver to report it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Policy {
    /// Place in the table.
    pub index: u32,
    /// Policy type code, in policy info and in the limits buffer alike.
    pub policy_type: u32,
    /// Monitor channel.
    pub channel: i32,
    /// Unit code: 0 is milliwatts, 1 is milliamperes.
    pub unit: u32,
    /// Minimum, default and maximum.
    pub range: (u32, u32, u32),
    /// What the limits buffer holds as the limit in force.
    pub limit: u32,
}

/// Shorthand for a [`Policy`], in the order the recorded table is written.
pub(crate) const fn policy(
    index: u32,
    policy_type: u32,
    channel: i32,
    unit: u32,
    range: (u32, u32, u32),
    limit: u32,
) -> Policy {
    Policy { index, policy_type, channel, unit, range, limit }
}

/// The policy table of the development laptop (RTX 4090 Laptop GPU, driver
/// 621.14) as the three reads returned it on 2026-11-14.
pub(crate) const LAPTOP_POLICIES: [Policy; 13] = [
    policy(0, 0x0E, 1, 0, (1, 5_001_000, 5_001_000), 5_001_000),
    policy(1, 0x03, 12, 0, (1, 1_001_000, 1_001_000), 1_001_000),
    policy(2, 0x00, 0, 0, (5_000, 150_000, 175_000), 0xFFFF_FFFF),
    policy(3, 0x0D, 1, 0, (1, 5_001_000, 5_001_000), 5_001_000),
    policy(4, 0x0D, 1, 0, (1, 5_001_000, 5_001_000), 5_001_000),
    policy(7, 0x0F, 3, 0, (1_000, 76_000, 76_000), 76_000),
    policy(9, 0x04, 5, 1, (1_000, 12_434, 12_434), 12_434),
    policy(12, 0x0E, 19, 1, (1_000, 5_001_000, 5_001_000), 5_001_000),
    policy(13, 0x0D, 19, 1, (1, 189_000, 189_000), 189_000),
    policy(14, 0x0E, 1, 0, (1, 5_001_000, 5_001_000), 5_001_000),
    policy(15, 0x0E, 1, 0, (1, 5_001_000, 5_001_000), 5_001_000),
    policy(16, 0x04, 18, 0, (10_000, 267_000, 400_000), 267_000),
    policy(18, 0x0D, 19, 1, (1, 5_001_000, 5_001_000), 5_001_000),
];

/// The monitor channels of the development laptop, recorded the same day:
/// channel number, kind, id.
pub(crate) const LAPTOP_CHANNELS: [(u32, i32, i32); 8] = [
    (0, 1, 0xF5),
    (1, 1, 0xF6),
    (3, 8, 0xF7),
    (5, 8, 0xDA),
    (10, 7, 0xFE),
    (12, 1, 0xF1),
    (18, 6, 0x01),
    (19, 6, 0x01),
];

/// Word 0 of the policy mask the laptop's driver returned.
pub(crate) const LAPTOP_POLICY_MASK_WORD_0: u32 = 0x0005_F29F;
/// The channel mask the laptop's driver returned.
pub(crate) const LAPTOP_CHANNEL_MASK: u32 = 0x000C_142B;

/// Writes a little-endian `u32` at `offset`.
pub(crate) fn put_u32(buf: &mut [u8], offset: usize, value: u32) {
    buf[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

/// Reads a little-endian `u32` at `offset`.
pub(crate) fn get_u32(buf: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(buf[offset..offset + 4].try_into().unwrap())
}

/// Sets the bit of `index` in the 256-bit mask that starts at `mask_offset`.
pub(crate) fn set_mask_bit(buf: &mut [u8], mask_offset: usize, index: u32) {
    let word = mask_offset + (index / 32) as usize * 4;
    let value = get_u32(buf, word) | 1 << (index % 32);
    put_u32(buf, word, value);
}

/// A policy info buffer with its version word and nothing else.
pub(crate) fn empty_info_buffer() -> Vec<u8> {
    let mut buf = vec![0u8; 0x29_A030];
    put_u32(&mut buf, 0, 0x002B_A030);
    buf
}

/// Writes the policy info record of `policy` without naming it in the mask.
pub(crate) fn write_info_record(buf: &mut [u8], policy: &Policy) {
    let record = 0x4B0 + policy.index as usize * 0x296C;
    put_u32(buf, record, policy.policy_type);
    put_u32(buf, record + 0x04, policy.channel as u32);
    put_u32(buf, record + 0x08, policy.unit);
    put_u32(buf, record + 0x0C, policy.range.0);
    put_u32(buf, record + 0x10, policy.range.1);
    put_u32(buf, record + 0x14, policy.range.2);
}

/// A policy info buffer that reports `policies`.
pub(crate) fn info_buffer(policies: &[Policy]) -> Vec<u8> {
    let mut buf = empty_info_buffer();
    for policy in policies {
        set_mask_bit(&mut buf, 0x04, policy.index);
        write_info_record(&mut buf, policy);
    }
    buf
}

/// A monitor info buffer that describes `channels` (number, kind, id).
pub(crate) fn monitor_buffer(channels: &[(u32, i32, i32)]) -> Vec<u8> {
    let mut buf = vec![0u8; 0xCA8];
    put_u32(&mut buf, 0, 0x0003_0CA8);
    let mut mask = 0u32;
    for &(channel, kind, id) in channels {
        mask |= 1 << channel;
        put_u32(&mut buf, 0x34 + channel as usize * 0x3C, kind as u32);
        put_u32(&mut buf, 0x38 + channel as usize * 0x3C, id as u32);
    }
    put_u32(&mut buf, 0x10, mask);
    buf
}

/// A policy limits buffer with its version word and nothing else.
pub(crate) fn empty_limits_buffer() -> Vec<u8> {
    let mut buf = vec![0u8; 0x24_86E0];
    put_u32(&mut buf, 0, 0x0027_86E0);
    buf
}

/// Writes the limits record of `policy` without naming it in the mask.
pub(crate) fn write_limit_record(buf: &mut [u8], policy: &Policy) {
    let record = 0xA68 + policy.index as usize * 0x2448;
    put_u32(buf, record, policy.policy_type);
    put_u32(buf, record + 0x44, policy.limit);
}

/// A policy limits buffer as the driver returns it for `policies`.
pub(crate) fn limits_buffer(policies: &[Policy]) -> Vec<u8> {
    let mut buf = empty_limits_buffer();
    for policy in policies {
        set_mask_bit(&mut buf, 0x88, policy.index);
        write_limit_record(&mut buf, policy);
    }
    buf
}
