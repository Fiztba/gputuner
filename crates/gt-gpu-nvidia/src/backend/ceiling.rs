//! The power-ceiling override, as far as this backend reads it: the values
//! in the GPU's driver key, and the map of a firmware image
//! (`docs/ARCHITECTURE.md`, "The power-ceiling override": "The mechanism"
//! and "The map").
//!
//! The map and the encoding only read: the bytes of an image the caller
//! hands in, the GPU's identity, the driver's power policies, and the
//! values in the GPU's driver key, which is opened for query alone.
//! Nothing here sets anything in the driver.
//!
//! The registry is written in two places, both here and both reached only
//! through the backend trait: `NvidiaBackend::write_key_values` creates
//! or replaces override values and `NvidiaBackend::delete_key_values`
//! deletes them, in this GPU's own driver key and nowhere else, through
//! `gt_platform::adapter_registry`. Each first decides, with the pure
//! [`override_writes`] or [`override_deletions`] (the `write` submodule),
//! everything it will do; a refusal there means nothing is written. No test
//! calls either with anything that could reach the registry.
//!
//! A map is never kept. Each call walks the image again and reads the
//! identity, the policies and the key fresh.
//!
//! The driver's copy of the firmware image is read only through the trait's
//! `read_firmware_image`, when the engine asks on a user's request; whether
//! it can be read at all is a lookup of the call's id ([`image_lookup`]),
//! with no call. How their errors are told is [`image_read_error`].
//!
//! [`override_values`] encodes the values a plan would write. It reads
//! nothing and writes nothing: it only makes bytes from a map and changes.

use gt_core::backend::Partial;
use gt_core::ceiling::{MapError, OverrideValue, PowerMap};
use gt_core::error::GpuError;
use gt_core::power_policy::PowerPolicyEntry;
use gt_platform::adapter_registry::{
    binary_values_with_prefix, delete_override_value, set_override_value,
};

use super::policies::{MONITOR_INFO_ITEM, POLICY_INFO_ITEM};
use super::power::read_policies;
use super::{Libs, NvidiaBackend, ROM_OVERRIDE_PREFIX};
use crate::nvapi::NvapiError;
use crate::firmware::{from_image_start, Firmware};
use crate::firmware_map::{
    decode_value, decode_values, encode_record, reconcile, value_name, DriverPolicy,
    OVERRIDE_NAMES,
};

mod write;

pub use write::{override_deletions, override_writes};

/// What a map is built against, each read from the machine for one map.
#[derive(Debug, Clone)]
pub struct MapInputs {
    /// The GPU's PCI device id. `None` when it could not be read.
    pub device_id: Option<u16>,
    /// The firmware version the driver reports for the GPU. `None` when it
    /// could not be read.
    pub firmware_version: Option<String>,
    /// The driver's power policies with their roles, as the power reading
    /// has them, and what went wrong reading them.
    pub policies: Partial<Vec<PowerPolicyEntry>>,
    /// The override values in the GPU's driver key, sorted by name, or why
    /// the key could not be read.
    pub values: Result<Vec<OverrideValue>, GpuError>,
}

/// The policies a map is compared with. A failed read of policy info, or a
/// policy without its minimum, default or maximum, means that the driver
/// could not be read: nothing is compared then. The same goes for a failed
/// read of monitor info, without which no policy has its role, and a map
/// without roles would name no ceiling.
///
/// The limits in force are no part of a map, so a failed read of those
/// alone does not stand in the way.
fn driver_policies(read: &Partial<Vec<PowerPolicyEntry>>) -> Result<Vec<DriverPolicy>, MapError> {
    let failed = read.error_for(POLICY_INFO_ITEM).or(read.error_for(MONITOR_INFO_ITEM));
    if let Some(error) = failed {
        return Err(MapError::CannotRead(format!(
            "the driver's power policies could not be read ({error}), so the firmware image \
             was not compared with them"
        )));
    }
    let policy = |entry: &PowerPolicyEntry| {
        DriverPolicy::from_entry(entry).ok_or_else(|| {
            MapError::CannotRead(format!(
                "the driver did not report the minimum, the default and the maximum of power \
                 policy {}, so the firmware image was not compared with its policies",
                entry.index
            ))
        })
    };
    read.value.iter().map(policy).collect()
}

