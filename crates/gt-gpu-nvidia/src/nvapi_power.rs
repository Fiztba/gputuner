//! NVAPI power policy queries, and in [`write`] the call that sets a
//! policy's limit.
//!
//! The driver keeps a table of power policies. Each caps one measured
//! quantity, a power or a current. Three get calls read the table:
//!
//! - *policy info*: which policies exist, and for each its type, the monitor
//!   channel it watches, its unit, and its minimum, default and maximum;
//! - *monitor info*: what each monitor channel measures, as a kind and an id;
//! - *policy limits*: the limit in force of every policy the caller names.
//!
//! Every call in this file is a get entry of the project's verified table.
//! Each takes a zeroed buffer that starts with its version word. The results
//! are decoded by the pure functions below, which require the buffer's exact
//! length and version word and bounds-check every read. Nothing in this file
//! writes: the one call that sets a policy's limit is resolved and called in
//! [`write`] alone.
//!
//! The sizes, version words and offsets were confirmed by reads on the
//! development laptop (RTX 4090 Laptop GPU, driver 621.14, 2026-11-14). Asked
//! with a version word it does not know, that driver refused each of the
//! three calls with status -9 and left the buffer untouched. Such a refusal
//! comes back as [`NvapiError::VersionRefused`]: nothing is decoded, and it
//! counts as "this driver does not have it", not as a read that failed.
//!
//! The policy info and policy limits buffers are megabytes long. They are
//! allocated on the heap, never on the stack.

use gt_core::decode::{read_i32_le, read_u32_le, set_bits};
use gt_core::power_policy::PowerPolicyUnit;

use super::{NvapiError, NvapiResult, PhysicalGpu};

// Function ids (get entries only).
const ID_POLICY_INFO: u32 = 0x67F3_1384;
const ID_MONITOR_INFO: u32 = 0xC12E_B19E;
const ID_POLICY_LIMITS: u32 = 0x8B3E_7343;

// What the three calls are called in errors.
const POLICY_INFO_NAME: &str = "power policy info";
const MONITOR_INFO_NAME: &str = "power monitor info";
const POLICY_LIMITS_NAME: &str = "power policy limits";

/// The status these calls answer to a version word the driver does not
/// know (seen on the development laptop; see the module documentation).
const STATUS_VERSION_REFUSED: i32 = -9;

/// Policy info buffer size and version.
pub const POLICY_INFO_LEN: usize = 0x29_A030;
const POLICY_INFO_VERSION: u32 = 0x002B_A030;
/// Monitor info buffer size and version.
pub const MONITOR_INFO_LEN: usize = 0xCA8;
const MONITOR_INFO_VERSION: u32 = 0x0003_0CA8;
/// Policy limits buffer size and version.
pub const POLICY_LIMITS_LEN: usize = 0x24_86E0;
const POLICY_LIMITS_VERSION: u32 = 0x0027_86E0;

/// Places in the driver's policy table. Its masks have one bit more, for
/// index 255, which is never a policy.
pub const POLICY_PLACES: u32 = 255;
/// What the limit field of a policy reads when the driver holds no limit of
/// its own for that policy.
pub const NO_LIMIT: u32 = 0xFFFF_FFFF;

/// Words in a policy mask: 256 bits.
const MASK_WORDS: usize = 8;
/// Bit of the last mask word that stands for index 255.
const LAST_PLACE_BIT: u32 = 1 << 31;

// Policy info: the mask of the policies that exist, then one record a place.
const INFO_MASK_OFFSET: usize = 0x04;
const INFO_RECORDS_OFFSET: usize = 0x4B0;
const INFO_RECORD_STRIDE: usize = 0x296C;
const INFO_TYPE: usize = 0x00;
const INFO_CHANNEL: usize = 0x04;
const INFO_UNIT: usize = 0x08;
const INFO_MIN: usize = 0x0C;
const INFO_DEFAULT: usize = 0x10;
const INFO_MAX: usize = 0x14;
/// Unit code of a policy whose values are milliwatts.
const UNIT_MILLIWATT: u32 = 0;
/// Unit code of a policy whose values are milliamperes.
const UNIT_MILLIAMPERE: u32 = 1;

// Monitor info: the mask of the channels that exist (one word, so channels
// 0 to 31), then one record a channel.
const MONITOR_MASK_OFFSET: usize = 0x10;
const MONITOR_KIND_OFFSET: usize = 0x34;
const MONITOR_ID_OFFSET: usize = 0x38;
const MONITOR_STRIDE: usize = 0x3C;

