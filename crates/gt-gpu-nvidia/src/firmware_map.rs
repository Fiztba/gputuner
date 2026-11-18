//! The map of a firmware image: the decoding of the values in the GPU's
//! driver key, and the reconciliation of image, key and driver that finds
//! where each power policy's minimum, default and maximum are; and the
//! encoding of a value from a firmware version, an offset and a value.
//!
//! The rules are those of `docs/ARCHITECTURE.md`, "The map", steps 3 and 4.
//! Where the three fields sit inside an entry is not built in. It is the
//! one position at which, for every policy the driver reports, the entry of
//! the same index holds that policy's minimum, default and maximum as three
//! consecutive 32-bit values. The values in the key are applied to a copy
//! of the image first, because image plus key must equal driver; and since
//! the driver may not have loaded them, or may pass over those that name a
//! version, the comparison is made up to three ways.
//!
//! Everything here is pure and without `unsafe`. It reads the bytes it is
//! given with bounds-checked reads, and it writes nothing: the "applying"
//! happens on a private copy in memory.

use std::borrow::Cow;

use gt_core::ceiling::{
    KeyEffect, MapError, MapField, MapPolicy, OverrideRecord, OverrideValue, PowerMap,
};
use gt_core::decode::read_u32_le;
use gt_core::power_policy::{PowerPolicyEntry, PowerPolicyRole, PowerPolicyUnit};

use crate::firmware::{PolicyTable, ENTRY_MIN_BYTES};

mod values;

use values::by_name;
pub use values::{
    decode_record, decode_value, decode_values, encode_record, value_name, version_bytes,
    EncodeError, OVERRIDE_NAMES, VALUE_BYTES,
};

/// Size of a field of the map, and of what a value puts there: a `u32`.
const FIELD_BYTES: u64 = 4;

/// One power policy as the driver reports it now, as far as a map needs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriverPolicy {
    /// Zero-based place in the driver's table.
    pub index: u32,
    /// What the policy governs.
    pub role: PowerPolicyRole,
    /// Unit of its raw values.
    pub unit: PowerPolicyUnit,
    /// The lowest limit accepted, raw.
    pub min: u32,
    /// The default limit, raw.
    pub default: u32,
    /// The highest limit accepted, raw.
    pub max: u32,
}

impl DriverPolicy {
    /// The policy of `entry`. `None` when the entry lacks its minimum, its
    /// default or its maximum: the driver could not be read.
    pub fn from_entry(entry: &PowerPolicyEntry) -> Option<Self> {
        Some(Self {
            index: entry.index,
            role: entry.role,
            unit: entry.unit,
            min: entry.min_raw?,
            default: entry.default_raw?,
            max: entry.max_raw?,
        })
    }

    /// Minimum, default and maximum, in the order they sit in an entry.
    fn values(&self) -> [u32; 3] {
        [self.min, self.default, self.max]
    }
}

/// Which of the values in the key one comparison applies to its copy of
/// the image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// Every value.
    Every,
    /// Only the values that name no firmware version.
    Unversioned,
    /// None.
    Nothing,
}

impl Way {
    /// True when this way applies `record`.
    fn applies(self, record: &OverrideRecord) -> bool {
        match self {
            Way::Every => true,
            Way::Unversioned => record.version_hex.is_none(),
            Way::Nothing => false,
        }
    }

    /// The way in a sentence.
    fn words(self) -> &'static str {
        match self {
            Way::Every => "with every value applied",
            Way::Unversioned => "with only the values applied that name no firmware version",
            Way::Nothing => "with no value applied",
        }
    }
}

/// The ways worth comparing for `records`, without one that applies the
/// same values as another. With nothing in the key there is one way. With
/// values there are "every value" and "none", and between them "only those
/// that name no version" when some values name one and some do not.
fn ways(records: &[&OverrideRecord]) -> Vec<Way> {
    if records.is_empty() {
        return vec![Way::Nothing];
    }
    let unversioned = records.iter().filter(|record| record.version_hex.is_none()).count();
    if unversioned == 0 || unversioned == records.len() {
        vec![Way::Every, Way::Nothing]
    } else {
        vec![Way::Every, Way::Unversioned, Way::Nothing]
    }
}