/// Builds the map of the firmware image file `image` against what `read`
/// returns. Pure but for `read`, which is called once at most, and only for
/// a file that is a readable firmware image: a file that is none is refused
/// whatever the machine says.
///
/// The reasons come in this order:
///
/// 1. the file is not a readable firmware image
///    ([`MapError::NotThisGpu`]);
/// 2. the image is for another device or of another firmware version, as
///    far as the two could be read ([`MapError::NotThisGpu`]);
/// 3. the GPU's device id or its firmware version could not be read, so
///    the image cannot be said to be this GPU's
///    ([`MapError::CannotRead`]);
/// 4. the image, which is this GPU's, gives no Power Policy Table
///    ([`MapError::DoesNotReconcile`]);
/// 5. the driver's policies or the key could not be read
///    ([`MapError::CannotRead`]);
/// 6. image, key and driver do not reconcile
///    ([`MapError::DoesNotReconcile`]).
pub fn power_map(image: &[u8], read: impl FnOnce() -> MapInputs) -> Result<PowerMap, MapError> {
    let firmware = Firmware::read(image)?;
    let inputs = read();
    // Whatever was read and differs settles it: the image is another GPU's.
    if let Some(device_id) = inputs.device_id {
        firmware.check_device(device_id)?;
    }
    if let Some(reported) = inputs.firmware_version.as_deref() {
        firmware.check_version(reported)?;
    }
    let unchecked = |what: &str| {
        MapError::CannotRead(format!(
            "{what} could not be read, so the firmware image cannot be checked against this GPU"
        ))
    };
    if inputs.device_id.is_none() {
        return Err(unchecked("the GPU's PCI device id"));
    }
    if inputs.firmware_version.is_none() {
        return Err(unchecked("the firmware version the GPU runs"));
    }
    let table = firmware.policy_table(image)?;
    let policies = driver_policies(&inputs.policies)?;
    let values = inputs.values.as_ref().map_err(|error| {
        MapError::CannotRead(format!(
            "the GPU's driver key could not be read ({error}), so what the driver makes of the \
             firmware image is not known"
        ))
    })?;
    reconcile(from_image_start(image, &firmware.pc), &firmware.version, &table, &policies, values)
}

/// The override values that would put `changes` in force on the firmware
/// version `map` names. A change is an offset into the firmware image and
/// the value to put there. There is one value per change, in the order
/// given, named from `romOverride00` without gaps; each holds the exact
/// firmware version of `map`, its `data_hex` in lower case, and its record
/// exactly as [`decode_value`] gives it for those bytes.
///
/// Refused, each with a sentence: no change at all; more changes than there
/// are names; an offset that is not a field of `map`; the same offset
/// twice; a value of 0; and a firmware version that a value cannot name.
///
/// Pure: nothing is read and nothing is written, so no vendor library is
/// needed.
pub fn override_values(
    map: &PowerMap,
    changes: &[(u32, u32)],
) -> Result<Vec<OverrideValue>, GpuError> {
    if changes.is_empty() {
        return Err(GpuError::other("no change was given, so there is no override value to encode"));
    }
    if changes.len() > OVERRIDE_NAMES {
        return Err(GpuError::other(format!(
            "{} changes were given, and override values can be named for {OVERRIDE_NAMES} at most",
            changes.len()
        )));
    }
    let mut values: Vec<OverrideValue> = Vec::with_capacity(changes.len());
    for (position, &(offset, value)) in changes.iter().enumerate() {
        if map.field_at(offset).is_none() {
            return Err(GpuError::other(format!(
                "the offset {offset:#x} is not the minimum, the default or the maximum of a power policy in the map of the firmware image, so no override value is made for it"
            )));
        }
        if changes[..position].iter().any(|(earlier, _)| *earlier == offset) {
            return Err(GpuError::other(format!(
                "the offset {offset:#x} is given twice; a field of the firmware image takes one override value"
            )));
        }
        if value == 0 {
            return Err(GpuError::other(format!(
                "a value of 0 at offset {offset:#x} would make a power policy's limit nothing, so it is not encoded"
            )));
        }
        let refused = |error: crate::firmware_map::EncodeError| GpuError::other(error.to_string());
        let name = value_name(position).map_err(refused)?;
        let data = encode_record(&map.firmware_version, offset, value).map_err(refused)?;
        values.push(decode_value(name, &data));
    }
    Ok(values)
}

/// What a driver without the firmware image read is told.
pub const NO_IMAGE_READ: &str = "this driver offers no firmware image read";
/// What a driver that has the read but does not read this GPU's image says.
pub const IMAGE_READ_NOT_HERE: &str = "the driver does not read this GPU's firmware image";

