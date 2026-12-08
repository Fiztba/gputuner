//! A COFF object file for x64 holding one section, `.rsrc`, and the
//! relocations that turn each resource data entry's offset into an RVA.
//!
//! Written from Microsoft Learn's "PE Format"
//! (<https://learn.microsoft.com/en-us/windows/win32/debug/pe-format>):
//! - "COFF File Header (Object and Image)": 20 bytes, the machine
//!   `IMAGE_FILE_MACHINE_AMD64` (0x8664), the number of sections, a time
//!   stamp, the file pointer to the symbol table and the number of its
//!   records, the size of the optional header (0 in an object) and the
//!   characteristics (none are needed here);
//! - "Section Table (Section Headers)": 40 bytes, the name padded with NULs
//!   to 8 bytes, the virtual size and address (0 in an object), the size of
//!   and file pointer to the raw data, the file pointer to the relocations
//!   and their number, the line numbers (none), and the characteristics:
//!   `IMAGE_SCN_CNT_INITIALIZED_DATA` and `IMAGE_SCN_MEM_READ`, as the table
//!   of "Special Sections" gives for `.rsrc`, and `IMAGE_SCN_ALIGN_4BYTES`;
//! - "COFF Relocations (Object Only)": 10 bytes, the offset in the section
//!   of the field, the index of the symbol, the type; the type is
//!   `IMAGE_REL_AMD64_ADDR32NB` (0x0003), "the 32-bit address without an
//!   image base (RVA)": the linker adds the RVA of the symbol (here the
//!   section's own) to the value in the field, which holds the offset of
//!   the data in the section;
//! - "COFF Symbol Table": 18-byte records; one symbol named `.rsrc`, value
//!   0, section number 1, type 0, storage class `IMAGE_SYM_CLASS_STATIC`
//!   (3), with one auxiliary record of "Auxiliary Format 5: Section
//!   Definitions" (length, number of relocations, number of line numbers,
//!   checksum, number, selection);
//! - "COFF String Table": its 4-byte size, which counts itself; empty here.
//!
//! The layout: header, section header, raw data, relocations, symbols,
//! string table. The time stamp is 0, so that the same input gives the same
//! file.

/// `IMAGE_FILE_MACHINE_AMD64`.
pub const MACHINE_AMD64: u16 = 0x8664;

/// `IMAGE_REL_AMD64_ADDR32NB`.
pub const REL_AMD64_ADDR32NB: u16 = 0x0003;

/// `IMAGE_SCN_CNT_INITIALIZED_DATA | IMAGE_SCN_ALIGN_4BYTES | IMAGE_SCN_MEM_READ`.
pub const RSRC_CHARACTERISTICS: u32 = 0x0000_0040 | 0x0030_0000 | 0x4000_0000;

/// `IMAGE_SYM_CLASS_STATIC`.
pub const SYM_CLASS_STATIC: u8 = 3;

/// The sizes of the records, in bytes.
pub const FILE_HEADER_SIZE: usize = 20;
pub const SECTION_HEADER_SIZE: usize = 40;
pub const RELOCATION_SIZE: usize = 10;
pub const SYMBOL_SIZE: usize = 18;

