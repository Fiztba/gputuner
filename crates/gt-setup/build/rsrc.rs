//! The contents of a `.rsrc` section: the resource directory tree and the
//! resources' data, with the offsets of the fields to relocate.
//!
//! Written from Microsoft Learn's "PE Format", "The .rsrc Section"
//! (<https://learn.microsoft.com/en-us/windows/win32/debug/pe-format#the-rsrc-section>):
//! - three levels of directory tables: type, then name, then language;
//! - a Resource Directory Table is 16 bytes: characteristics, time stamp,
//!   major and minor version (all 0 here), the number of name entries, the
//!   number of id entries; its entries follow it at once, name entries
//!   first, each kind in ascending order;
//! - a Resource Directory Entry is 8 bytes: the integer id (or, with the
//!   high bit set, the offset of a Resource Directory String, which this
//!   writer never needs: every resource here has an id), then an offset
//!   from the start of the section: with the high bit set, of the next
//!   level's table; without it, of a Resource Data Entry;
//! - a Resource Data Entry is 16 bytes: the RVA of the data, its size, a
//!   code page, and a reserved 0. In an object file the RVA is not known;
//!   the field holds the data's offset in the section and is relocated with
//!   `IMAGE_REL_AMD64_ADDR32NB` (see `coff.rs`);
//! - the order in the section: the tables with their entries, the strings,
//!   the data entries, the data. Each piece of data is put on an 8-byte
//!   boundary.
//!
//! Resource types (Microsoft Learn, "Resource Types"):
//! <https://learn.microsoft.com/en-us/windows/win32/menurc/resource-types>

/// `RT_ICON`.
pub const RT_ICON: u32 = 3;
/// `RT_GROUP_ICON`.
pub const RT_GROUP_ICON: u32 = 14;
/// `RT_VERSION`.
pub const RT_VERSION: u32 = 16;
/// `RT_MANIFEST`.
pub const RT_MANIFEST: u32 = 24;

/// The high bit of a directory entry's offset: the offset is a table's.
pub const SUBDIRECTORY: u32 = 0x8000_0000;

pub const TABLE_SIZE: usize = 16;
pub const ENTRY_SIZE: usize = 8;
pub const DATA_ENTRY_SIZE: usize = 16;

/// One resource: its type, its id, its language and its bytes.
#[derive(Clone, Debug)]
pub struct Resource {
    pub kind: u32,
    pub id: u32,
    pub language: u32,
    pub data: Vec<u8>,
}

/// The section's bytes, and the offset in them of every data entry's RVA
/// field (one per resource), to relocate.
pub struct Section {
    pub bytes: Vec<u8>,
    pub relocations: Vec<u32>,
}

/// Builds the section. Two resources with the same type, id and language
/// are refused, as are ids with the high bit set (they would read as
/// string offsets).
pub fn section(resources: &[Resource]) -> Result<Section, String> {
    let mut sorted: Vec<&Resource> = resources.iter().collect();
    sorted.sort_by_key(|r| (r.kind, r.id, r.language));
    for pair in sorted.windows(2) {
        if (pair[0].kind, pair[0].id, pair[0].language) == (pair[1].kind, pair[1].id, pair[1].language) {
            return Err(format!(
                "two resources of type {}, id {}, language {:#06x}",
                pair[0].kind, pair[0].id, pair[0].language
            ));
        }
    }
    for r in &sorted {
        if r.kind & SUBDIRECTORY != 0 || r.id & SUBDIRECTORY != 0 || r.language & SUBDIRECTORY != 0 {
            return Err(format!("the id {} / {} / {} does not fit in 31 bits", r.kind, r.id, r.language));
        }
    }

    // The tree, as nested lists in ascending order.
    let mut types: Vec<(u32, Vec<(u32, Vec<(u32, usize)>)>)> = Vec::new();
    for (index, r) in sorted.iter().enumerate() {
        if types.last().map(|t| t.0) != Some(r.kind) {
            types.push((r.kind, Vec::new()));
        }
        let names = &mut types.last_mut().unwrap().1;
        if names.last().map(|n| n.0) != Some(r.id) {
            names.push((r.id, Vec::new()));
        }
        names.last_mut().unwrap().1.push((r.language, index));
    }

    // Where each table goes: the root, the type tables, then the name
    // tables, each followed by its entries.
    let table_len = |entries: usize| TABLE_SIZE + ENTRY_SIZE * entries;
    let mut at = table_len(types.len());
    let mut type_tables = Vec::new();
    for (_, names) in &types {
        type_tables.push(at);
        at += table_len(names.len());
    }
    let mut name_tables = Vec::new();
    for (_, names) in &types {
        let mut these = Vec::new();
        for (_, languages) in names {
            these.push(at);
            at += table_len(languages.len());
        }
        name_tables.push(these);
    }
    let data_entries_at = at;
    let mut data_at = data_entries_at + DATA_ENTRY_SIZE * sorted.len();
    let mut data_offsets = Vec::new();
    for r in &sorted {
        data_at = data_at.next_multiple_of(8);
        data_offsets.push(data_at);
        data_at += r.data.len();
    }
    let total = data_at;
    if u32::try_from(total).is_err() {
        return Err("the resources are larger than 4 GiB".to_string());
    }

    let mut bytes = Vec::with_capacity(total);
    let table = |bytes: &mut Vec<u8>, ids: usize| {
        bytes.extend_from_slice(&[0u8; 12]);
        bytes.extend_from_slice(&0u16.to_le_bytes()); // NumberOfNameEntries
        bytes.extend_from_slice(&(ids as u16).to_le_bytes()); // NumberOfIdEntries
    };
    let entry = |bytes: &mut Vec<u8>, id: u32, offset: usize| {
        bytes.extend_from_slice(&id.to_le_bytes());
        bytes.extend_from_slice(&(offset as u32).to_le_bytes());
    };
    if types.len() > usize::from(u16::MAX) {
        return Err("too many resource types".to_string());
    }
    table(&mut bytes, types.len());
    for ((kind, _), &offset) in types.iter().zip(&type_tables) {
        entry(&mut bytes, *kind, offset | SUBDIRECTORY as usize);
    }
    for ((_, names), tables) in types.iter().zip(&name_tables) {
        if names.len() > usize::from(u16::MAX) {
            return Err("too many resources of one type".to_string());
        }
        table(&mut bytes, names.len());
        for ((id, _), &offset) in names.iter().zip(tables) {
            entry(&mut bytes, *id, offset | SUBDIRECTORY as usize);
        }
    }
    for (_, names) in &types {
        for (_, languages) in names {
            table(&mut bytes, languages.len());
            for &(language, index) in languages {
                entry(&mut bytes, language, data_entries_at + DATA_ENTRY_SIZE * index);
            }
        }
    }
    debug_assert_eq!(bytes.len(), data_entries_at);
    let mut relocations = Vec::new();
    for (r, &offset) in sorted.iter().zip(&data_offsets) {
        relocations.push(bytes.len() as u32);
        bytes.extend_from_slice(&(offset as u32).to_le_bytes()); // DataRVA, relocated
        bytes.extend_from_slice(&(r.data.len() as u32).to_le_bytes()); // Size
        bytes.extend_from_slice(&0u32.to_le_bytes()); // Codepage
        bytes.extend_from_slice(&0u32.to_le_bytes()); // Reserved
    }
    for (r, &offset) in sorted.iter().zip(&data_offsets) {
        bytes.resize(offset, 0);
        bytes.extend_from_slice(&r.data);
    }
    Ok(Section { bytes, relocations })
}