/// How an error of the firmware image read, or of looking it up, is told:
/// a missing id and "not supported" in sentences of their own, every other
/// error as elsewhere. Pure.
pub(super) fn image_read_error(error: NvapiError) -> GpuError {
    match error {
        NvapiError::FunctionUnavailable(_) => GpuError::not_supported(NO_IMAGE_READ),
        NvapiError::NotSupported => GpuError::not_supported(IMAGE_READ_NOT_HERE),
        other => other.into(),
    }
}

/// Whether the loaded library offers the firmware image read: a lookup of
/// its id, no call. A library that did not load says why.
pub(super) fn image_lookup(libs: &Libs) -> Result<(), GpuError> {
    let api = libs.nvapi.as_ref().map_err(|error| GpuError::from(error.clone()))?;
    api.can_read_firmware_image().map_err(image_read_error)
}

impl NvidiaBackend {
    /// Reads the override values in this GPU's driver key: each with its
    /// bytes and what they decode to, sorted by name. The key is opened for
    /// query only.
    pub(super) fn read_key_values(&self) -> Result<Vec<OverrideValue>, GpuError> {
        let Some(adapter) = self.adapter.as_ref() else {
            return Err(GpuError::other("the display adapter was not found"));
        };
        match binary_values_with_prefix(&adapter.instance_id, ROM_OVERRIDE_PREFIX) {
            Ok(found) => Ok(decode_values(found.into_iter().map(|value| (value.name, value.data)))),
            Err(error) => Err(GpuError::other(error.to_string())),
        }
    }

    /// Writes `values` to this GPU's driver key. **Writes the registry.**
    /// Every value is checked first ([`override_writes`]); only when all
    /// pass is the first one written, then each in order. A failure stops
    /// there and says which value it was about. No read-back here. Reached
    /// only through the trait's `write_override_values`.
    pub(super) fn write_key_values(&self, values: &[OverrideValue]) -> Result<(), GpuError> {
        let writes = override_writes(values)?;
        let Some(adapter) = self.adapter.as_ref() else {
            return Err(GpuError::other(
                "the display adapter was not found, so no override value was written",
            ));
        };
        for (name, data) in &writes {
            set_override_value(&adapter.instance_id, name, data).map_err(|error| {
                GpuError::other(format!(
                    "the override value {name} could not be written to the GPU's driver key \
                     ({error}); the values before it in the list were written"
                ))
            })?;
        }
        Ok(())
    }

    /// Deletes the values named in `names` from this GPU's driver key.
    /// **Writes the registry.** Every name is checked first
    /// ([`override_deletions`]); only when all pass is the first one
    /// deleted, then each in order. A value that is not there is not an
    /// error. A failure stops there and says which value it was about.
    /// Reached only through the trait's `delete_override_values`.
    pub(super) fn delete_key_values(&self, names: &[String]) -> Result<(), GpuError> {
        let deletions = override_deletions(names)?;
        let Some(adapter) = self.adapter.as_ref() else {
            return Err(GpuError::other(
                "the display adapter was not found, so no override value was deleted",
            ));
        };
        for name in &deletions {
            delete_override_value(&adapter.instance_id, name).map_err(|error| {
                GpuError::other(format!(
                    "the override value {name} could not be deleted from the GPU's driver key \
                     ({error}); the values before it in the list were deleted"
                ))
            })?;
        }
        Ok(())
    }

    /// Reads what a map is built against, fresh: the identity, the power
    /// policies by the same code the power reading uses, and the key.
    fn read_map_inputs(&self) -> MapInputs {
        // The identity takes the library lock itself.
        let identity = self.identity().value;
        let policies = {
            let libs = self.lock();
            let gpu = self.nvapi_gpu(&libs);
            read_policies(&gpu)
        };
        MapInputs {
            device_id: identity.pci.map(|pci| pci.device_id),
            firmware_version: identity.vbios_version,
            policies,
            values: self.read_key_values(),
        }
    }

    /// Builds the map of `image` against a fresh read of this GPU.
    pub(super) fn build_map(&self, image: &[u8]) -> Result<PowerMap, MapError> {
        power_map(image, || self.read_map_inputs())
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_encode;
#[cfg(test)]
mod tests_machine_read;
#[cfg(test)]
mod tests_write;
