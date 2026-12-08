//! Readers shared by `tests/image.rs` and `tests/resources.rs`, written
//! apart from the writer in `build/` from the same Microsoft Learn pages
//! ("PE Format", "The .rsrc Section"; "VS_VERSIONINFO", "StringFileInfo",
//! "StringTable", "String", "VarFileInfo", "Var"; "Icons"), so that a
//! misreading in one is not repeated in the other.

pub fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

pub fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

pub const RT_ICON: u32 = 3;
pub const RT_GROUP_ICON: u32 = 14;
pub const RT_VERSION: u32 = 16;
pub const RT_MANIFEST: u32 = 24;

/// One leaf of a resource directory tree.
#[derive(Clone, Debug)]
pub struct Leaf {
    pub kind: u32,
    pub id: u32,
    pub language: u32,
    /// The offset of its data entry in the section.
    pub data_entry: usize,
    /// The data entry's first field: an RVA in an image, the data's offset
    /// in the section in an object (before relocation).
    pub data_field: u32,
    pub size: u32,
    pub code_page: u32,
}

/// Every directory table met, (offset, entry count), for checks of layout.
pub struct Tree {
    pub leaves: Vec<Leaf>,
    pub tables: Vec<(usize, usize)>,
}

/// Walks the three levels of a resource directory in `section` (the
/// section's bytes from its start). Panics on what the format does not
/// allow: a name entry (none is written here), ids out of order, a leaf
/// above the language level or a table below it.
pub fn tree(section: &[u8]) -> Tree {
    let mut tree = Tree { leaves: Vec::new(), tables: Vec::new() };
    let entries = |tree: &mut Tree, at: usize| -> Vec<(u32, u32)> {
        assert!(at + 16 <= section.len(), "a table at {at:#x} is outside the section");
        let names = usize::from(u16_at(section, at + 12));
        let ids = usize::from(u16_at(section, at + 14));
        assert_eq!(names, 0, "a name entry in the table at {at:#x}");
        tree.tables.push((at, ids));
        let list: Vec<(u32, u32)> =
            (0..ids).map(|i| (u32_at(section, at + 16 + 8 * i), u32_at(section, at + 20 + 8 * i))).collect();
        for pair in list.windows(2) {
            assert!(pair[0].0 < pair[1].0, "ids out of order in the table at {at:#x}");
        }
        list
    };
    for (kind, types) in entries(&mut tree, 0) {
        assert!(types & 0x8000_0000 != 0, "type {kind} points at data, not at a table");
        for (id, names) in entries(&mut tree, (types & 0x7fff_ffff) as usize) {
            assert!(names & 0x8000_0000 != 0, "type {kind} id {id} has no language level");
            for (language, data) in entries(&mut tree, (names & 0x7fff_ffff) as usize) {
                assert!(data & 0x8000_0000 == 0, "a fourth level under type {kind} id {id}");
                let at = data as usize;
                assert!(at + 16 <= section.len());
                tree.leaves.push(Leaf {
                    kind,
                    id,
                    language,
                    data_entry: at,
                    data_field: u32_at(section, at),
                    size: u32_at(section, at + 4),
                    code_page: u32_at(section, at + 8),
                });
            }
        }
    }
    tree
}

/// A version resource read back.
#[derive(Debug)]
pub struct VersionInfo {
    /// The 13 DWORDs of `VS_FIXEDFILEINFO`.
    pub fixed: Vec<u32>,
    /// The string tables: (key, [(name, value)]).
    pub string_tables: Vec<(String, Vec<(String, String)>)>,
    /// The values of `VarFileInfo\Translation`.
    pub translations: Vec<u32>,
}

/// One block's header, key and where its value and children start.
struct Block {
    /// Where its value and children end: its start plus `wLength`.
    end: usize,
    length: usize,
    value_length: usize,
    kind: u16,
    key: String,
    /// Where the value starts (after the key and padding).
    value: usize,
}