/// The decoded form of every value, in the order of their names. A value
/// that is not decoded, or whose four bytes would not lie inside `image`,
/// means that there is no map; the reason names the value.
fn records_of<'a>(
    image: &[u8],
    values: &'a [OverrideValue],
) -> Result<Vec<&'a OverrideRecord>, MapError> {
    let mut ordered: Vec<&OverrideValue> = values.iter().collect();
    ordered.sort_by(|a, b| by_name(&a.name, &b.name));
    let mut records = Vec::with_capacity(ordered.len());
    for value in ordered {
        let Some(record) = value.record.as_ref() else {
            return Err(MapError::DoesNotReconcile(format!(
                "the value {} in the GPU's driver key is in a form this build does not know, so \
                 what the driver makes of the firmware image cannot be worked out",
                value.name
            )));
        };
        if place_in(image, u64::from(record.offset)).is_none() {
            return Err(MapError::DoesNotReconcile(format!(
                "the value {} in the GPU's driver key puts its bytes at {:#x}, outside the \
                 firmware image, so what the driver makes of the image cannot be worked out",
                value.name, record.offset
            )));
        }
        records.push(record);
    }
    Ok(records)
}

/// The index of the four bytes at `offset` of `image`, when all four lie
/// inside it.
fn place_in(image: &[u8], offset: u64) -> Option<usize> {
    let start = usize::try_from(offset).ok()?;
    let end = start.checked_add(FIELD_BYTES as usize)?;
    (end <= image.len()).then_some(start)
}

/// The image as the driver holds it when it has applied what `way` applies:
/// a copy with each such value's four bytes put at its offset, in the order
/// of the names. The image itself when nothing is applied.
fn applied<'a>(image: &'a [u8], records: &[&OverrideRecord], way: Way) -> Cow<'a, [u8]> {
    let mut bytes = Cow::Borrowed(image);
    for record in records.iter().filter(|record| way.applies(record)) {
        // `records_of` lets through only values whose four bytes lie inside.
        let Some(start) = place_in(image, u64::from(record.offset)) else { continue };
        let put = record.value.to_le_bytes();
        if let Some(field) = bytes.to_mut().get_mut(start..).and_then(|rest| rest.get_mut(..put.len())) {
            field.copy_from_slice(&put);
        }
    }
    bytes
}

/// The positions a minimum can have inside an entry of `table`: from 0 up
/// to the entry's size minus the twelve bytes of the three values.
fn positions(table: &PolicyTable) -> std::ops::RangeInclusive<u32> {
    match table.entry_bytes.checked_sub(ENTRY_MIN_BYTES) {
        Some(last) => 0..=u32::from(last),
        // An entry too short for three values has no position at all.
        None => 1..=0,
    }
}

/// Where the three fields of the policy at `index` are when the minimum
/// sits `position` bytes into an entry, counted from the start of the
/// PC-compatible image. `None` when the table has no such entry.
fn field_offsets(table: &PolicyTable, index: u32, position: u32) -> Option<[u64; 3]> {
    let minimum = table.entry_offset(index)?.checked_add(u64::from(position))?;
    Some([minimum, minimum.checked_add(FIELD_BYTES)?, minimum.checked_add(2 * FIELD_BYTES)?])
}

/// The `u32` at `offset` of `bytes`, when it lies inside them.
fn value_at(bytes: &[u8], offset: u64) -> Option<u32> {
    read_u32_le(bytes, usize::try_from(offset).ok()?)
}

/// True when `bytes` hold `policy`'s minimum, default and maximum in the
/// entry of its index, with the minimum `position` bytes into the entry.
fn holds(bytes: &[u8], table: &PolicyTable, policy: &DriverPolicy, position: u32) -> bool {
    let Some(offsets) = field_offsets(table, policy.index, position) else {
        return false;
    };
    offsets.iter().zip(policy.values()).all(|(offset, value)| value_at(bytes, *offset) == Some(value))
}

/// How many of `policies` the bytes hold at `position`.
fn held(bytes: &[u8], table: &PolicyTable, policies: &[DriverPolicy], position: u32) -> usize {
    policies.iter().filter(|policy| holds(bytes, table, policy, position)).count()
}

