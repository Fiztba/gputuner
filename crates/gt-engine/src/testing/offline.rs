//! A display class key in memory for the ways out of an override
//! ([`crate::ceiling::offline`]): one NVIDIA adapter, `0000`, whose
//! override values are the driver key of a [`FakeCeiling`], so that what the
//! fake backend wrote is what the offline removal finds and deletes; more
//! adapters, held in memory, on request. It touches no registry.

use std::sync::{Mutex, PoisonError};

use gt_platform::adapter_registry::BinaryValue;
use gt_platform::class_key::ClassKeyAdapter;
use gt_platform::devices::DeviceError;

use super::{FakeCeiling, KeyCheck};
use crate::ceiling::offline::OfflineRegistry;

/// The subkey of the one adapter of a [`CeilingRegistry`].
pub const FAKE_SUBKEY: &str = "0000";

/// A class key in memory over the driver key of a [`FakeCeiling`].
pub struct CeilingRegistry {
    ceiling: FakeCeiling,
    matching_device_id: String,
    session: Option<u64>,
    deleted: Mutex<Vec<String>>,
    /// Adapters besides `0000`, whose values live here.
    others: Mutex<Vec<ClassKeyAdapter>>,
    /// Asked before every deletion; its answers, in order.
    check: Mutex<Option<KeyCheck>>,
    checked: Mutex<Vec<bool>>,
    /// Names whose deletion fails, and leaves the value there.
    failing: Mutex<Vec<String>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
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
            others: Mutex::new(Vec::new()),
            check: Mutex::new(None),
            checked: Mutex::new(Vec::new()),
            failing: Mutex::new(Vec::new()),
        }
    }

    /// Every value deleted through it, by name, in order.
    pub fn deleted(&self) -> Vec<String> {
        lock(&self.deleted).clone()
    }

    /// Adds another adapter under the class key, after `0000`, whose values
    /// are held here and deleted from here.
    pub fn add_adapter(&self, adapter: ClassKeyAdapter) {
        lock(&self.others).push(adapter);
    }

    /// The adapters added with [`CeilingRegistry::add_adapter`], as they
    /// are now.
    pub fn other_adapters(&self) -> Vec<ClassKeyAdapter> {
        lock(&self.others).clone()
    }

    /// Makes it ask `check` before every deletion, and remember the answer
    /// ([`CeilingRegistry::checks`]). The deletion is made either way.
    pub fn check_before_delete(&self, check: KeyCheck) {
        *lock(&self.check) = Some(check);
    }

    /// The answers of the check before each deletion, in order.
    pub fn checks(&self) -> Vec<bool> {
        lock(&self.checked).clone()
    }

    /// Makes every deletion of the value `name` fail from now on; the value
    /// stays.
    pub fn fail_deleting(&self, name: &str) {
        lock(&self.failing).push(name.to_owned());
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
        let mut adapters = vec![ClassKeyAdapter {
            subkey: FAKE_SUBKEY.to_owned(),
            matching_device_id: self.matching_device_id.clone(),
            driver_desc: "Fake NVIDIA adapter".to_owned(),
            override_values: values
                .map(|value| BinaryValue { data: bytes(&value.data_hex), name: value.name })
                .collect(),
        }];
        adapters.extend(lock(&self.others).iter().cloned());
        Ok(adapters)
    }

    fn delete_value(&self, subkey: &str, name: &str) -> Result<(), DeviceError> {
        let check = lock(&self.check).clone();
        if let Some(check) = check {
            let held = check();
            lock(&self.checked).push(held);
        }
        if lock(&self.failing).iter().any(|failing| failing == name) {
            let what = format!("access to the value {name} in driver key {subkey} was denied");
            return Err(DeviceError::Refused(what));
        }
        if subkey != FAKE_SUBKEY {
            let mut others = lock(&self.others);
            let Some(adapter) = others.iter_mut().find(|adapter| adapter.subkey == subkey) else {
                return Err(DeviceError::NotFound(format!("driver key {subkey}")));
            };
            adapter.override_values.retain(|value| value.name != name);
            drop(others);
            lock(&self.deleted).push(name.to_owned());
            return Ok(());
        }
        let left = self.ceiling.key_now().into_iter().filter(|value| value.name != name).collect();
        self.ceiling.set_key_values(left);
        lock(&self.deleted).push(name.to_owned());
        Ok(())
    }

    fn boot_session(&self) -> Option<u64> {
        self.session
    }
}
