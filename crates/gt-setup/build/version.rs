//! The version resource (`RT_VERSION`): a `VS_VERSIONINFO` block.
//!
//! Written from Microsoft Learn's resource reference:
//! - "VS_VERSIONINFO structure"
//!   (<https://learn.microsoft.com/en-us/windows/win32/menurc/vs-versioninfo>):
//!   `wLength`, `wValueLength`, `wType`, the key `VS_VERSION_INFO` in
//!   UTF-16 with its NUL, padding to a 32-bit boundary, the
//!   `VS_FIXEDFILEINFO`, padding, then the children;
//! - "VS_FIXEDFILEINFO structure"
//!   (<https://learn.microsoft.com/en-us/windows/win32/api/verrsrc/ns-verrsrc-vs_fixedfileinfo>):
//!   13 DWORDs, signature 0xFEEF04BD, structure version 0x00010000;
//! - "StringFileInfo", "StringTable", "String": `wType` 1 (text), the
//!   string table's key the language and code page as eight hex digits,
//!   each string's `wValueLength` in words, its NUL counted;
//! - "VarFileInfo", "Var": the key `Translation`, `wType` 0 (binary), the
//!   value one DWORD: the language in the low word, the code page in the
//!   high word.
//!
//! Every block starts on a 32-bit boundary from the start of the resource;
//! a block's `wLength` counts its header, key, padding, value and children,
//! and not the padding after it.

/// The language of the strings: U.S. English.
pub const LANGUAGE: u16 = 0x0409;
/// Their code page: Unicode (UTF-16), 1200.
pub const CODE_PAGE: u16 = 1200;

/// `VS_FIXEDFILEINFO` constants.
pub const SIGNATURE: u32 = 0xFEEF_04BD;
pub const STRUC_VERSION: u32 = 0x0001_0000;
/// `VS_FFI_FILEFLAGSMASK`.
pub const FILE_FLAGS_MASK: u32 = 0x3F;
/// `VOS_NT_WINDOWS32`.
pub const FILE_OS: u32 = 0x0004_0004;
/// `VFT_APP`.
pub const FILE_TYPE_APP: u32 = 1;

/// What one program's version resource says.
pub struct Version<'a> {
    /// The four parts of FILEVERSION and PRODUCTVERSION.
    pub numbers: [u16; 4],
    /// The (key, value) pairs of the string table, in order.
    pub strings: Vec<(&'a str, String)>,
}

/// The four numbers of a Cargo version: "0.1.0" is 0.1.0.0. A pre-release
/// or build suffix ("-beta.1", "+abc") is left out of the numbers.
pub fn numbers(cargo_version: &str) -> Result<[u16; 4], String> {
    let core = cargo_version.split(['-', '+']).next().unwrap_or_default();
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3 {
        return Err(format!("the version {cargo_version:?} is not major.minor.patch"));
    }
    let mut out = [0u16; 4];
    for (slot, part) in out.iter_mut().zip(&parts) {
        *slot = part
            .parse()
            .map_err(|_| format!("the version {cargo_version:?} has a part that is not a number up to 65535"))?;
    }
    Ok(out)
}

fn utf16z(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

fn pad4(bytes: &mut Vec<u8>) {
    while bytes.len() % 4 != 0 {
        bytes.push(0);
    }
}

/// One block: header, key, padding, value, then each child on a 32-bit
/// boundary. `value_length` is the header's `wValueLength` (in words for
/// text, in bytes for binary). Blocks are built on their own, starting at
/// offset 0, and are always placed on a 32-bit boundary, so the padding
/// inside them is the same as in the whole.
fn block(key: &str, kind: u16, value_length: u16, value: &[u8], children: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    let mut bytes = vec![0u8; 6];
    bytes.extend_from_slice(&utf16z(key));
    pad4(&mut bytes);
    bytes.extend_from_slice(value);
    for child in children {
        pad4(&mut bytes);
        bytes.extend_from_slice(child);
    }
    let length = u16::try_from(bytes.len()).map_err(|_| format!("the version block {key:?} is longer than 65535 bytes"))?;
    bytes[0..2].copy_from_slice(&length.to_le_bytes());
    bytes[2..4].copy_from_slice(&value_length.to_le_bytes());
    bytes[4..6].copy_from_slice(&kind.to_le_bytes());
    Ok(bytes)
}

/// The `VS_FIXEDFILEINFO`, 52 bytes.
pub fn fixed_file_info(numbers: [u16; 4]) -> Vec<u8> {
    let ms = u32::from(numbers[0]) << 16 | u32::from(numbers[1]);
    let ls = u32::from(numbers[2]) << 16 | u32::from(numbers[3]);
    [
        SIGNATURE,
        STRUC_VERSION,
        ms, // dwFileVersionMS
        ls, // dwFileVersionLS
        ms, // dwProductVersionMS
        ls, // dwProductVersionLS
        FILE_FLAGS_MASK,
        0, // dwFileFlags
        FILE_OS,
        FILE_TYPE_APP,
        0, // dwFileSubtype
        0, // dwFileDateMS
        0, // dwFileDateLS
    ]
    .iter()
    .flat_map(|v| v.to_le_bytes())
    .collect()
}

/// The whole `VS_VERSIONINFO`.
pub fn resource(version: &Version) -> Result<Vec<u8>, String> {
    let mut strings = Vec::new();
    for (key, value) in &version.strings {
        let text = utf16z(value);
        let words = u16::try_from(text.len() / 2).map_err(|_| format!("the string {key:?} is too long"))?;
        strings.push(block(key, 1, words, &text, &[])?);
    }
    let table_key = format!("{LANGUAGE:04X}{CODE_PAGE:04X}");
    let table = block(&table_key, 1, 0, &[], &strings)?;
    let string_file_info = block("StringFileInfo", 1, 0, &[], &[table])?;
    let translation = (u32::from(CODE_PAGE) << 16 | u32::from(LANGUAGE)).to_le_bytes();
    let var = block("Translation", 0, 4, &translation, &[])?;
    let var_file_info = block("VarFileInfo", 1, 0, &[], &[var])?;
    let fixed = fixed_file_info(version.numbers);
    block("VS_VERSION_INFO", 0, fixed.len() as u16, &fixed, &[string_file_info, var_file_info])
}
