//! A display adapter's driver (software) registry key: reading its values,
//! and writing the power-ceiling override's values in it.
//!
//! *Reading.* [`binary_values_with_prefix`] lists binary values, used to see
//! what is in the key (for example values named `romOverride...`, this
//! app's or another tool's). It opens the key for query only.
//!
//! *Writing.* [`set_override_value`] and [`delete_override_value`] **write
//! the registry**: they create, replace and delete `romOverride` values in
//! the adapter's driver key, and nothing else in that key or anywhere else
//! (`docs/ARCHITECTURE.md`, "The power-ceiling override": "What this app
//! writes"). They are called by the NVIDIA backend alone, for the engine's
//! override apply and its removal, and by nothing else. Before the key is
//! opened, each refuses any name that is not one of the names this app
//! writes, `romOverride00` to `romOverride09` exactly (case included), and
//! setting also refuses data that is not exactly 14 bytes
//! ([`check_override_name`], [`check_override_value`], both pure). That
//! check is the reason these two cannot be turned on any other value of the
//! key. The key is opened with `KEY_SET_VALUE` alone, which both need and
//! which reads nothing and creates no key. No test calls either function:
//! the tests cover the pure checks only.

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegEnumValueW, RegQueryValueExW, RegSetValueExW, HKEY,
    KEY_QUERY_VALUE, KEY_SET_VALUE, REG_BINARY, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
};

use crate::devices::{wide_to_string, DevInfoSet, DeviceError};

/// A binary value found in an adapter's driver key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinaryValue {
    /// Value name as stored.
    pub name: String,
    /// Raw value data.
    pub data: Vec<u8>,
}

/// Owned registry key handle, closed on drop.
pub(crate) struct KeyGuard(pub(crate) HKEY);