// Policy limits: the mask of the policies asked for, then one record a place.
const LIMITS_MASK_OFFSET: usize = 0x88;
const LIMITS_RECORDS_OFFSET: usize = 0xA68;
const LIMITS_RECORD_STRIDE: usize = 0x2448;
const LIMITS_TYPE: usize = 0x00;
const LIMITS_VALUE: usize = 0x44;

/// Which places of the policy table a buffer names: policy `i` is bit
/// `i % 32` of word `i / 32`. Index 255 is never a policy, so a mask of this
/// type never names it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PolicyMask {
    words: [u32; MASK_WORDS],
}

impl PolicyMask {
    /// The mask held in `words`, as the driver lays it out. The bit of
    /// index 255 is dropped; the second value says whether it was set.
    pub fn from_words(mut words: [u32; MASK_WORDS]) -> (Self, bool) {
        let last = &mut words[MASK_WORDS - 1];
        let named_last_place = *last & LAST_PLACE_BIT != 0;
        *last &= !LAST_PLACE_BIT;
        (Self { words }, named_last_place)
    }

    /// The mask that names exactly `indices`. An index of 255 or above is
    /// not a place that can hold a policy and is left out.
    pub fn naming(indices: impl IntoIterator<Item = u32>) -> Self {
        let mut words = [0u32; MASK_WORDS];
        for index in indices.into_iter().filter(|index| *index < POLICY_PLACES) {
            if let Some(word) = words.get_mut((index / 32) as usize) {
                *word |= 1 << (index % 32);
            }
        }
        Self { words }
    }

    /// The eight words, as the driver lays them out.
    pub fn words(&self) -> [u32; MASK_WORDS] {
        self.words
    }

    /// True when the mask names policy `index`.
    pub fn contains(&self, index: u32) -> bool {
        let word = self.words.get((index / 32) as usize);
        word.is_some_and(|word| word & (1 << (index % 32)) != 0)
    }

    /// The indices the mask names, lowest first.
    pub fn indices(&self) -> impl Iterator<Item = u32> + '_ {
        let words = self.words.iter().zip((0u32..).step_by(32));
        words.flat_map(|(word, base)| set_bits(u64::from(*word)).map(move |bit| base + bit))
    }

    /// How many policies the mask names.
    pub fn count(&self) -> usize {
        self.words.iter().map(|word| word.count_ones() as usize).sum()
    }

    /// True when the mask names no policy.
    pub fn is_empty(&self) -> bool {
        self.words.iter().all(|word| *word == 0)
    }
}

/// One policy as policy info describes it. Values are raw, in the policy's
/// own unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PolicyRecord {
    /// Zero-based place in the driver's table.
    pub index: u32,
    /// Driver-specific policy type code.
    pub policy_type: u32,
    /// The monitor channel the policy watches: an index into monitor info.
    /// It is kept as read, so it can be negative or out of range.
    pub channel: i32,
    /// The unit code as read; see [`PolicyRecord::unit`].
    pub unit_code: u32,
    /// Lowest limit accepted.
    pub min: u32,
    /// Factory default limit.
    pub default: u32,
    /// Highest limit accepted.
    pub max: u32,
}

impl PolicyRecord {
    /// The unit of the policy's values. A code this build does not know is
    /// [`PowerPolicyUnit::Other`].
    pub fn unit(&self) -> PowerPolicyUnit {
        match self.unit_code {
            UNIT_MILLIWATT => PowerPolicyUnit::Milliwatt,
            UNIT_MILLIAMPERE => PowerPolicyUnit::Milliampere,
            _ => PowerPolicyUnit::Other,
        }
    }
}

/// A decoded policy info buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyInfo {
    /// Which policies exist.
    pub mask: PolicyMask,
    /// True when the driver's mask also named index 255, which is never a
    /// policy. That bit was ignored.
    pub last_place_named: bool,
    /// The policies that exist, in table order.
    pub policies: Vec<PolicyRecord>,
}

/// What one monitor channel measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorChannel {
    /// Zero-based channel number.
    pub index: u32,
    /// Driver-specific kind code of the channel.
    pub kind: i32,
    /// Identifier of what the channel measures.
    pub id: i32,
}

/// A decoded monitor info buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorInfo {
    /// Which channels exist: bit `n` stands for channel `n`.
    pub mask: u32,
    /// The channels that exist, lowest first.
    pub channels: Vec<MonitorChannel>,
}

impl MonitorInfo {
    /// The channel numbered `index`, when the driver describes it.
    pub fn channel(&self, index: u32) -> Option<&MonitorChannel> {
        self.channels.iter().find(|channel| channel.index == index)
    }
}

