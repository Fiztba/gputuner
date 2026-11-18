//! The power-ceiling override, as far as this backend reads it: the values
//! in the GPU's driver key, and the map of a firmware image
//! (`docs/ARCHITECTURE.md`, "The power-ceiling override": "The mechanism"
//! and "The map").
//!
//! Everything here only reads: the bytes of an image the caller hands in,
//! the GPU's identity, the driver's power policies, and the values in the
//! GPU's driver key, which is opened for query alone. Nothing here creates,
//! changes or deletes a registry value, and nothing sets anything in the
//! driver.
//!
//! A map is never kept. Each call walks the image again and reads the
//! identity, the policies and the key fresh.

use gt_core::backend::Partial;
use gt_core::ceiling::{MapError, OverrideValue, PowerMap};
use gt_core::error::GpuError;
use gt_core::power_policy::PowerPolicyEntry;
use gt_platform::adapter_registry::binary_values_with_prefix;

use super::policies::{MONITOR_INFO_ITEM, POLICY_INFO_ITEM};
use super::power::read_policies;
use super::{NvidiaBackend, ROM_OVERRIDE_PREFIX};
use crate::firmware::{from_image_start, Firmware};
use crate::firmware_map::{decode_values, reconcile, DriverPolicy};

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