impl Drop for KeyGuard {
    fn drop(&mut self) {
        // SAFETY: the handle is an open key owned by this guard, closed once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

/// Case-insensitive (ASCII) test that `name` starts with `prefix`.
pub fn name_has_prefix(name: &str, prefix: &str) -> bool {
    name.len() >= prefix.len()
        && name.is_char_boundary(prefix.len())
        && name[..prefix.len()].eq_ignore_ascii_case(prefix)
}

/// Reads a string value; `None` when it is absent or not a string.
pub(crate) fn read_string_value(key: &KeyGuard, name: PCWSTR) -> Option<String> {
    let mut buf = [0u16; 256];
    let mut size = std::mem::size_of_val(&buf) as u32;
    let mut kind = REG_VALUE_TYPE(0);
    // SAFETY: `name` is a NUL-terminated literal; `size` is the byte length of
    // `buf`, which is writable for the call.
    let status = unsafe {
        RegQueryValueExW(
            key.0,
            name,
            None,
            Some(&mut kind),
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS || (kind != REG_SZ && kind != REG_EXPAND_SZ) {
        return None;
    }
    let chars = (size as usize / 2).min(buf.len());
    Some(wide_to_string(&buf[..chars])).filter(|s| !s.is_empty())
}

/// Enumerates every `REG_BINARY` value of an open key whose name passes `keep`.
pub(crate) fn binary_values(
    key: &KeyGuard,
    keep: impl Fn(&str) -> bool,
) -> Result<Vec<BinaryValue>, DeviceError> {
    // Registry value names are at most 16383 characters.
    let mut name = vec![0u16; 16384];
    let mut data = vec![0u8; 4096];
    let mut found = Vec::new();
    let mut index = 0u32;
    loop {
        let mut name_len = name.len() as u32;
        let mut data_len = data.len() as u32;
        let mut kind = 0u32;
        // SAFETY: both buffers are writable and their lengths are passed in
        // `name_len` (characters) and `data_len` (bytes).
        let status = unsafe {
            RegEnumValueW(
                key.0,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &mut name_len,
                None,
                Some(&mut kind),
                Some(data.as_mut_ptr()),
                Some(&mut data_len),
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            return Ok(found);
        }
        if status == ERROR_MORE_DATA && data_len as usize > data.len() {
            data.resize(data_len as usize, 0);
            continue; // retry the same index with a larger buffer
        }
        if status != ERROR_SUCCESS {
            return Err(DeviceError::Api { call: "RegEnumValueW", code: status.0 });
        }
        index += 1;
        let value_name = String::from_utf16_lossy(&name[..name_len as usize]);
        if kind == REG_BINARY.0 && keep(&value_name) {
            found.push(BinaryValue { name: value_name, data: data[..data_len as usize].to_vec() });
        }
    }
}

/// Finds the present display adapter `instance_id` (ASCII case-insensitive)
/// among the display adapters, opens its driver key with `access`, and runs
/// `f` on the key while the device set is still open. The read and the two
/// writes all find the key this way, so they are about the same key.
fn with_driver_key<T>(
    instance_id: &str,
    access: u32,
    f: impl FnOnce(&KeyGuard) -> Result<T, DeviceError>,
) -> Result<T, DeviceError> {
    let set = DevInfoSet::present_display_adapters()?;
    let mut index = 0;
    while let Some(dev) = set.device(index) {
        index += 1;
        if set.instance_id(&dev)?.eq_ignore_ascii_case(instance_id) {
            let key = set.open_driver_key(&dev, access)?;
            return f(&key);
        }
    }
    Err(DeviceError::NotFound(instance_id.to_owned()))
}

/// Lists the binary values in the driver key of the present display adapter
/// `instance_id` whose names start with `prefix` (ASCII case-insensitive, as
/// registry names are). The key is opened with `KEY_QUERY_VALUE` only.
pub fn binary_values_with_prefix(
    instance_id: &str,
    prefix: &str,
) -> Result<Vec<BinaryValue>, DeviceError> {
    with_driver_key(instance_id, KEY_QUERY_VALUE.0, |key| {
        binary_values(key, |name| name_has_prefix(name, prefix))
    })
}

/// What every override value's name starts with, in the case this app
/// writes it.
const OVERRIDE_NAME_STEM: &str = "romOverride0";

/// Size of an override value's data in the one form this app writes.
pub const OVERRIDE_VALUE_BYTES: usize = 14;

/// Whether `name` is the name of an override value as this app writes
/// them: `romOverride` followed by two decimal digits from `00` to `09`,
/// compared exactly, case included. Pure.
pub fn is_override_name(name: &str) -> bool {
    match name.strip_prefix(OVERRIDE_NAME_STEM) {
        Some(rest) => rest.len() == 1 && rest.bytes().all(|digit| digit.is_ascii_digit()),
        None => false,
    }
}

/// Refuses, with a sentence, a name that is not an override value's name as
/// this app writes them ([`is_override_name`]). `doing` is what would have
/// been done with it ("written", "deleted"). Pure.
pub fn check_override_name(name: &str, doing: &str) -> Result<(), DeviceError> {
    if is_override_name(name) {
        return Ok(());
    }
    Err(DeviceError::Refused(format!(
        "the registry value \"{name}\" was not {doing}: GPUTuner only writes and deletes the \
         override values romOverride00 to romOverride09 in a display adapter's driver key"
    )))
}

/// Refuses, with a sentence, a value that this app would not write: a name
/// that [`check_override_name`] refuses, or data that is not exactly
/// [`OVERRIDE_VALUE_BYTES`] long. Pure.
pub fn check_override_value(name: &str, data: &[u8]) -> Result<(), DeviceError> {
    check_override_name(name, "written")?;
    if data.len() != OVERRIDE_VALUE_BYTES {
        return Err(DeviceError::Refused(format!(
            "the override value {name} was not written: it holds {} bytes, and an override value \
             holds exactly {OVERRIDE_VALUE_BYTES}",
            data.len()
        )));
    }
    Ok(())
}

/// A value name as a NUL-terminated UTF-16 string.
pub(crate) fn wide_name(name: &str) -> Vec<u16> {
    name.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Sets the binary value `name` to `data` in the driver key of the present
/// display adapter `instance_id`, creating the value or replacing it.
/// **Writes the registry.** Called by the NVIDIA backend alone, for the
/// engine's override apply. A name or data that [`check_override_value`]
/// refuses is refused before the key is opened. The key is found as
/// [`binary_values_with_prefix`] finds it and opened with `KEY_SET_VALUE`
/// alone. Nothing is read back here: that is the caller's job.
pub fn set_override_value(instance_id: &str, name: &str, data: &[u8]) -> Result<(), DeviceError> {
    check_override_value(name, data)?;
    let wide = wide_name(name);
    with_driver_key(instance_id, KEY_SET_VALUE.0, |key| {
        // SAFETY: `key` is an open key handle owned by the guard for the
        // whole call; `wide` is a NUL-terminated UTF-16 string that outlives
        // the call; `data` is a live slice whose pointer and length the
        // wrapper passes as they are.
        let status =
            unsafe { RegSetValueExW(key.0, PCWSTR(wide.as_ptr()), None, REG_BINARY, Some(data)) };
        if status != ERROR_SUCCESS {
            return Err(DeviceError::Api { call: "RegSetValueExW", code: status.0 });
        }
        Ok(())
    })
}

/// Deletes the value `name` from the driver key of the present display
/// adapter `instance_id`. **Writes the registry.** Called by the NVIDIA
/// backend alone, for the engine's override apply (undoing its own write)
/// and its removal. A value that is not there is success. A name that
/// [`check_override_name`] refuses is refused before the key is opened. The
/// key is found as [`binary_values_with_prefix`] finds it and opened with
/// `KEY_SET_VALUE` alone.
pub fn delete_override_value(instance_id: &str, name: &str) -> Result<(), DeviceError> {
    check_override_name(name, "deleted")?;
    let wide = wide_name(name);
    with_driver_key(instance_id, KEY_SET_VALUE.0, |key| {
        // SAFETY: `key` is an open key handle owned by the guard for the
        // whole call; `wide` is a NUL-terminated UTF-16 string that outlives
        // the call.
        let status = unsafe { RegDeleteValueW(key.0, PCWSTR(wide.as_ptr())) };
        if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
            return Err(DeviceError::Api { call: "RegDeleteValueW", code: status.0 });
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Only the pure checks are tested. No test here calls
    // `set_override_value` or `delete_override_value`, and none may.

    #[test]
    fn every_name_this_app_writes_is_accepted() {
        for digit in 0..10 {
            let name = format!("romOverride{digit:02}");
            assert!(is_override_name(&name), "{name}");
            assert!(check_override_name(&name, "deleted").is_ok(), "{name}");
            assert!(check_override_value(&name, &[0; 14]).is_ok(), "{name}");
        }
    }

    #[test]
    fn near_misses_are_refused() {
        let misses = [
            "",
            "romOverride",
            "romoverride00",
            "ROMOVERRIDE00",
            "RomOverride00",
            "romOverRide01",
            "romOverride0",
            "romOverride1",
            "romOverride000",
            "romOverride001",
            "romOverride10",
            "romOverride11",
            "romOverride99",
            "romOverride0a",
            "romOverride0A",
            "romOverride0f",
            "romOverride1a",
            "xromOverride00",
            " romOverride00",
            "romOverride00 ",
            "romOverride00x",
            "romOverride00\0",
            "romOverride0\u{0663}",
            "romOverride0-",
            "romOverride+1",
            "DriverVersion",
        ];
        for name in misses {
            assert!(!is_override_name(name), "{name:?}");
            let refused = check_override_name(name, "deleted").unwrap_err();
            assert!(matches!(&refused, DeviceError::Refused(_)), "{name:?}");
            let text = refused.to_string();
            assert!(text.contains("was not deleted"), "{text}");
            assert!(text.contains("romOverride00 to romOverride09"), "{text}");
            let refused = check_override_value(name, &[0; 14]).unwrap_err();
            assert!(refused.to_string().contains("was not written"), "{refused}");
        }
    }

    #[test]
    fn only_data_of_exactly_fourteen_bytes_is_accepted() {
        assert!(check_override_value("romOverride03", &[0; 14]).is_ok());
        for len in [0, 13, 15, 28] {
            let refused = check_override_value("romOverride03", &vec![0; len]).unwrap_err();
            assert!(matches!(&refused, DeviceError::Refused(_)));
            let text = refused.to_string();
            assert!(text.contains("romOverride03 was not written"), "{text}");
            assert!(text.contains(&format!("holds {len} bytes")), "{text}");
        }
        // A bad name is refused whatever the data.
        let refused = check_override_value("romOverride10", &[0; 14]).unwrap_err();
        assert!(refused.to_string().contains("\"romOverride10\" was not written"));
    }

    #[test]
    fn names_are_wide_and_terminated() {
        assert_eq!(wide_name("ab"), vec![0x61, 0x62, 0]);
    }

    #[test]
    fn prefix_match_ignores_ascii_case() {
        assert!(name_has_prefix("romOverride0", "romOverride"));
        assert!(name_has_prefix("ROMOVERRIDE", "romOverride"));
        assert!(name_has_prefix("anything", ""));
        assert!(!name_has_prefix("romOverrid", "romOverride"));
        assert!(!name_has_prefix("xromOverride", "romOverride"));
        assert!(!name_has_prefix("é", "a"));
    }

    #[test]
    fn unknown_adapter_is_not_found() {
        let err = binary_values_with_prefix(r"PCI\VEN_FFFF&DEV_FFFF\none", "x").unwrap_err();
        assert!(matches!(err, DeviceError::NotFound(_)));
    }

    #[test]
    fn listing_present_adapters_reads_without_error() {
        for a in crate::devices::enumerate_display_adapters().unwrap() {
            if let Ok(values) = binary_values_with_prefix(&a.instance_id, "romOverride") {
                assert!(values.iter().all(|v| name_has_prefix(&v.name, "romOverride")));
            }
        }
    }
}
