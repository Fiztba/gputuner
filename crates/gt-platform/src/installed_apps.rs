//! The app's entry under Windows' "Installed apps": one registry key whose
//! values Windows shows and whose `UninstallString` it runs to remove the
//! app (`docs/ARCHITECTURE.md`, "The setup's second slice", step 10 of
//! install). The value names are from Microsoft Learn, "Windows Installer
//! Properties for the Uninstall Registry Key"; `DisplayIcon`, `NoModify`
//! and `NoRepair` are not on that page.
//!
//! Every function here **takes the root key and the path of the key as
//! parameters**: the command line passes `HKEY_LOCAL_MACHINE` and
//! [`UNINSTALL_KEY_PATH`]; the one test that writes, which is ignored and
//! run by hand, passes a key of its own under `HKEY_CURRENT_USER`. Every key
//! is opened in the 64-bit view of the registry (`KEY_WOW64_64KEY`).
//!
//! *Reading.* [`read_values`] opens the key for query only and lists its
//! values.
//!
//! *Writing.* [`write_values`] and [`delete_key`] **write the registry**:
//! the first deletes a key that is there (refusing one with subkeys, with
//! nothing changed), creates it new and sets every value it is given (every
//! value written and none kept); the second deletes the key, one key without subkeys and
//! never a tree (`RegDeleteKeyExW`). [`delete_value`] deletes one value of
//! a key: uninstall takes the overlay's out of the user's
//! [`RUN_KEY_PATH`] with it. They are called by the command line's
//! `service install` and `service uninstall` alone. Before any key is
//! opened each refuses a path that [`check_key_path`] refuses (pure). No
//! test that runs by default calls either.
//!
//! References (Microsoft Learn): `RegCreateKeyExW`, `RegOpenKeyExW`,
//! `RegQueryInfoKeyW`, `RegEnumValueW` (value names are at most 16,383
//! characters), `RegSetValueExW`, `RegDeleteValueW`, `RegDeleteKeyExW`
//! (`KEY_WOW64_64KEY` names the view; the key must have no subkeys);
//! "Registry Value Types" (`REG_SZ`, `REG_DWORD`, little-endian).

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS,
};
use windows::Win32::System::Registry::{
    RegCreateKeyExW, RegDeleteKeyExW, RegDeleteValueW, RegEnumValueW, RegOpenKeyExW,
    RegQueryInfoKeyW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
    KEY_QUERY_VALUE, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_DWORD, REG_OPTION_NON_VOLATILE,
    REG_SAM_FLAGS, REG_SZ,
};

use crate::adapter_registry::{wide_name, KeyGuard};
use crate::devices::{wide_to_string, DeviceError};

/// The path of the app's entry under `HKEY_LOCAL_MACHINE`: the uninstall
/// key of Windows with [`crate::INSTALLED_APPS_KEY_NAME`].
pub const UNINSTALL_KEY_PATH: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\GPUTuner2";

/// The path under `HKEY_CURRENT_USER` of the programs that start when the
/// user signs in (Microsoft Learn, "Run and RunOnce Registry Keys"). The
/// window puts the overlay there ([`crate::OVERLAY_RUN_VALUE`]).
pub const RUN_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// The root key a path is under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Root {
    /// `HKEY_LOCAL_MACHINE`, where the entry of an app installed for all
    /// users is.
    LocalMachine,
    /// `HKEY_CURRENT_USER`: the user's own list of programs that start at
    /// sign-in, and the test's own key.
    CurrentUser,
}

impl Root {
    fn hkey(self) -> HKEY {
        match self {
            Self::LocalMachine => HKEY_LOCAL_MACHINE,
            Self::CurrentUser => HKEY_CURRENT_USER,
        }
    }

    /// The root's name as Windows writes it. Pure.
    pub fn name(self) -> &'static str {
        match self {
            Self::LocalMachine => "HKEY_LOCAL_MACHINE",
            Self::CurrentUser => "HKEY_CURRENT_USER",
        }
    }
}

/// One value's data as it is read or written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegData {
    /// A `REG_SZ` string.
    Text(String),
    /// A `REG_DWORD` number.
    Number(u32),
    /// A value of any other type (or a `REG_DWORD` that is not four bytes
    /// long), with its type number. Never written.
    Other(u32),
}