/// What one way came to.
struct Compared {
    way: Way,
    /// The positions at which every policy is held.
    fitting: Vec<u32>,
    /// The most policies held at one position, and the first such position.
    closest: (usize, u32),
}

/// Compares one way: `bytes` are the image with that way's values applied.
fn compare(way: Way, bytes: &[u8], table: &PolicyTable, policies: &[DriverPolicy]) -> Compared {
    let mut compared = Compared { way, fitting: Vec::new(), closest: (0, 0) };
    for position in positions(table) {
        let count = held(bytes, table, policies, position);
        if count == policies.len() {
            compared.fitting.push(position);
        }
        if count > compared.closest.0 {
            compared.closest = (count, position);
        }
    }
    compared
}

/// The numbers of `list` in a sentence: "0", "0 and 4", "0, 4 and 8".
fn listed(list: &[u32]) -> String {
    let words: Vec<String> = list.iter().map(u32::to_string).collect();
    match words.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => words.concat(),
    }
}

/// What to say when no way fits.
fn no_fit(
    compared: &[Compared],
    table: &PolicyTable,
    policies: &[DriverPolicy],
    in_key: usize,
) -> String {
    let with_key = in_key != 0;
    let subject = if with_key {
        "the firmware image and the values in the GPU's driver key"
    } else {
        "the firmware image"
    };
    // More than one position: image and driver agree, and still do not say
    // where the fields are.
    if let Some(several) = compared.iter().find(|way| way.fitting.len() > 1) {
        return format!(
            "{subject} {} what the driver reports at more than one place of an entry ({} bytes \
             into it), so where the minimum, the default and the maximum are cannot be told",
            if with_key { "hold" } else { "holds" },
            listed(&several.fitting)
        );
    }
    let beyond: Vec<u32> = policies
        .iter()
        .filter(|policy| policy.index >= u32::from(table.entries))
        .map(|policy| policy.index)
        .collect();
    let beyond = match beyond.as_slice() {
        [] => String::new(),
        indices => format!(
            "; the driver reports a policy at index {}, and the image's table has {} entries",
            listed(indices),
            table.entries
        ),
    };
    // The first of the ways that came closest.
    let best = compared.iter().rev().max_by_key(|way| way.closest.0);
    let (way, (count, position)) =
        best.map_or((Way::Nothing, (0, 0)), |best| (best.way, best.closest));
    let way = if with_key { format!(", {}", way.words()) } else { String::new() };
    format!(
        "{subject} {} not hold what the driver reports: at the best place ({position} bytes into \
         an entry{way}) {count} of the {} power policies the driver reports are there{beyond}; \
         the driver keeps the values it loaded, so this usually means that a restart of Windows \
         is pending after override values were changed, or that the file is not the firmware \
         this GPU runs",
        if with_key { "do" } else { "does" },
        policies.len()
    )
}

/// True when the four bytes a value puts at `value_offset` overlap the four
/// bytes of the field at `field_offset`.
fn overlaps(value_offset: u32, field_offset: u64) -> bool {
    let value = u64::from(value_offset);
    value < field_offset.saturating_add(FIELD_BYTES) && field_offset < value + FIELD_BYTES
}

/// One field of the map: where it is, what the image itself holds there,
/// and whether any value in the key covers it.
fn field(image: &[u8], offset: u64, records: &[&OverrideRecord]) -> Option<MapField> {
    Some(MapField {
        offset: u32::try_from(offset).ok()?,
        factory: value_at(image, offset)?,
        confirmed: !records.iter().any(|record| overlaps(record.offset, offset)),
    })
}

/// The map's entry for `policy`, with the minimum `position` bytes into its
/// entry. `None` when a field does not lie inside the image.
fn map_policy(
    image: &[u8],
    table: &PolicyTable,
    policy: &DriverPolicy,
    position: u32,
    records: &[&OverrideRecord],
) -> Option<MapPolicy> {
    let [min, default, max] = field_offsets(table, policy.index, position)?;
    Some(MapPolicy {
        index: policy.index,
        role: policy.role,
        unit: policy.unit,
        min: field(image, min, records)?,
        default: field(image, default, records)?,
        max: field(image, max, records)?,
    })
}