/// An object file whose one section, `.rsrc`, holds `section`, with one
/// `IMAGE_REL_AMD64_ADDR32NB` relocation against the section's own symbol
/// at each offset in `relocations`.
pub fn rsrc_object(section: &[u8], relocations: &[u32]) -> Result<Vec<u8>, String> {
    // More would need IMAGE_SCN_LNK_NRELOC_OVFL; a program's resources come
    // nowhere near.
    let relocation_count = u16::try_from(relocations.len())
        .ok()
        .filter(|&count| count < u16::MAX)
        .ok_or_else(|| format!("{} relocations are too many for one section", relocations.len()))?;
    for &at in relocations {
        if at as usize + 4 > section.len() {
            return Err(format!("a relocation at {at:#x} is outside the section of {} bytes", section.len()));
        }
    }
    let mut raw = section.to_vec();
    while raw.len() % 4 != 0 {
        raw.push(0);
    }
    let raw_size = u32::try_from(raw.len()).map_err(|_| "the resource section is larger than 4 GiB".to_string())?;
    let raw_at = (FILE_HEADER_SIZE + SECTION_HEADER_SIZE) as u32;
    let relocations_at = raw_at + raw_size;
    let symbols_at = relocations_at + u32::from(relocation_count) * RELOCATION_SIZE as u32;
    let symbol_count: u32 = 2;

    let mut out = Vec::with_capacity(symbols_at as usize + SYMBOL_SIZE * 2 + 4);
    // COFF file header.
    out.extend_from_slice(&MACHINE_AMD64.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // NumberOfSections
    out.extend_from_slice(&0u32.to_le_bytes()); // TimeDateStamp
    out.extend_from_slice(&symbols_at.to_le_bytes()); // PointerToSymbolTable
    out.extend_from_slice(&symbol_count.to_le_bytes()); // NumberOfSymbols
    out.extend_from_slice(&0u16.to_le_bytes()); // SizeOfOptionalHeader
    out.extend_from_slice(&0u16.to_le_bytes()); // Characteristics
    // Section header.
    out.extend_from_slice(b".rsrc\0\0\0");
    out.extend_from_slice(&0u32.to_le_bytes()); // VirtualSize
    out.extend_from_slice(&0u32.to_le_bytes()); // VirtualAddress
    out.extend_from_slice(&raw_size.to_le_bytes()); // SizeOfRawData
    out.extend_from_slice(&raw_at.to_le_bytes()); // PointerToRawData
    out.extend_from_slice(&relocations_at.to_le_bytes()); // PointerToRelocations
    out.extend_from_slice(&0u32.to_le_bytes()); // PointerToLinenumbers
    out.extend_from_slice(&relocation_count.to_le_bytes()); // NumberOfRelocations
    out.extend_from_slice(&0u16.to_le_bytes()); // NumberOfLinenumbers
    out.extend_from_slice(&RSRC_CHARACTERISTICS.to_le_bytes());
    // Raw data.
    out.extend_from_slice(&raw);
    // Relocations, all against symbol 0, the section's.
    for &at in relocations {
        out.extend_from_slice(&at.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&REL_AMD64_ADDR32NB.to_le_bytes());
    }
    // Symbol 0: the section's name.
    out.extend_from_slice(b".rsrc\0\0\0");
    out.extend_from_slice(&0u32.to_le_bytes()); // Value
    out.extend_from_slice(&1i16.to_le_bytes()); // SectionNumber
    out.extend_from_slice(&0u16.to_le_bytes()); // Type
    out.push(SYM_CLASS_STATIC);
    out.push(1); // NumberOfAuxSymbols
    // Its auxiliary record (format 5).
    out.extend_from_slice(&raw_size.to_le_bytes()); // Length
    out.extend_from_slice(&relocation_count.to_le_bytes()); // NumberOfRelocations
    out.extend_from_slice(&0u16.to_le_bytes()); // NumberOfLinenumbers
    out.extend_from_slice(&0u32.to_le_bytes()); // CheckSum
    out.extend_from_slice(&0u16.to_le_bytes()); // Number
    out.push(0); // Selection
    out.extend_from_slice(&[0u8; 3]); // Unused
    // String table: its size alone.
    out.extend_from_slice(&4u32.to_le_bytes());
    Ok(out)
}

/// A COFF object file with no sections and no symbols: the 20-byte file
/// header alone, for x64. It stands in for MinGW's `default-manifest.o`.
pub fn empty_object() -> Vec<u8> {
    let mut header = vec![0u8; FILE_HEADER_SIZE];
    header[0..2].copy_from_slice(&MACHINE_AMD64.to_le_bytes());
    header
}