/// What install writes into the entry. The two numbers `NoModify` and
/// `NoRepair` are always 1, and so not fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallEntry {
    /// `DisplayName`: the name Windows lists.
    pub display_name: String,
    /// `DisplayVersion`.
    pub display_version: String,
    /// `Publisher`.
    pub publisher: String,
    /// `UninstallString`: the command Windows runs to remove the app.
    pub uninstall_string: String,
    /// `InstallLocation`: the program folder.
    pub install_location: String,
    /// `DisplayIcon`: the program whose icon Windows shows.
    pub display_icon: String,
    /// `EstimatedSize`, in KiB.
    pub estimated_size_kib: u32,
}

impl UninstallEntry {
    /// The values of the entry, by name, in the order they are written.
    /// Pure.
    pub fn values(&self) -> Vec<(&'static str, RegData)> {
        let text = |value: &str| RegData::Text(value.to_owned());
        vec![
            ("DisplayName", text(&self.display_name)),
            ("DisplayVersion", text(&self.display_version)),
            ("Publisher", text(&self.publisher)),
            ("UninstallString", text(&self.uninstall_string)),
            ("InstallLocation", text(&self.install_location)),
            ("DisplayIcon", text(&self.display_icon)),
            ("EstimatedSize", RegData::Number(self.estimated_size_kib)),
            ("NoModify", RegData::Number(1)),
            ("NoRepair", RegData::Number(1)),
        ]
    }
}

/// The longest name of a key in a path, and of a value, in characters.
const MAX_KEY_NAME: usize = 255;
const MAX_VALUE_NAME: usize = 16_383;

/// Refuses, with a sentence, a path that is not one or more key names
/// joined by single backslashes: empty, with a backslash at either end or
/// two in a row, a name longer than 255 characters, or a control character.
/// Pure.
pub fn check_key_path(path: &str) -> Result<(), DeviceError> {
    let refused = |why: &str| {
        Err(DeviceError::Refused(format!(
            "the registry was not touched: the key path \"{}\" {why}",
            path.escape_debug()
        )))
    };
    if path.is_empty() {
        return refused("is empty");
    }
    if path.chars().any(char::is_control) {
        return refused("holds a control character");
    }
    for name in path.split('\\') {
        if name.is_empty() {
            return refused("has an empty key name (a backslash at an end or two in a row)");
        }
        if name.chars().count() > MAX_KEY_NAME {
            return refused("has a key name longer than 255 characters");
        }
    }
    Ok(())
}

/// Refuses values that cannot be written: a name that is empty, too long
/// or holds a NUL, data of another type than text or number, a text that
/// holds a NUL, and a name given twice (without regard to case, as the
/// registry compares). Pure.
pub fn check_values(values: &[(&str, RegData)]) -> Result<(), DeviceError> {
    let refused = |why: String| Err(DeviceError::Refused(format!("the registry was not touched: {why}")));
    for (index, (name, data)) in values.iter().enumerate() {
        if name.is_empty() || name.chars().count() > MAX_VALUE_NAME || name.contains('\0') {
            return refused(format!("\"{}\" is not a value name", name.escape_debug()));
        }
        match data {
            RegData::Text(text) if text.contains('\0') => {
                return refused(format!("the text of {name} holds a NUL character"))
            }
            RegData::Text(_) | RegData::Number(_) => {}
            RegData::Other(kind) => {
                return refused(format!("{name} is of registry type {kind}, which is never written"))
            }
        }
        if values[..index].iter().any(|(earlier, _)| earlier.eq_ignore_ascii_case(name)) {
            return refused(format!("{name} is given twice"));
        }
    }
    Ok(())
}