/// Whether the values in the key are in effect, from the ways that fit.
fn key_effect(in_key: usize, fits: &[Way]) -> KeyEffect {
    match fits {
        _ if in_key == 0 => KeyEffect::NoValues,
        [Way::Every] => KeyEffect::InEffect,
        [Way::Unversioned] => KeyEffect::UnversionedOnly,
        [Way::Nothing] => KeyEffect::NotInEffect,
        // More than one way fits: the values change nothing that is compared.
        _ => KeyEffect::Undecided,
    }
}

/// Builds the map of a firmware image by reconciling it with the driver.
///
/// - `image` is the file's bytes from the start of the PC-compatible image
///   to the end of the file: every offset counts from its first byte.
/// - `firmware_version` is the version the image carries.
/// - `table` is the Power Policy Table's place and geometry.
/// - `policies` is what the driver reports now.
/// - `values` is what the GPU's driver key holds now.
///
/// The comparison is made up to three ways, each on its own copy of the
/// bytes: with every value of the key applied, with only the values that
/// name no firmware version, and with none. A way fits when exactly one
/// position inside an entry holds, for every policy, its minimum, default
/// and maximum in the entry of its index. There is a map when at least one
/// way fits and all that fit give the same position.
///
/// The factory value of a field is what `image` itself holds there, with
/// nothing applied. A field is confirmed unless the four bytes of a value
/// in the key overlap its four bytes.
pub fn reconcile(
    image: &[u8],
    firmware_version: &str,
    table: &PolicyTable,
    policies: &[DriverPolicy],
    values: &[OverrideValue],
) -> Result<PowerMap, MapError> {
    let no_map = |reason: String| Err(MapError::DoesNotReconcile(reason));
    if policies.is_empty() {
        let nothing = "the driver reports no power policies, so there is nothing to compare the \
                       firmware image with";
        return Err(MapError::CannotRead(nothing.into()));
    }
    let records = records_of(image, values)?;
    let compared: Vec<Compared> = ways(&records)
        .into_iter()
        .map(|way| compare(way, &applied(image, &records, way), table, policies))
        .collect();
    // A way fits when exactly one position does.
    let fits: Vec<(&Compared, u32)> = compared
        .iter()
        .filter_map(|way| match way.fitting.as_slice() {
            [only] => Some((way, *only)),
            _ => None,
        })
        .collect();
    let Some(&(_, position)) = fits.first() else {
        return no_map(no_fit(&compared, table, policies, records.len()));
    };
    if fits.iter().any(|(_, other)| *other != position) {
        let place = |(way, at): &(&Compared, u32)| {
            format!("{at} bytes into an entry {}", way.way.words())
        };
        let places: Vec<String> = fits.iter().map(place).collect();
        return no_map(format!(
            "the firmware image holds what the driver reports at different places, depending on \
             which values of the GPU's driver key are applied ({}), so where the minimum, the \
             default and the maximum are cannot be told",
            places.join("; ")
        ));
    }
    let mut ordered: Vec<&DriverPolicy> = policies.iter().collect();
    ordered.sort_by_key(|policy| policy.index);
    let mapped: Option<Vec<MapPolicy>> = ordered
        .into_iter()
        .map(|policy| map_policy(image, table, policy, position, &records))
        .collect();
    let Some(policies) = mapped else {
        // Every field was read a moment ago, so this cannot happen; it is
        // still refused, not assumed.
        return no_map("the firmware image's power policy table does not lie inside the file".into());
    };
    let fits: Vec<Way> = fits.iter().map(|(way, _)| way.way).collect();
    Ok(PowerMap {
        firmware_version: firmware_version.to_owned(),
        table_offset: table.offset,
        entry_bytes: u32::from(table.entry_bytes),
        entries: u32::from(table.entries),
        field_position: position,
        policies,
        key_effect: key_effect(records.len(), &fits),
    })
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_key;
#[cfg(test)]
mod tests_encode;
#[cfg(test)]
mod tests_values;