fn block(bytes: &[u8], at: usize) -> Block {
    assert_eq!(at % 4, 0, "a version block at {at:#x} is not on a 32-bit boundary");
    let length = usize::from(u16_at(bytes, at));
    let value_length = usize::from(u16_at(bytes, at + 2));
    let kind = u16_at(bytes, at + 4);
    assert!(length >= 6 && at + length <= bytes.len(), "a version block at {at:#x} of {length} bytes overruns");
    let mut units = Vec::new();
    let mut p = at + 6;
    loop {
        let unit = u16_at(bytes, p);
        p += 2;
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    let value = p.next_multiple_of(4);
    Block { end: at + length, length, value_length, kind, key: String::from_utf16(&units).unwrap(), value }
}

/// The children of a block, from `start` to its end.
fn children(bytes: &[u8], start: usize, end: usize) -> Vec<Block> {
    let mut out = Vec::new();
    let mut at = start.next_multiple_of(4);
    while at < end {
        let child = block(bytes, at);
        assert!(child.end <= end, "child {:?} overruns its parent", child.key);
        at = child.end.next_multiple_of(4);
        out.push(child);
    }
    out
}

fn text(bytes: &[u8], at: usize, words: usize) -> String {
    let units: Vec<u16> = (0..words).map(|i| u16_at(bytes, at + 2 * i)).collect();
    assert_eq!(units.last(), Some(&0), "a string value without its NUL");
    String::from_utf16(&units[..units.len() - 1]).unwrap()
}

/// Reads a `VS_VERSIONINFO`. Panics when its structure is not as the
/// reference describes.
pub fn version(bytes: &[u8]) -> VersionInfo {
    let root = block(bytes, 0);
    assert_eq!(root.key, "VS_VERSION_INFO");
    assert_eq!(root.kind, 0);
    assert_eq!(root.length, bytes.len(), "wLength of VS_VERSION_INFO is not the resource's size");
    assert_eq!(root.value_length, 52);
    let fixed: Vec<u32> = (0..13).map(|i| u32_at(bytes, root.value + 4 * i)).collect();
    let mut info = VersionInfo { fixed, string_tables: Vec::new(), translations: Vec::new() };
    for child in children(bytes, root.value + 52, root.end) {
        match child.key.as_str() {
            "StringFileInfo" => {
                assert_eq!((child.kind, child.value_length), (1, 0));
                for table in children(bytes, child.value, child.end) {
                    assert_eq!((table.kind, table.value_length), (1, 0));
                    let mut strings = Vec::new();
                    for string in children(bytes, table.value, table.end) {
                        assert_eq!(string.kind, 1, "{}", string.key);
                        assert_eq!(
                            string.value + 2 * string.value_length,
                            string.end,
                            "{}: wLength and wValueLength disagree",
                            string.key
                        );
                        strings.push((string.key.clone(), text(bytes, string.value, string.value_length)));
                    }
                    info.string_tables.push((table.key.clone(), strings));
                }
            }
            "VarFileInfo" => {
                assert_eq!((child.kind, child.value_length), (1, 0));
                for var in children(bytes, child.value, child.end) {
                    assert_eq!(var.key, "Translation");
                    assert_eq!(var.kind, 0);
                    assert_eq!(var.value_length % 4, 0);
                    for i in 0..var.value_length / 4 {
                        info.translations.push(u32_at(bytes, var.value + 4 * i));
                    }
                }
            }
            other => panic!("an unknown child of VS_VERSION_INFO: {other:?}"),
        }
    }
    info
}

/// The entries of a `GRPICONDIR`: (the 12 bytes shared with
/// `ICONDIRENTRY`, the `RT_ICON` id).
pub fn icon_group(bytes: &[u8]) -> Vec<([u8; 12], u16)> {
    assert_eq!(u16_at(bytes, 0), 0, "GRPICONDIR reserved");
    assert_eq!(u16_at(bytes, 2), 1, "GRPICONDIR type");
    let count = usize::from(u16_at(bytes, 4));
    assert_eq!(bytes.len(), 6 + 14 * count, "GRPICONDIR size");
    (0..count)
        .map(|i| {
            let at = 6 + 14 * i;
            let mut entry = [0u8; 12];
            entry.copy_from_slice(&bytes[at..at + 12]);
            (entry, u16_at(bytes, at + 12))
        })
        .collect()
}

/// The entries of an icon file's own `ICONDIR`: (the first 12 bytes of
/// each `ICONDIRENTRY`, the image's bytes).
pub fn icon_file(bytes: &[u8]) -> Vec<([u8; 12], Vec<u8>)> {
    assert_eq!(u16_at(bytes, 0), 0);
    assert_eq!(u16_at(bytes, 2), 1);
    let count = usize::from(u16_at(bytes, 4));
    (0..count)
        .map(|i| {
            let at = 6 + 16 * i;
            let mut entry = [0u8; 12];
            entry.copy_from_slice(&bytes[at..at + 12]);
            let size = u32_at(bytes, at + 8) as usize;
            let offset = u32_at(bytes, at + 12) as usize;
            (entry, bytes[offset..offset + size].to_vec())
        })
        .collect()
}

/// The pixel width an icon directory entry gives (0 is 256).
pub fn icon_width(entry: &[u8; 12]) -> u32 {
    if entry[0] == 0 {
        256
    } else {
        u32::from(entry[0])
    }
}
