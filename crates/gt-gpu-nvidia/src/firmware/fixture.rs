//! Firmware image files assembled in memory for tests. No test needs a real
//! firmware file, and no byte here comes from one.
//!
//! The signatures and offsets written here are the format's facts as
//! literal numbers, and deliberately not the walk's constants: a constant
//! of the walk that is wrong then fails a test instead of agreeing with
//! itself.

use crate::nvapi::power::fixture::{put_u32, Policy, LAPTOP_POLICIES};

/// Where the builder puts the PCI data structure of the PC-compatible image.
pub(crate) const PC_STRUCTURE_AT: usize = 0x40;
/// Where it puts the BIOS data, in the PC-compatible image.
pub(crate) const BIOS_DATA_AT: u16 = 0x300;
/// Where it puts the performance table pointers, in the PC-compatible image.
pub(crate) const PERFORMANCE_DATA_AT: u16 = 0x400;
/// What the bytes of a table are before its head and rows are written.
pub(crate) const TABLE_FILLER: u8 = 0xEE;

/// Writes a little-endian `u16` at `offset`.
pub(crate) fn put_u16(buf: &mut [u8], offset: usize, value: u16) {
    buf[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

/// One token as a test wants the information table to list it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TokenSpec {
    pub id: u8,
    pub data_version: u8,
    pub data_size: u16,
    pub data_pointer: u16,
}

/// The BIOS data token as the builder's data fits it.
pub(crate) const BIOS_TOKEN: TokenSpec =
    TokenSpec { id: 0x42, data_version: 2, data_size: 0x20, data_pointer: BIOS_DATA_AT };
/// The performance token as the builder's data fits it.
pub(crate) const PERFORMANCE_TOKEN: TokenSpec =
    TokenSpec { id: 0x50, data_version: 2, data_size: 0xA0, data_pointer: PERFORMANCE_DATA_AT };
/// A token the walk has no use for.
pub(crate) const OTHER_TOKEN: TokenSpec =
    TokenSpec { id: 0x32, data_version: 1, data_size: 4, data_pointer: 0x200 };

/// Where a test wants the Power Policy Table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TablePlace {
    /// Inside the PC-compatible image, at this offset of it.
    Inside(usize),
    /// Past every image: this many bytes after the end of the last one.
    Past(usize),
}

/// The Power Policy Table as a test wants the file to hold it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TableSpec {
    pub place: TablePlace,
    /// Its first four bytes: version, header size, entry size, entry count.
    pub head: [u8; 4],
    /// Where the minimum goes inside an entry.
    pub position: usize,
    /// The entries that get values: index, minimum, default, maximum.
    pub rows: Vec<(u8, u32, u32, u32)>,
}

/// The parts a firmware image file is assembled from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Parts {
    /// Blocks of 512 bytes before the first image.
    pub blocks_before: usize,
    pub vendor_id: u16,
    pub device_id: u16,
    /// Length of the PC-compatible image in bytes, a multiple of 512.
    pub pc_bytes: usize,
    /// Length of a UEFI image directly after it, when there is to be one.
    pub uefi_bytes: Option<usize>,
    /// Where the information table's header goes in the PC-compatible image.
    pub header_at: usize,
    /// The version and the OEM version byte of the BIOS data.
    pub version: (u32, u8),
    pub tokens: Vec<TokenSpec>,
    pub table: TableSpec,
}

/// A file the builder assembled, and where it put things.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Built {
    pub bytes: Vec<u8>,
    /// Where the PC-compatible image starts in the file.
    pub pc_start: usize,
    /// The Power Policy Table pointer as the performance token holds it.
    pub stored_pointer: u32,
    /// Where the table starts, counted from the start of the PC-compatible
    /// image: the pointer after it is moved.
    pub table_offset: u32,
}

impl Built {
    /// The file's bytes from the start of the PC-compatible image.
    pub fn image(&self) -> &[u8] {
        &self.bytes[self.pc_start..]
    }

    /// Where in the file the PC-compatible image's byte `offset` is.
    pub fn at(&self, offset: usize) -> usize {
        self.pc_start + offset
    }
}

/// Writes a PCI data structure at `at`.
fn put_structure(buf: &mut [u8], at: usize, ids: (u16, u16), bytes: usize, code_type: u8, last: bool) {
    buf[at..at + 4].copy_from_slice(b"PCIR");
    put_u16(buf, at + 0x04, ids.0);
    put_u16(buf, at + 0x06, ids.1);
    put_u16(buf, at + 0x10, (bytes / 512) as u16);
    buf[at + 0x14] = code_type;
    buf[at + 0x15] = if last { 0x80 } else { 0x00 };
}

/// Writes the start of an image at `at`: the signature, the pointer to its
/// PCI data structure, and that structure `structure_at` bytes in.
pub(crate) fn put_image(
    buf: &mut [u8],
    at: usize,
    structure_at: usize,
    ids: (u16, u16),
    bytes: usize,
    code_type: u8,
    last: bool,
) {
    buf[at] = 0x55;
    buf[at + 1] = 0xAA;
    put_u16(buf, at + 0x18, structure_at as u16);
    put_structure(buf, at + structure_at, ids, bytes, code_type, last);
}

