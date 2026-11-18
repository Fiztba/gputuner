//! The display class key, walked in the registry itself, and the deletion of
//! one override value from one of its subkeys.
//!
//! Every display adapter's driver (software) key is a subkey of
//! `HKLM\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}`,
//! named with four decimal digits (`0000`, `0001`, ...). Walking that key finds
//! the driver keys when no device enumeration is available or the adapter's own
//! driver is not loaded (Safe Mode, the basic display driver), which is when
//! the ways out of an override are needed (`docs/ARCHITECTURE.md`, "If the
//! machine does not come back").
//!
//! *Reading.* [`class_key_adapters`] opens the class key to list its subkeys
//! and each subkey for query only.
//!
//! *Writing.* [`delete_class_key_override_value`] **writes the registry**: it
//! deletes one `romOverride` value from one subkey, and nothing else. It is
//! called by the engine's offline removal and its removal in Safe Mode, and by
//! the command line's `override remove --offline` and `service uninstall`.
//! Before any key is opened it refuses a subkey that is not four decimal
//! digits and a value name that is not `romOverride` followed by one to four
//! letters or digits ([`check_class_subkey`], [`check_class_override_name`],
//! both pure). The subkey is opened with `KEY_SET_VALUE` alone, which reads
//! nothing and creates no key. No test calls it: the tests cover the pure
//! checks and the read-only walk.

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegDeleteValueW, RegEnumKeyExW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE,
    KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SAM_FLAGS,
};

use crate::adapter_registry::{
    binary_values, name_has_prefix, read_string_value, wide_name, BinaryValue, KeyGuard,
};
use crate::devices::DeviceError;

/// The display class key under `HKEY_LOCAL_MACHINE`.
pub const DISPLAY_CLASS_KEY: &str =
    r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";

/// What every override value's name starts with (compared ASCII
/// case-insensitively, as the registry compares names).
pub const OVERRIDE_PREFIX: &str = "romOverride";

/// The PCI vendor id of NVIDIA, as it appears in a matching device id.
const NVIDIA_VENDOR: &str = "10de";

/// One display adapter's driver key, found by walking the display class key
/// in the registry itself, so that it is found when the adapter's own driver
/// is not loaded (Safe Mode) and when no device enumeration is available.
/// Read-only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassKeyAdapter {
    /// The subkey's name: four decimal digits, `"0000"`, `"0001"`, ...
    pub subkey: String,
    /// `MatchingDeviceId` as stored, e.g. `pci\ven_10de&dev_2757&subsys_...`;
    /// empty when the value is missing.
    pub matching_device_id: String,
    /// `DriverDesc` as stored; empty when the value is missing.
    pub driver_desc: String,
    /// Every binary value whose name starts with `romOverride` (ASCII
    /// case-insensitive), this app's or anybody else's.
    pub override_values: Vec<BinaryValue>,
}

/// Whether `name` is the name of a driver key under the display class key:
/// exactly four ASCII decimal digits. Pure.
pub fn is_class_subkey(name: &str) -> bool {
    name.len() == 4 && name.bytes().all(|b| b.is_ascii_digit())
}

/// Whether `name` is an override value's name in the wide sense used for
/// removal: `romOverride` (ASCII case-insensitive) followed by one to four
/// ASCII letters or digits. Wider than the names this app writes
/// ([`crate::adapter_registry::is_override_name`]), so that another tool's
/// values can be removed too; narrow enough that no other value of a driver
/// key can be named. Pure.
pub fn is_class_override_name(name: &str) -> bool {
    if !name_has_prefix(name, OVERRIDE_PREFIX) {
        return false;
    }
    let rest = &name[OVERRIDE_PREFIX.len()..];
    (1..=4).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Refuses, with a sentence, a subkey name that [`is_class_subkey`] refuses.
/// Pure.
pub fn check_class_subkey(subkey: &str) -> Result<(), DeviceError> {
    if is_class_subkey(subkey) {
        return Ok(());
    }
    Err(DeviceError::Refused(format!(
        "nothing was deleted: \"{subkey}\" is not the name of a display adapter's driver key, \
         which is four decimal digits such as 0000"
    )))
}

/// Refuses, with a sentence, a value name that [`is_class_override_name`]
/// refuses. Pure.
pub fn check_class_override_name(name: &str) -> Result<(), DeviceError> {
    if is_class_override_name(name) {
        return Ok(());
    }
    Err(DeviceError::Refused(format!(
        "the registry value \"{name}\" was not deleted: only override values, named romOverride \
         followed by one to four letters or digits, are deleted from a display adapter's driver key"
    )))
}

/// Whether the adapter's matching device id names the PCI vendor NVIDIA
/// (`ven_10de`, ASCII case-insensitive). Pure.
pub fn is_nvidia(adapter: &ClassKeyAdapter) -> bool {
    matching_id_vendor(&adapter.matching_device_id)
        .is_some_and(|vendor| vendor.eq_ignore_ascii_case(NVIDIA_VENDOR))
}

/// The vendor field of a PCI matching device id (`pci\ven_XXXX&...`), as
/// stored; `None` for a non-PCI id or one without a vendor field.
fn matching_id_vendor(matching_id: &str) -> Option<&str> {
    let (bus, rest) = matching_id.split_once('\\')?;
    if !bus.eq_ignore_ascii_case("pci") {
        return None;
    }
    let ids = rest.split('\\').next()?;
    ids.split('&').find_map(|field| {
        let (key, value) = field.split_once('_')?;
        key.eq_ignore_ascii_case("ven").then_some(value)
    })
}

/// Opens `path` under `HKEY_LOCAL_MACHINE` with `access`. It opens an
/// existing key and never creates one.
pub(crate) fn open_hklm(path: &str, access: REG_SAM_FLAGS) -> Result<KeyGuard, u32> {
    let wide = wide_name(path);
    let mut key = HKEY::default();
    // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the
    // call; `key` is a writable handle slot. RegOpenKeyExW never creates.
    let status =
        unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(wide.as_ptr()), None, access, &mut key) };
    if status != ERROR_SUCCESS {
        return Err(status.0);
    }
    Ok(KeyGuard(key))
}