/// Opens `path` under `root` in the 64-bit view with `access`; `None` when
/// it is not there. Never creates.
fn open(root: Root, path: &str, access: u32) -> Result<Option<KeyGuard>, DeviceError> {
    let wide = wide_name(path);
    let mut key = HKEY::default();
    // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the
    // call; `key` is a writable handle slot. RegOpenKeyExW never creates.
    let status = unsafe {
        RegOpenKeyExW(
            root.hkey(),
            PCWSTR(wide.as_ptr()),
            None,
            REG_SAM_FLAGS(access | KEY_WOW64_64KEY.0),
            &mut key,
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if status != ERROR_SUCCESS {
        return Err(DeviceError::Api { call: "RegOpenKeyExW", code: status.0 });
    }
    Ok(Some(KeyGuard(key)))
}

/// The longest value data of an open key, in bytes. Read-only.
fn longest_data(key: &KeyGuard) -> Result<u32, DeviceError> {
    let mut longest = 0u32;
    // SAFETY: `key` is an open key owned by its guard; only the longest
    // data length is asked for, into a writable u32.
    let status = unsafe {
        RegQueryInfoKeyW(
            key.0,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(&mut longest),
            None,
            None,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(DeviceError::Api { call: "RegQueryInfoKeyW", code: status.0 });
    }
    Ok(longest)
}

/// How many subkeys an open key has. Read-only.
fn subkey_count(key: &KeyGuard) -> Result<u32, DeviceError> {
    let mut subkeys = 0u32;
    // SAFETY: `key` is an open key owned by its guard; only the number of
    // subkeys is asked for, into a writable u32.
    let status = unsafe {
        RegQueryInfoKeyW(
            key.0,
            None,
            None,
            None,
            Some(&mut subkeys),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(DeviceError::Api { call: "RegQueryInfoKeyW", code: status.0 });
    }
    Ok(subkeys)
}

/// What the raw data of a value of type `kind` is. Pure.
fn data_of(kind: u32, bytes: &[u8]) -> RegData {
    if kind == REG_SZ.0 {
        let wide: Vec<u16> =
            bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
        return RegData::Text(wide_to_string(&wide));
    }
    if kind == REG_DWORD.0 {
        if let Ok(four) = <[u8; 4]>::try_from(bytes) {
            return RegData::Number(u32::from_le_bytes(four));
        }
    }
    RegData::Other(kind)
}

/// Every value of an open key, by name, in the order the registry lists
/// them. Read-only.
fn all_values(key: &KeyGuard) -> Result<Vec<(String, RegData)>, DeviceError> {
    let mut name = vec![0u16; MAX_VALUE_NAME + 1];
    let mut data = vec![0u8; usize::try_from(longest_data(key)?).unwrap_or(0).max(4)];
    let mut values = Vec::new();
    let mut index = 0u32;
    // A value that grows while it is listed is asked for again, a few times.
    let mut retries = 0;
    loop {
        let mut name_len = name.len() as u32;
        let mut kind = 0u32;
        let mut data_len = data.len() as u32;
        // SAFETY: `key` is an open key owned by its guard; `name` is
        // writable for `name_len` characters and `data` for `data_len`
        // bytes; `kind` is a writable u32.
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
            return Ok(values);
        }
        if status == ERROR_MORE_DATA && retries < 3 {
            retries += 1;
            let wanted = usize::try_from(data_len).unwrap_or(0).max(data.len() * 2);
            data.resize(wanted, 0);
            continue;
        }
        if status != ERROR_SUCCESS {
            return Err(DeviceError::Api { call: "RegEnumValueW", code: status.0 });
        }
        retries = 0;
        let name_len = usize::try_from(name_len).unwrap_or(0).min(name.len());
        let data_len = usize::try_from(data_len).unwrap_or(0).min(data.len());
        values.push((String::from_utf16_lossy(&name[..name_len]), data_of(kind, &data[..data_len])));
        index += 1;
    }
}

/// Every value of the key `path` under `root`, by name; `None` when the key
/// is not there. Read-only: the key is opened for query alone. A path that
/// [`check_key_path`] refuses is refused before any key is opened.
pub fn read_values(root: Root, path: &str) -> Result<Option<Vec<(String, RegData)>>, DeviceError> {
    check_key_path(path)?;
    match open(root, path, KEY_QUERY_VALUE.0)? {
        Some(key) => all_values(&key).map(Some),
        None => Ok(None),
    }
}

/// Sets the value `name` of an open key to `data`. **Writes the registry.**
fn set_value(key: &KeyGuard, name: &str, data: &RegData) -> Result<(), DeviceError> {
    let wide = wide_name(name);
    let (kind, bytes): (_, Vec<u8>) = match data {
        RegData::Text(text) => (REG_SZ, wide_name(text).iter().flat_map(|c| c.to_le_bytes()).collect()),
        RegData::Number(number) => (REG_DWORD, number.to_le_bytes().to_vec()),
        RegData::Other(_) => {
            return Err(DeviceError::Refused(format!("{name} is not of a type that is written")))
        }
    };
    // SAFETY: `key` is an open key owned by its guard; `wide` is a
    // NUL-terminated UTF-16 string that outlives the call; `bytes` is the
    // value's data (a NUL-terminated string as bytes, or four bytes),
    // passed with its exact length by the wrapper.
    let status = unsafe { RegSetValueExW(key.0, PCWSTR(wide.as_ptr()), None, kind, Some(&bytes)) };
    if status != ERROR_SUCCESS {
        return Err(DeviceError::Api { call: "RegSetValueExW", code: status.0 });
    }
    Ok(())
}

/// Writes the key `path` under `root` so that it holds exactly `values`: a
/// key that is there is deleted first (`RegDeleteKeyExW`, the one key and
/// never a tree), then the key is created new, with the access list it
/// inherits from its parent, and every value given is set; any other value
/// that is there by then is deleted. A key that has subkeys is refused with
/// a sentence and nothing is changed. **WRITES THE REGISTRY.** Called by
/// the command line's `service install` alone (step 10). A path that
/// [`check_key_path`] refuses, or values that [`check_values`] refuses, are
/// refused before any key is opened. A failure part way leaves what was
/// written so far, and the error names the call that failed. Safe to
/// repeat.
pub fn write_values(root: Root, path: &str, values: &[(&str, RegData)]) -> Result<(), DeviceError> {
    check_key_path(path)?;
    check_values(values)?;
    if let Some(existing) = open(root, path, KEY_QUERY_VALUE.0)? {
        let subkeys = subkey_count(&existing)?;
        drop(existing);
        if subkeys > 0 {
            return Err(DeviceError::Refused(format!(
                "the registry was not touched: the key {}\\{path} has {subkeys} subkey(s), which \
                 install never writes, so it is not deleted and written new",
                root.name()
            )));
        }
        delete_key(root, path)?;
    }
    let wide = wide_name(path);
    let mut key = HKEY::default();
    // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the
    // call; no class and no security attributes are passed (the key
    // inherits its parent's access list); `key` is writable; the
    // disposition is not asked for.
    let status = unsafe {
        RegCreateKeyExW(
            root.hkey(),
            PCWSTR(wide.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            REG_SAM_FLAGS(KEY_QUERY_VALUE.0 | KEY_SET_VALUE.0 | KEY_WOW64_64KEY.0),
            None,
            &mut key,
            None,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(DeviceError::Api { call: "RegCreateKeyExW", code: status.0 });
    }
    let key = KeyGuard(key);
    for (name, data) in values {
        set_value(&key, name, data)?;
    }
    // None kept: a value somebody wrote into the new key since goes too.
    let others: Vec<String> = all_values(&key)?
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| !values.iter().any(|(wanted, _)| wanted.eq_ignore_ascii_case(name)))
        .collect();
    for name in others {
        let wide = wide_name(&name);
        // SAFETY: `key` is an open key owned by its guard; `wide` is a
        // NUL-terminated UTF-16 string that outlives the call.
        let status = unsafe { RegDeleteValueW(key.0, PCWSTR(wide.as_ptr())) };
        if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
            return Err(DeviceError::Api { call: "RegDeleteValueW", code: status.0 });
        }
    }
    Ok(())
}

/// Deletes the value `name` of the key `path` under `root` and leaves the
/// rest of the key as it is. Returns whether it was there; a value or a key
/// that is not there is success. **WRITES THE REGISTRY.** A path that
/// [`check_key_path`] refuses, or an empty name (which is the key's default
/// value), is refused before any key is opened. Safe to repeat.
pub fn delete_value(root: Root, path: &str, name: &str) -> Result<bool, DeviceError> {
    check_key_path(path)?;
    check_values(&[(name, RegData::Number(0))])?;
    let Some(key) = open(root, path, KEY_SET_VALUE.0)? else { return Ok(false) };
    let wide = wide_name(name);
    // SAFETY: `key` is an open key owned by its guard; `wide` is a
    // NUL-terminated UTF-16 string that outlives the call.
    let status = unsafe { RegDeleteValueW(key.0, PCWSTR(wide.as_ptr())) };
    match status {
        ERROR_SUCCESS => Ok(true),
        ERROR_FILE_NOT_FOUND => Ok(false),
        _ => Err(DeviceError::Api { call: "RegDeleteValueW", code: status.0 }),
    }
}

/// Deletes the key `path` under `root` in the 64-bit view: one key, which
/// must have no subkeys (`RegDeleteKeyExW` never deletes a tree). Returns
/// whether a key was there; a key that is not there is success. **WRITES
/// THE REGISTRY.** Called by the command line's `service uninstall` alone.
/// A path that [`check_key_path`] refuses is refused before any key is
/// opened. Safe to repeat.
pub fn delete_key(root: Root, path: &str) -> Result<bool, DeviceError> {
    check_key_path(path)?;
    let wide = wide_name(path);
    // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the
    // call; the root is one of Windows' predefined keys.
    let status =
        unsafe { RegDeleteKeyExW(root.hkey(), PCWSTR(wide.as_ptr()), KEY_WOW64_64KEY.0, None) };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    if status != ERROR_SUCCESS {
        return Err(DeviceError::Api { call: "RegDeleteKeyExW", code: status.0 });
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> UninstallEntry {
        UninstallEntry {
            display_name: "GPUTuner".to_owned(),
            display_version: "1.2.3".to_owned(),
            publisher: "Fiztba".to_owned(),
            uninstall_string: r#""C:\Program Files\GPUTuner2\gputuner-remove.exe""#.to_owned(),
            install_location: r"C:\Program Files\GPUTuner2".to_owned(),
            display_icon: r"C:\Program Files\GPUTuner2\gputuner-window.exe".to_owned(),
            estimated_size_kib: 140_000,
        }
    }

    #[test]
    fn the_entry_has_the_nine_values_of_the_contract_in_order() {
        let names: Vec<&str> = entry().values().iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            [
                "DisplayName",
                "DisplayVersion",
                "Publisher",
                "UninstallString",
                "InstallLocation",
                "DisplayIcon",
                "EstimatedSize",
                "NoModify",
                "NoRepair"
            ]
        );
        let values = entry().values();
        assert_eq!(values[6].1, RegData::Number(140_000));
        assert_eq!(values[7].1, RegData::Number(1));
        assert_eq!(values[8].1, RegData::Number(1));
        assert!(check_values(&values).is_ok());
    }

    #[test]
    fn the_uninstall_key_is_named_after_the_app() {
        assert!(UNINSTALL_KEY_PATH.ends_with(&format!(r"\Uninstall\{}", crate::INSTALLED_APPS_KEY_NAME)));
        assert!(check_key_path(UNINSTALL_KEY_PATH).is_ok());
        assert_eq!(Root::LocalMachine.name(), "HKEY_LOCAL_MACHINE");
    }

    #[test]
    fn near_miss_key_paths_are_refused() {
        let long = "a".repeat(256);
        for bad in ["", r"\SOFTWARE", r"SOFTWARE\", r"SOFTWARE\\X", "SOFT\u{0}WARE", "A\nB", long.as_str()] {
            let refused = check_key_path(bad).unwrap_err();
            assert!(matches!(&refused, DeviceError::Refused(_)), "{bad:?}");
            assert!(refused.to_string().contains("was not touched"), "{refused}");
        }
        assert!(check_key_path(&"a".repeat(255)).is_ok());
    }

    #[test]
    fn values_that_cannot_be_written_are_refused() {
        let one = |name: &'static str, data: RegData| vec![(name, data)];
        for bad in [
            one("", RegData::Number(1)),
            one("A\0B", RegData::Number(1)),
            one("A", RegData::Text("x\0y".to_owned())),
            one("A", RegData::Other(3)),
            vec![("Name", RegData::Number(1)), ("NAME", RegData::Number(2))],
        ] {
            assert!(matches!(check_values(&bad), Err(DeviceError::Refused(_))), "{bad:?}");
        }
    }

    #[test]
    fn raw_data_is_read_as_its_type() {
        let text: Vec<u8> = wide_name("GPUTuner").iter().flat_map(|c| c.to_le_bytes()).collect();
        assert_eq!(data_of(REG_SZ.0, &text), RegData::Text("GPUTuner".to_owned()));
        assert_eq!(data_of(REG_DWORD.0, &5u32.to_le_bytes()), RegData::Number(5));
        assert_eq!(data_of(REG_DWORD.0, &[1, 2]), RegData::Other(REG_DWORD.0));
        // REG_EXPAND_SZ is another type, whatever it holds.
        assert_eq!(data_of(2, &text), RegData::Other(2));
    }

    #[test]
    fn a_key_that_is_not_there_reads_as_none() {
        let path = format!(r"Software\GPUTuner2-test-absent-{}", std::process::id());
        assert_eq!(read_values(Root::CurrentUser, &path).unwrap(), None);
        assert!(!delete_value(Root::CurrentUser, &path, "Value").unwrap());
    }

    #[test]
    fn a_value_without_a_name_is_not_deleted() {
        assert!(check_key_path(RUN_KEY_PATH).is_ok());
        for bad in ["", "A\0B"] {
            let refused = delete_value(Root::CurrentUser, RUN_KEY_PATH, bad).unwrap_err();
            assert!(matches!(refused, DeviceError::Refused(_)), "{bad:?}");
        }
    }

    #[test]
    fn a_key_of_windows_reads_with_its_text_values() {
        // Read-only: a key every Windows has.
        let values = read_values(Root::LocalMachine, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
            .unwrap()
            .expect("Windows' own key");
        let product = values.iter().find(|(name, _)| name == "ProductName").expect("ProductName");
        assert!(matches!(&product.1, RegData::Text(text) if text.contains("Windows")), "{product:?}");
    }

    /// Deletes the test's key when the test ends, whatever happened.
    struct TestKey(String);

    impl Drop for TestKey {
        fn drop(&mut self) {
            let _ = delete_key(Root::CurrentUser, &format!(r"{}\Sub", self.0));
            let _ = delete_key(Root::CurrentUser, &self.0);
        }
    }

    /// **WRITES THE REGISTRY**, under `HKEY_CURRENT_USER` only, in a key of
    /// its own named after this process. Ignored: run by hand, by the lead
    /// alone, with `--ignored real_registry_`.
    #[test]
    #[ignore = "writes the registry (HKEY_CURRENT_USER\\Software\\GPUTuner2-test-<pid>); run by hand"]
    fn real_registry_writes_reads_rewrites_and_deletes_a_key_of_the_current_user() {
        let key = TestKey(format!(r"Software\GPUTuner2-test-{}", std::process::id()));
        let path = key.0.as_str();
        assert_eq!(read_values(Root::CurrentUser, path).unwrap(), None);
        // A value install does not write is there first.
        write_values(Root::CurrentUser, path, &[("Extra", RegData::Text("left over".to_owned()))])
            .unwrap();
        let first = read_values(Root::CurrentUser, path).unwrap().unwrap();
        assert_eq!(first, [("Extra".to_owned(), RegData::Text("left over".to_owned()))]);
        // Rewritten: every value written and none kept.
        let values = entry().values();
        write_values(Root::CurrentUser, path, &values).unwrap();
        let mut read = read_values(Root::CurrentUser, path).unwrap().unwrap();
        read.sort_by(|a, b| a.0.cmp(&b.0));
        let mut expected: Vec<(String, RegData)> =
            values.iter().map(|(name, data)| ((*name).to_owned(), data.clone())).collect();
        expected.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(read, expected);
        // One value taken away, and put back with the others.
        assert!(delete_value(Root::CurrentUser, path, "noREPAIR").unwrap());
        assert!(!delete_value(Root::CurrentUser, path, "NoRepair").unwrap());
        let left = read_values(Root::CurrentUser, path).unwrap().unwrap();
        assert_eq!(left.len(), expected.len() - 1);
        write_values(Root::CurrentUser, path, &values).unwrap();
        assert!(!read.iter().any(|(name, _)| name == "Extra"), "{read:?}");
        // A key with a subkey is refused and left as it was.
        let sub = format!(r"{path}\Sub");
        write_values(Root::CurrentUser, &sub, &[("Inner", RegData::Number(7))]).unwrap();
        let refused = write_values(Root::CurrentUser, path, &[("Other", RegData::Number(1))]).unwrap_err();
        assert!(matches!(&refused, DeviceError::Refused(text) if text.contains("subkey")), "{refused}");
        let mut again = read_values(Root::CurrentUser, path).unwrap().unwrap();
        again.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(again, expected);
        assert_eq!(
            read_values(Root::CurrentUser, &sub).unwrap(),
            Some(vec![("Inner".to_owned(), RegData::Number(7))])
        );
        assert!(delete_key(Root::CurrentUser, &sub).unwrap());
        // Deleted, and a second deletion finds nothing.
        assert!(delete_key(Root::CurrentUser, path).unwrap());
        assert_eq!(read_values(Root::CurrentUser, path).unwrap(), None);
        assert!(!delete_key(Root::CurrentUser, path).unwrap());
    }
}
