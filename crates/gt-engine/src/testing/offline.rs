//! A display class key in memory for the ways out of an override
//! ([`crate::ceiling::offline`]): one NVIDIA adapter, `0000`, whose
//! override values are the driver key of a [`FakeCeiling`], so that what the
//! fake backend wrote is what the offline removal finds and deletes. It
//! touches no registry.

use std::sync::{Mutex, PoisonError};

use gt_platform::adapter_registry::BinaryValue;
use gt_platform::class_key::ClassKeyAdapter;
use gt_platform::devices::DeviceError;

use super::FakeCeiling;
use crate::ceiling::offline::OfflineRegistry;

/// The subkey of the one adapter of a [`CeilingRegistry`].
pub const FAKE_SUBKEY: &str = "0000";

/// A class key in memory over the driver key of a [`FakeCeiling`].
pub struct CeilingRegistry {
    ceiling: FakeCeiling,
    matching_device_id: String,
    session: Option<u64>,
    deleted: Mutex<Vec<String>>,
}

impl CeilingRegistry {
    /// One adapter of the PCI ids `vendor`:`device` whose values are those
    /// of `ceiling`, in the run of Windows `session`.
    pub fn new(ceiling: FakeCeiling, vendor: u16, device: u16, session: Option<u64>) -> Self {
        Self {
            ceiling,
            matching_device_id: format!(r"pci\ven_{vendor:04x}&dev_{device:04x}&subsys_00000000"),
            session,
            deleted: Mutex::new(Vec::new()),
        }
    }

    /// Every value deleted through it, by name, in order.
    pub fn deleted(&self) -> Vec<String> {
        self.deleted.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// The bytes of hexadecimal text; a character that is not a digit counts
/// as zero.
fn bytes(hex: &str) -> Vec<u8> {
    let digit = |b: u8| (b as char).to_digit(16).unwrap_or(0) as u8;
    let digits: Vec<u8> = hex.bytes().map(digit).collect();
    digits.chunks(2).map(|pair| pair[0] << 4 | pair.get(1).copied().unwrap_or(0)).collect()
}

impl OfflineRegistry for CeilingRegistry {
    fn adapters(&self) -> Result<Vec<ClassKeyAdapter>, DeviceError> {
        let values = self.ceiling.key_now().into_iter();
        Ok(vec![ClassKeyAdapter {
            subkey: FAKE_SUBKEY.to_owned(),
            matching_device_id: self.matching_device_id.clone(),
            driver_desc: "Fake NVIDIA adapter".to_owned(),
            override_values: values
                .map(|value| BinaryValue { data: bytes(&value.data_hex), name: value.name })
                .collect(),
        }])
    }

    fn delete_value(&self, subkey: &str, name: &str) -> Result<(), DeviceError> {
        if subkey != FAKE_SUBKEY {
            return Err(DeviceError::NotFound(format!("driver key {subkey}")));
        }
        let left = self.ceiling.key_now().into_iter().filter(|value| value.name != name).collect();
        self.ceiling.set_key_values(left);
        self.deleted.lock().unwrap_or_else(PoisonError::into_inner).push(name.to_owned());
        Ok(())
    }

    fn boot_session(&self) -> Option<u64> {
        self.session
    }
}