/// Lists the names of the subkeys of an open key.
fn subkey_names(key: &KeyGuard) -> Result<Vec<String>, DeviceError> {
    // Registry key names are at most 255 characters.
    let mut name = [0u16; 256];
    let mut names = Vec::new();
    let mut index = 0u32;
    loop {
        let mut len = name.len() as u32;
        // SAFETY: `name` is writable and its length in characters is passed
        // in `len`; the other out-parameters are not asked for.
        let status = unsafe {
            RegEnumKeyExW(key.0, index, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None)
        };
        if status == ERROR_NO_MORE_ITEMS {
            return Ok(names);
        }
        if status != ERROR_SUCCESS {
            return Err(DeviceError::Api { call: "RegEnumKeyExW", code: status.0 });
        }
        index += 1;
        names.push(String::from_utf16_lossy(&name[..len as usize]));
    }
}

/// Walks the display class key: every subkey named with four decimal digits,
/// with its `MatchingDeviceId`, `DriverDesc` and every binary value whose name
/// starts with `romOverride`. Sorted by subkey. A subkey that cannot be opened
/// is passed over; the class key itself missing or unreadable is an error.
/// Read-only: the class key is opened with `KEY_ENUMERATE_SUB_KEYS` and each
/// subkey with `KEY_QUERY_VALUE`.
pub fn class_key_adapters() -> Result<Vec<ClassKeyAdapter>, DeviceError> {
    let class = open_hklm(DISPLAY_CLASS_KEY, KEY_ENUMERATE_SUB_KEYS)
        .map_err(|code| DeviceError::Api { call: "RegOpenKeyExW", code })?;
    let mut names: Vec<String> =
        subkey_names(&class)?.into_iter().filter(|n| is_class_subkey(n)).collect();
    names.sort();
    let mut adapters = Vec::new();
    for subkey in names {
        let path = format!(r"{DISPLAY_CLASS_KEY}\{subkey}");
        let Ok(key) = open_hklm(&path, KEY_QUERY_VALUE) else { continue };
        let read = |name| read_string_value(&key, name).unwrap_or_default();
        adapters.push(ClassKeyAdapter {
            matching_device_id: read(windows::core::w!("MatchingDeviceId")),
            driver_desc: read(windows::core::w!("DriverDesc")),
            override_values: binary_values(&key, |name| name_has_prefix(name, OVERRIDE_PREFIX))?,
            subkey,
        });
    }
    Ok(adapters)
}

