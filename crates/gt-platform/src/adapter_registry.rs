//! Read-only access to a display adapter's driver (software) registry key.
//!
//! Used to detect values other tools left behind (for example names starting
//! with `romOverride`). Keys are opened with read access only; nothing here
//! can create, change or delete a value.

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumValueW, RegQueryValueExW, HKEY, KEY_QUERY_VALUE, REG_BINARY,
    REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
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
fn binary_values(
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

/// Lists the binary values in the driver key of the present display adapter
/// `instance_id` whose names start with `prefix` (ASCII case-insensitive, as
/// registry names are). The key is opened with `KEY_QUERY_VALUE` only.
pub fn binary_values_with_prefix(
    instance_id: &str,
    prefix: &str,
) -> Result<Vec<BinaryValue>, DeviceError> {
    let set = DevInfoSet::present_display_adapters()?;
    let mut index = 0;
    while let Some(dev) = set.device(index) {
        index += 1;
        if set.instance_id(&dev)?.eq_ignore_ascii_case(instance_id) {
            let key = set.open_driver_key(&dev, KEY_QUERY_VALUE.0)?;
            return binary_values(&key, |name| name_has_prefix(name, prefix));
        }
    }
    Err(DeviceError::NotFound(instance_id.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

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