/// The limit in force of one policy, as the policy limits buffer holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PolicyLimit {
    /// Zero-based place in the driver's table.
    pub index: u32,
    /// The policy type the record carries. It has to equal the type policy
    /// info gave for this index before the limit may be believed.
    pub policy_type: u32,
    /// The limit in force, raw, in the policy's own unit. `None` when the
    /// driver holds no limit of its own for the policy (the field then
    /// reads [`NO_LIMIT`]).
    pub limit: Option<u32>,
}

/// A decoded policy limits buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyLimits {
    /// Which policies the buffer names after the call.
    pub mask: PolicyMask,
    /// One entry for each policy the buffer names, in table order.
    pub limits: Vec<PolicyLimit>,
}

impl PolicyLimits {
    /// The entry of policy `index`, when the buffer names it.
    pub fn limit_of(&self, index: u32) -> Option<&PolicyLimit> {
        self.limits.iter().find(|limit| limit.index == index)
    }
}

fn u32_at(buf: &[u8], offset: usize) -> NvapiResult<u32> {
    read_u32_le(buf, offset).ok_or(NvapiError::MalformedData)
}

fn i32_at(buf: &[u8], offset: usize) -> NvapiResult<i32> {
    read_i32_le(buf, offset).ok_or(NvapiError::MalformedData)
}

/// Refuses a buffer that is not exactly `len` bytes long or does not start
/// with `version`: it is then not the structure this build knows.
fn check_buffer(buf: &[u8], len: usize, version: u32) -> NvapiResult<()> {
    if buf.len() != len || u32_at(buf, 0)? != version {
        return Err(NvapiError::MalformedData);
    }
    Ok(())
}

/// Reads the eight words of a policy mask at `offset`.
fn mask_at(buf: &[u8], offset: usize) -> NvapiResult<(PolicyMask, bool)> {
    let mut words = [0u32; MASK_WORDS];
    for (n, word) in words.iter_mut().enumerate() {
        *word = u32_at(buf, offset + n * 4)?;
    }
    Ok(PolicyMask::from_words(words))
}

/// Returns a zeroed heap buffer of `len` bytes with `version` at offset 0.
fn versioned(len: usize, version: u32) -> Vec<u8> {
    let mut buf = vec![0u8; len];
    if let Some(head) = buf.get_mut(..4) {
        head.copy_from_slice(&version.to_le_bytes());
    }
    buf
}

/// Decodes a policy info buffer: the policies that exist, each with its
/// type, channel, unit, minimum, default and maximum. Only places the mask
/// names are read. A set bit for index 255 is ignored and reported in
/// [`PolicyInfo::last_place_named`].
pub fn decode_policy_info(buf: &[u8]) -> NvapiResult<PolicyInfo> {
    check_buffer(buf, POLICY_INFO_LEN, POLICY_INFO_VERSION)?;
    let (mask, last_place_named) = mask_at(buf, INFO_MASK_OFFSET)?;
    let mut policies = Vec::with_capacity(mask.count());
    for index in mask.indices() {
        let record = INFO_RECORDS_OFFSET + index as usize * INFO_RECORD_STRIDE;
        policies.push(PolicyRecord {
            index,
            policy_type: u32_at(buf, record + INFO_TYPE)?,
            channel: i32_at(buf, record + INFO_CHANNEL)?,
            unit_code: u32_at(buf, record + INFO_UNIT)?,
            min: u32_at(buf, record + INFO_MIN)?,
            default: u32_at(buf, record + INFO_DEFAULT)?,
            max: u32_at(buf, record + INFO_MAX)?,
        });
    }
    Ok(PolicyInfo { mask, last_place_named, policies })
}

/// Decodes a monitor info buffer: the kind and id of every channel the
/// buffer's mask names.
pub fn decode_monitor_info(buf: &[u8]) -> NvapiResult<MonitorInfo> {
    check_buffer(buf, MONITOR_INFO_LEN, MONITOR_INFO_VERSION)?;
    let mask = u32_at(buf, MONITOR_MASK_OFFSET)?;
    let mut channels = Vec::with_capacity(mask.count_ones() as usize);
    for index in set_bits(u64::from(mask)) {
        let record = index as usize * MONITOR_STRIDE;
        channels.push(MonitorChannel {
            index,
            kind: i32_at(buf, MONITOR_KIND_OFFSET + record)?,
            id: i32_at(buf, MONITOR_ID_OFFSET + record)?,
        });
    }
    Ok(MonitorInfo { mask, channels })
}