/// Deletes the override value `name` from the display class key's subkey
/// `subkey`. **Writes the registry.** Called by the engine's offline removal
/// and removal in Safe Mode, and by the command line's offline removal and
/// uninstall. Before any key is opened it refuses a subkey that is not four
/// decimal digits and a name that is not `romOverride` followed by one to four
/// letters or digits. The subkey is opened with `KEY_SET_VALUE` alone. A value
/// that is not there is success; a subkey that is not there is
/// [`DeviceError::NotFound`].
pub fn delete_class_key_override_value(subkey: &str, name: &str) -> Result<(), DeviceError> {
    check_class_subkey(subkey)?;
    check_class_override_name(name)?;
    let path = format!(r"{DISPLAY_CLASS_KEY}\{subkey}");
    let key = match open_hklm(&path, KEY_SET_VALUE) {
        Ok(key) => key,
        Err(code) if code == ERROR_FILE_NOT_FOUND.0 => {
            return Err(DeviceError::NotFound(format!("driver key {subkey} under the display class key")))
        }
        Err(code) => return Err(DeviceError::Api { call: "RegOpenKeyExW", code }),
    };
    let wide = wide_name(name);
    // SAFETY: `key` is an open key handle owned by the guard for the whole
    // call; `wide` is a NUL-terminated UTF-16 string that outlives the call.
    let status = unsafe { RegDeleteValueW(key.0, PCWSTR(wide.as_ptr())) };
    if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
        return Err(DeviceError::Api { call: "RegDeleteValueW", code: status.0 });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Only the pure checks and the read-only walk are tested. No test here
    // calls `delete_class_key_override_value`, and none may.

    fn adapter(matching_device_id: &str) -> ClassKeyAdapter {
        ClassKeyAdapter {
            subkey: "0000".into(),
            matching_device_id: matching_device_id.into(),
            driver_desc: String::new(),
            override_values: Vec::new(),
        }
    }

    #[test]
    fn subkey_names_are_four_decimal_digits() {
        for ok in ["0000", "0001", "0009", "0010", "9999"] {
            assert!(is_class_subkey(ok), "{ok}");
            assert!(check_class_subkey(ok).is_ok(), "{ok}");
        }
        for bad in [
            "", "0", "000", "00000", "000a", "Properties", "Configuration", "0000\\x", "..\\0",
            " 000", "000 ", "+001", "-001", "0\u{0663}00", "\u{0660}\u{0661}\u{0662}\u{0663}",
            "0000\0",
        ] {
            assert!(!is_class_subkey(bad), "{bad:?}");
            let refused = check_class_subkey(bad).unwrap_err();
            assert!(matches!(&refused, DeviceError::Refused(_)), "{bad:?}");
            assert!(refused.to_string().contains("nothing was deleted"), "{refused}");
        }
    }

    #[test]
    fn override_names_in_the_wide_sense_are_accepted() {
        for ok in [
            "romOverride0", "romOverride00", "romOverride09", "romOverride0A", "romOverride1f",
            "romOverride10", "romOverride99", "romOverrideFFFF", "romOverride1234",
            "ROMOVERRIDE00", "romoverride06", "RomOverrideAb", "romOverridex",
        ] {
            assert!(is_class_override_name(ok), "{ok}");
            assert!(check_class_override_name(ok).is_ok(), "{ok}");
        }
    }

    #[test]
    fn near_miss_override_names_are_refused() {
        for bad in [
            "",
            "romOverride",
            "romOverrid0",
            "romOverride12345",
            "romOverride00 ",
            " romOverride00",
            "xromOverride00",
            "romOverride-1",
            "romOverride_1",
            "romOverride0.",
            "romOverride0\\",
            "romOverride00\0",
            "romOverride\u{0663}",
            "romOverrideé",
            "romOverrid\u{0117}0",
            "DriverDesc",
            "MatchingDeviceId",
        ] {
            assert!(!is_class_override_name(bad), "{bad:?}");
            let refused = check_class_override_name(bad).unwrap_err();
            assert!(matches!(&refused, DeviceError::Refused(_)), "{bad:?}");
            assert!(refused.to_string().contains("was not deleted"), "{refused}");
        }
    }

    #[test]
    fn nvidia_is_told_by_the_vendor_field() {
        assert!(is_nvidia(&adapter(r"pci\ven_10de&dev_2757&subsys_13cd1043")));
        assert!(is_nvidia(&adapter(r"PCI\VEN_10DE&DEV_2860")));
        assert!(is_nvidia(&adapter(r"pci\ven_10de&cc_0300")));
        assert!(!is_nvidia(&adapter(r"pci\ven_8086&dev_a7a0&subsys_13cd1043")));
        assert!(!is_nvidia(&adapter(r"pci\ven_1002&dev_10de")));
        assert!(!is_nvidia(&adapter(r"pci\dev_10de&ven_8086")));
        assert!(!is_nvidia(&adapter(r"pci\ven_10de0&dev_2757")));
        assert!(!is_nvidia(&adapter(r"root\basicdisplay")));
        assert!(!is_nvidia(&adapter(r"usb\ven_10de")));
        assert!(!is_nvidia(&adapter("")));
    }

    #[test]
    fn the_class_key_walk_reads_this_machine() {
        let adapters = class_key_adapters().unwrap();
        assert!(!adapters.is_empty(), "no driver key under the display class key");
        for a in &adapters {
            assert!(is_class_subkey(&a.subkey), "{}", a.subkey);
            for v in &a.override_values {
                assert!(name_has_prefix(&v.name, OVERRIDE_PREFIX), "{}", v.name);
            }
        }
        let mut sorted: Vec<_> = adapters.iter().map(|a| a.subkey.clone()).collect();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), adapters.len());
    }
}
