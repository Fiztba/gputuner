//! Safe Mode: whether Windows was started in it, and the registration that
//! lets a service start there.
//!
//! *Reading.* [`is_safe_mode`] asks Windows for the `SM_CLEANBOOT` system
//! metric. [`registered_for_safe_mode`] reads the default value of the
//! service's key under `HKLM\SYSTEM\CurrentControlSet\Control\SafeBoot\Minimal`
//! and `...\Network`.
//!
//! *Writing.* [`register_for_safe_mode`] and [`unregister_for_safe_mode`]
//! **write the registry**: they create, and delete, one key named after the
//! service under each of those two keys, with its default value set to
//! `Service`, and nothing else (`docs/ARCHITECTURE.md`, "What this app
//! writes"). They are called by the command line's `service install` and
//! `service uninstall` alone, and the first also by the installed service at
//! a start that finds the registration gone. Before any key is opened each refuses a service
//! name that is not 1 to 256 ASCII letters, digits, `_`, `-` and `.`
//! ([`check_service_name`], pure), so that the name is always one key and
//! never a path. Registering creates the key with `RegCreateKeyExW` relative
//! to the opened group key, so no other key on the way can be created; the
//! group key is opened with `KEY_CREATE_SUB_KEY` and the service's key with
//! `KEY_SET_VALUE`. Unregistering uses `RegDeleteKeyW`, which deletes one key
//! without subkeys and never a tree. No test calls either function: the
//! tests cover the pure check and the reads.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCreateKeyExW, RegDeleteKeyW, RegGetValueW, RegSetValueExW, HKEY, HKEY_LOCAL_MACHINE,
    KEY_CREATE_SUB_KEY, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_CREATED_NEW_KEY,
    REG_CREATE_KEY_DISPOSITION, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CLEANBOOT};

use crate::adapter_registry::{wide_name, KeyGuard};
use crate::class_key::open_hklm;
use crate::devices::{wide_to_string, DeviceError};

/// The Safe Mode key under `HKEY_LOCAL_MACHINE`.
pub const SAFE_BOOT_KEY: &str = r"SYSTEM\CurrentControlSet\Control\SafeBoot";

/// The two kinds of Safe Mode a service is registered for: without and with
/// networking. Registered in this order and undone in the reverse.
pub const SAFE_BOOT_GROUPS: [&str; 2] = ["Minimal", "Network"];

/// The default value of a registered service's key.
pub const SAFE_BOOT_SERVICE_VALUE: &str = "Service";

/// The longest service name Windows accepts.
const MAX_SERVICE_NAME: usize = 256;

/// True when Windows was started in Safe Mode (with or without networking),
/// from the `SM_CLEANBOOT` system metric.
pub fn is_safe_mode() -> bool {
    // SAFETY: GetSystemMetrics takes a plain index and touches no memory of ours.
    unsafe { GetSystemMetrics(SM_CLEANBOOT) != 0 }
}

/// Whether `name` can be used as a service name here: 1 to 256 characters,
/// each an ASCII letter, an ASCII digit, `_`, `-` or `.`, so that it is
/// always one registry key and never a path. Pure.
pub fn is_valid_service_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_SERVICE_NAME
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// Refuses, with a sentence, a service name that [`is_valid_service_name`]
/// refuses. Pure.
pub fn check_service_name(name: &str) -> Result<(), DeviceError> {
    if is_valid_service_name(name) {
        return Ok(());
    }
    Err(DeviceError::Refused(format!(
        "the Safe Mode registration was not changed: \"{name}\" is not a service name this app \
         uses, which is 1 to {MAX_SERVICE_NAME} letters, digits, '_', '-' and '.'"
    )))
}

/// `SafeBoot\<group>` under `HKEY_LOCAL_MACHINE`.
fn group_path(group: &str) -> String {
    format!(r"{SAFE_BOOT_KEY}\{group}")
}