/// Decodes a policy limits buffer as the get call returned it: the type and
/// the limit in force of every policy the buffer's mask names. A limit that
/// reads [`NO_LIMIT`] is `None`. Whether a record's type is the one policy
/// info reported is for the caller to check.
pub fn decode_policy_limits(buf: &[u8]) -> NvapiResult<PolicyLimits> {
    check_buffer(buf, POLICY_LIMITS_LEN, POLICY_LIMITS_VERSION)?;
    let (mask, _) = mask_at(buf, LIMITS_MASK_OFFSET)?;
    let mut limits = Vec::with_capacity(mask.count());
    for index in mask.indices() {
        let record = LIMITS_RECORDS_OFFSET + index as usize * LIMITS_RECORD_STRIDE;
        let raw = u32_at(buf, record + LIMITS_VALUE)?;
        limits.push(PolicyLimit {
            index,
            policy_type: u32_at(buf, record + LIMITS_TYPE)?,
            limit: (raw != NO_LIMIT).then_some(raw),
        });
    }
    Ok(PolicyLimits { mask, limits })
}

/// What one of the three get calls came to. A driver that does not know the
/// buffer's version word answers [`STATUS_VERSION_REFUSED`]: that becomes
/// [`NvapiError::VersionRefused`], named after the call. Every other answer
/// is passed on as it is. Pure.
fn outcome(name: &'static str, called: NvapiResult<()>) -> NvapiResult<()> {
    match called {
        Err(NvapiError::Other(STATUS_VERSION_REFUSED)) => Err(NvapiError::VersionRefused(name)),
        other => other,
    }
}

/// Builds the buffer the policy limits get call takes: the version word,
/// the mask of the policies asked for, and zeros everywhere else. Pure.
pub fn policy_limits_request(asked: &PolicyMask) -> Vec<u8> {
    let mut buf = versioned(POLICY_LIMITS_LEN, POLICY_LIMITS_VERSION);
    for (n, word) in asked.words().iter().enumerate() {
        let at = LIMITS_MASK_OFFSET + n * 4;
        if let Some(field) = buf.get_mut(at..at + 4) {
            field.copy_from_slice(&word.to_le_bytes());
        }
    }
    buf
}

impl PhysicalGpu<'_> {
    /// Runs one of the three get calls on a buffer prepared with its
    /// version word, and says when the driver refused that version word.
    fn get_power(&self, id: u32, name: &'static str, buf: &mut [u8]) -> NvapiResult<()> {
        outcome(name, self.get_into(id, name, buf))
    }

    /// The policy info buffer exactly as the driver returns it (read only).
    pub fn power_policy_info_buffer(&self) -> NvapiResult<Vec<u8>> {
        let mut buf = versioned(POLICY_INFO_LEN, POLICY_INFO_VERSION);
        self.get_power(ID_POLICY_INFO, POLICY_INFO_NAME, &mut buf)?;
        Ok(buf)
    }

    /// The driver's power policies: which exist, and the type, channel,
    /// unit, minimum, default and maximum of each (read only).
    pub fn power_policy_info(&self) -> NvapiResult<PolicyInfo> {
        decode_policy_info(&self.power_policy_info_buffer()?)
    }

    /// The monitor info buffer exactly as the driver returns it (read only).
    pub fn power_monitor_info_buffer(&self) -> NvapiResult<Vec<u8>> {
        let mut buf = versioned(MONITOR_INFO_LEN, MONITOR_INFO_VERSION);
        self.get_power(ID_MONITOR_INFO, MONITOR_INFO_NAME, &mut buf)?;
        Ok(buf)
    }

    /// What each monitor channel measures (read only).
    pub fn power_monitor_info(&self) -> NvapiResult<MonitorInfo> {
        decode_monitor_info(&self.power_monitor_info_buffer()?)
    }

    /// The policy limits buffer for the policies `asked` names, exactly as
    /// the get call returns it (read only). The buffer goes in with the
    /// version word and the mask and nothing else.
    pub fn power_policy_limits_buffer(&self, asked: &PolicyMask) -> NvapiResult<Vec<u8>> {
        let mut buf = policy_limits_request(asked);
        self.get_power(ID_POLICY_LIMITS, POLICY_LIMITS_NAME, &mut buf)?;
        Ok(buf)
    }

    /// The limits in force of the policies `asked` names, read in one call
    /// (read only). The driver is asked through the get call alone, and the
    /// buffer is never sent anywhere afterwards.
    pub fn power_policy_limits(&self, asked: &PolicyMask) -> NvapiResult<PolicyLimits> {
        decode_policy_limits(&self.power_policy_limits_buffer(asked)?)
    }
}

/// The call that sets a power policy's limit. **It writes to the driver.**
#[path = "nvapi_power_write.rs"]
pub mod write;

pub use write::{policy_limits_to_send, PolicyLimitRefusal};

/// Buffers built in memory for tests, here and in the backend.
#[cfg(test)]
#[path = "nvapi_power_fixture.rs"]
pub(crate) mod fixture;

#[cfg(test)]
#[path = "nvapi_power_tests.rs"]
mod tests;