/// Writes an information table header for `count` tokens at `at`, with a
/// checksum that holds.
pub(crate) fn put_header(buf: &mut [u8], at: usize, count: u8) {
    buf[at..at + 6].copy_from_slice(&[0xFF, 0xB8, b'B', b'I', b'T', 0x00]);
    put_u16(buf, at + 6, 0x0100);
    buf[at + 8] = 12;
    buf[at + 9] = 6;
    buf[at + 10] = count;
    let sum = buf[at..at + 11].iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
    buf[at + 11] = 0u8.wrapping_sub(sum);
}

impl Parts {
    /// A small file: one PC-compatible image of 0x2000 bytes at the start
    /// of the file, with the table inside it. Four entries of 16 bytes
    /// behind a header of 8, the minimum 3 bytes into an entry, and values
    /// for the entries 0, 1 and 3.
    pub fn small() -> Self {
        Self {
            blocks_before: 0,
            vendor_id: 0x10DE,
            device_id: 0x1234,
            pc_bytes: 0x2000,
            uefi_bytes: None,
            header_at: 0x1B0,
            version: (0x1122_3344, 0x5A),
            tokens: vec![OTHER_TOKEN, BIOS_TOKEN, PERFORMANCE_TOKEN],
            table: TableSpec {
                place: TablePlace::Inside(0x1000),
                head: [0x10, 8, 16, 4],
                position: 3,
                rows: vec![(0, 5_000, 150_000, 175_000), (1, 1, 2_000, 3_000), (3, 100, 12_434, 12_434)],
            },
        }
    }

    /// The small file with a UEFI image of 0x1000 bytes after the
    /// PC-compatible image and the table 0x123 bytes past it.
    pub fn with_uefi() -> Self {
        let mut parts = Self::small();
        parts.uefi_bytes = Some(0x1000);
        parts.table.place = TablePlace::Past(0x123);
        parts
    }

    /// A geometry like the development laptop's, with made-up contents: a
    /// PC-compatible image of 0xFE00 bytes, a UEFI image of 0x15000 bytes,
    /// a pointer of 0x82227 that becomes 0x97227, a 52-byte header and 20
    /// entries of 91 bytes with the minimum 2 bytes in. The rows are the
    /// policies of slice 1's fixture, and one more at index 10 that the
    /// driver does not report.
    pub fn laptop() -> Self {
        let row = |policy: &Policy| (policy.index as u8, policy.range.0, policy.range.1, policy.range.2);
        let mut rows: Vec<(u8, u32, u32, u32)> = LAPTOP_POLICIES.iter().map(row).collect();
        rows.push((10, 1_000, 33_000, 44_000));
        Self {
            pc_bytes: 0xFE00,
            uefi_bytes: Some(0x1_5000),
            version: (0x9503_4000, 0x12),
            table: TableSpec {
                // 0x97227 less the two images.
                place: TablePlace::Past(0x97227 - 0xFE00 - 0x1_5000),
                // The version byte is made up: the walk does not read it.
                head: [0x21, 52, 91, 20],
                position: 2,
                rows,
            },
            ..Self::small()
        }
    }

    /// The version text the file carries.
    pub fn version_text(&self) -> String {
        let [a, b, c, d] = self.version.0.to_be_bytes();
        format!("{a:02X}.{b:02X}.{c:02X}.{d:02X}.{:02X}", self.version.1)
    }

    /// Assembles the file.
    pub fn build(&self) -> Built {
        let pc_start = self.blocks_before * 512;
        let uefi_bytes = self.uefi_bytes.unwrap_or(0);
        let (stored, moved) = match self.table.place {
            TablePlace::Inside(at) => (at, at),
            TablePlace::Past(gap) => (self.pc_bytes + gap, self.pc_bytes + uefi_bytes + gap),
        };
        let [_, header, entry, count] = self.table.head;
        let table_bytes = (usize::from(header) + usize::from(entry) * usize::from(count)).max(4);
        let len = (pc_start + self.pc_bytes + uefi_bytes).max(pc_start + moved + table_bytes);
        let mut bytes = vec![0u8; len];
        bytes[..pc_start].fill(0x11);

        let ids = (self.vendor_id, self.device_id);
        let image = &mut bytes[pc_start..];
        put_image(image, 0, PC_STRUCTURE_AT, ids, self.pc_bytes, 0, self.uefi_bytes.is_none());
        if self.uefi_bytes.is_some() {
            put_image(image, self.pc_bytes, 0x1C, ids, uefi_bytes, 3, true);
        }

        put_header(image, self.header_at, self.tokens.len() as u8);
        for (place, token) in self.tokens.iter().enumerate() {
            let at = self.header_at + 12 + place * 6;
            image[at] = token.id;
            image[at + 1] = token.data_version;
            put_u16(image, at + 2, token.data_size);
            put_u16(image, at + 4, token.data_pointer);
        }
        put_u32(image, usize::from(BIOS_DATA_AT), self.version.0);
        image[usize::from(BIOS_DATA_AT) + 4] = self.version.1;
        put_u32(image, usize::from(PERFORMANCE_DATA_AT) + 0x2C, stored as u32);

        image[moved..moved + table_bytes].fill(TABLE_FILLER);
        image[moved..moved + 4].copy_from_slice(&self.table.head);
        let first_entry = moved + usize::from(header);
        for &(index, min, default, max) in &self.table.rows {
            let at = first_entry + usize::from(index) * usize::from(entry) + self.table.position;
            put_u32(image, at, min);
            put_u32(image, at + 4, default);
            put_u32(image, at + 8, max);
        }
        Built { bytes, pc_start, stored_pointer: stored as u32, table_offset: moved as u32 }
    }
}