/// Creates the service's key under one group and sets its default value.
/// **Writes the registry.** A key this call created is deleted again when
/// the value cannot be set.
fn register_in(group: &str, service_name: &str) -> Result<(), DeviceError> {
    let parent = open_hklm(&group_path(group), KEY_CREATE_SUB_KEY)
        .map_err(|code| DeviceError::Api { call: "RegOpenKeyExW", code })?;
    let wide = wide_name(service_name);
    let mut key = HKEY::default();
    let mut disposition = REG_CREATE_KEY_DISPOSITION(0);
    // SAFETY: `parent` is an open key owned by its guard; `wide` is a
    // NUL-terminated UTF-16 string that outlives the call; no class and no
    // security attributes are passed; `key` and `disposition` are writable.
    let status = unsafe {
        RegCreateKeyExW(
            parent.0,
            PCWSTR(wide.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            Some(&mut disposition),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(DeviceError::Api { call: "RegCreateKeyExW", code: status.0 });
    }
    let key = KeyGuard(key);
    let data: Vec<u8> =
        wide_name(SAFE_BOOT_SERVICE_VALUE).iter().flat_map(|c| c.to_le_bytes()).collect();
    // SAFETY: `key` is an open key owned by its guard; a null name sets the
    // default value; `data` is a NUL-terminated UTF-16 string as bytes,
    // passed with its exact length by the wrapper.
    let status = unsafe { RegSetValueExW(key.0, PCWSTR::null(), None, REG_SZ, Some(&data)) };
    drop(key);
    if status != ERROR_SUCCESS {
        if disposition == REG_CREATED_NEW_KEY {
            let _ = unregister_in(group, service_name);
        }
        return Err(DeviceError::Api { call: "RegSetValueExW", code: status.0 });
    }
    Ok(())
}

/// Deletes the service's key under one group; not there is success.
/// **Writes the registry.**
fn unregister_in(group: &str, service_name: &str) -> Result<(), DeviceError> {
    // The parent's access does not govern the deletion (the key's own DELETE
    // right does), so it is opened for query only.
    let parent = match open_hklm(&group_path(group), KEY_QUERY_VALUE) {
        Ok(parent) => parent,
        Err(code) if code == ERROR_FILE_NOT_FOUND.0 => return Ok(()),
        Err(code) => return Err(DeviceError::Api { call: "RegOpenKeyExW", code }),
    };
    let wide = wide_name(service_name);
    // SAFETY: `parent` is an open key owned by its guard; `wide` is a
    // NUL-terminated UTF-16 string that outlives the call. RegDeleteKeyW
    // deletes one key without subkeys and fails on a key that has any.
    let status = unsafe { RegDeleteKeyW(parent.0, PCWSTR(wide.as_ptr())) };
    if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
        return Err(DeviceError::Api { call: "RegDeleteKeyW", code: status.0 });
    }
    Ok(())
}

/// Whether the service's key under one group has the default value
/// `Service`. Read-only.
fn registered_in(group: &str, service_name: &str) -> Result<bool, DeviceError> {
    let path = wide_name(&format!(r"{}\{service_name}", group_path(group)));
    let mut buffer = [0u16; 64];
    let mut bytes = size_of_val(&buffer) as u32;
    // SAFETY: `path` is NUL-terminated and outlives the call; a null value
    // name reads the default value; `buffer` is writable and `bytes` holds
    // its exact size in bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(path.as_ptr()),
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status == ERROR_FILE_NOT_FOUND || status == ERROR_MORE_DATA {
        // No key, no default value, or a value too long to be "Service".
        return Ok(false);
    }
    if status != ERROR_SUCCESS {
        return Err(DeviceError::Api { call: "RegGetValueW", code: status.0 });
    }
    let chars = (bytes as usize / 2).min(buffer.len());
    Ok(wide_to_string(&buffer[..chars]).eq_ignore_ascii_case(SAFE_BOOT_SERVICE_VALUE))
}

/// Registers the service `service_name` to be started in Safe Mode, with and
/// without networking. **Writes the registry.** Called by the command line's
/// `service install`, and by the installed service at a start that finds the
/// registration gone, as a Windows setup leaves it. Registered means: under both `SafeBoot\Minimal`
/// and `SafeBoot\Network` there is a key named after the service whose
/// default value is the text `Service`. A name that [`check_service_name`]
/// refuses is refused before any key is opened. Both or neither: when the
/// second group fails, the first is undone, and the error says so. Safe to
/// repeat.
pub fn register_for_safe_mode(service_name: &str) -> Result<(), DeviceError> {
    check_service_name(service_name)?;
    for (index, group) in SAFE_BOOT_GROUPS.iter().enumerate() {
        let Err(cause) = register_in(group, service_name) else { continue };
        let mut undo = Vec::new();
        for done in SAFE_BOOT_GROUPS[..index].iter().rev() {
            match unregister_in(done, service_name) {
                Ok(()) => undo.push(format!(r"the registration under SafeBoot\{done} was undone")),
                Err(e) => undo.push(format!(
                    r"the registration under SafeBoot\{done} could not be undone ({e}) and is still there"
                )),
            }
        }
        let undo = if undo.is_empty() {
            "Nothing was registered.".to_owned()
        } else {
            format!("{}.", capitalise(&undo.join("; ")))
        };
        return Err(DeviceError::Failed(format!(
            r"the service {service_name} was not registered for Safe Mode: writing its key under SafeBoot\{group} failed ({cause}). {undo}"
        )));
    }
    Ok(())
}

/// Removes the service's Safe Mode registration: deletes its key under
/// `SafeBoot\Minimal` and `SafeBoot\Network`. **Writes the registry.** Called
/// by the command line's `service uninstall` alone. A key that is not there
/// is success. A name that [`check_service_name`] refuses is refused before
/// any key is opened. Both groups are tried even when the first fails; the
/// error names each that failed. Safe to repeat.
pub fn unregister_for_safe_mode(service_name: &str) -> Result<(), DeviceError> {
    check_service_name(service_name)?;
    let failed: Vec<String> = SAFE_BOOT_GROUPS
        .iter()
        .filter_map(|group| {
            unregister_in(group, service_name)
                .err()
                .map(|e| format!(r"deleting its key under SafeBoot\{group} failed ({e})"))
        })
        .collect();
    if failed.is_empty() {
        return Ok(());
    }
    Err(DeviceError::Failed(format!(
        "the Safe Mode registration of the service {service_name} was not fully removed: {}",
        failed.join("; ")
    )))
}

/// Whether the service `service_name` is registered to be started in Safe
/// Mode: true only when both `SafeBoot\Minimal` and `SafeBoot\Network` hold
/// its key with the default value `Service`. Read-only. A name that
/// [`check_service_name`] refuses is refused before any key is opened.
pub fn registered_for_safe_mode(service_name: &str) -> Result<bool, DeviceError> {
    check_service_name(service_name)?;
    for group in SAFE_BOOT_GROUPS {
        if !registered_in(group, service_name)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The text with its first letter in upper case.
fn capitalise(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Only the pure check and the reads are tested. No test here calls
    // `register_for_safe_mode` or `unregister_for_safe_mode`, and none may.

    #[test]
    fn service_names_are_accepted() {
        let longest = "a".repeat(256);
        for ok in ["GPUTuner2Service", crate::SERVICE_NAME, "a", "A_b-c.d", "0", longest.as_str()] {
            assert!(is_valid_service_name(ok), "{ok}");
            assert!(check_service_name(ok).is_ok(), "{ok}");
        }
    }

    #[test]
    fn near_miss_service_names_are_refused() {
        let too_long = "a".repeat(257);
        for bad in [
            "",
            too_long.as_str(),
            r"Minimal\GPUTuner2Service",
            "GPUTuner2Service\\",
            "GPUTuner/Service",
            "GPUTuner Service",
            " GPUTuner2Service",
            "GPUTuner2Service\0",
            "GPUTuner2Servicé",
            "GPUTuner\u{0663}",
            "GPU:Tuner",
            "GPU*",
        ] {
            assert!(!is_valid_service_name(bad), "{bad:?}");
            let refused = check_service_name(bad).unwrap_err();
            assert!(matches!(&refused, DeviceError::Refused(_)), "{bad:?}");
            assert!(refused.to_string().contains("was not changed"), "{refused}");
        }
    }

    #[test]
    fn this_run_is_not_in_safe_mode() {
        assert!(!is_safe_mode());
    }

    #[test]
    fn a_made_up_service_is_not_registered() {
        assert!(!registered_for_safe_mode("GPUTunerTestNoSuchService.7f3a").unwrap());
    }

    #[test]
    fn the_read_refuses_a_bad_name() {
        assert!(matches!(registered_for_safe_mode(r"..\Minimal"), Err(DeviceError::Refused(_))));
    }

    #[test]
    fn capitalise_upper_cases_the_first_letter() {
        assert_eq!(capitalise("the key"), "The key");
        assert_eq!(capitalise(""), "");
    }
}
