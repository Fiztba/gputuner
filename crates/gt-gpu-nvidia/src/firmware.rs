//! The walk through a firmware image file: from the file's bytes to the
//! PC-compatible image, the firmware version it carries, and the place and
//! geometry of its Power Policy Table.
//!
//! The file comes from outside. Nothing here trusts it: there is no
//! `unsafe`, every read is bounds-checked, every loop is bounded, and a
//! file that is cut short or malformed is refused with a [`WalkError`],
//! never a panic. Nothing here reads anything but the bytes it is given,
//! and nothing writes.
//!
//! The walk goes by structure alone, as NVIDIA documents it (open-gpu-doc,
//! "BIOS Information Table"), and searches for no values:
//!
//! 1. the images of the file, and among them NVIDIA's PC-compatible image
//!    ([`images`]);
//! 2. the information table inside that image, the firmware version from
//!    its BIOS data token, and the Power Policy Table pointer from its
//!    performance token ([`bit`]);
//! 3. that pointer, moved by the length of the UEFI image that follows the
//!    PC-compatible one when it points past it ([`moved_pointer`]);
//! 4. the table's own four header bytes: how long its header is, how long
//!    an entry is, and how many entries it has ([`PolicyTable`]).
//!
//! NVIDIA does not publish the layout of the Power Policy Table. This build
//! relies on those four header bytes only, and whether they were read
//! rightly is proved or refuted afterwards by comparing the entries with
//! what the driver reports ([`crate::firmware_map`]).
//!
//! Every offset counts from the start of the PC-compatible image, whatever
//! precedes that image in the file.

use gt_core::ceiling::FIRMWARE_IMAGE_MAX_BYTES;

pub mod bit;
mod error;
pub mod images;

pub use bit::{InformationTable, Token};
pub use error::WalkError;
pub use images::RomImage;

/// The fewest bytes a table's header may say it has: the four that are read.
const TABLE_HEADER_MIN_BYTES: u8 = 4;
/// The fewest bytes an entry may have: three 32-bit values.
pub const ENTRY_MIN_BYTES: u8 = 12;

/// What the walk found in a file before the GPU is asked anything: its
/// images, NVIDIA's PC-compatible image, that image's information table and
/// the firmware version it carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Firmware {
    /// Every image of the file, in the order they follow each other.
    pub images: Vec<RomImage>,
    /// NVIDIA's PC-compatible image. Every offset counts from its start.
    pub pc: RomImage,
    /// The image that starts directly after it, when there is one.
    pub following: Option<RomImage>,
    /// The information table of the PC-compatible image.
    pub table: InformationTable,
    /// The firmware version the image carries, in the form the driver
    /// reports it (for example `95.03.40.00.12`).
    pub version: String,
}

/// The file's bytes from the start of the image `pc` to the end of the
/// file. An offset that counts from the start of the PC-compatible image is
/// an index into this. Empty when the image does not start inside the file.
pub fn from_image_start<'a>(file: &'a [u8], pc: &RomImage) -> &'a [u8] {
    file.get(pc.start..).unwrap_or(&[])
}

impl Firmware {
    /// Walks `file` as far as the firmware version: the images, NVIDIA's
    /// PC-compatible image, its information table and its BIOS data. A file
    /// larger than [`FIRMWARE_IMAGE_MAX_BYTES`] is refused before a byte of
    /// it is read.
    pub fn read(file: &[u8]) -> Result<Self, WalkError> {
        if file.len() > FIRMWARE_IMAGE_MAX_BYTES {
            return Err(WalkError::TooLarge { bytes: file.len() });
        }
        let images = images::find_images(file)?;
        let (pc, following) = images::pc_image(&images)?;
        let image = Self::bytes_of(file, &pc);
        let table = bit::find_table(image)?;
        let version = bit::firmware_version(image, &table)?;
        Ok(Self { images, pc, following, table, version })
    }

    /// The bytes of the image `pc` alone. Empty when it does not lie inside
    /// the file, which [`images::find_images`] rules out.
    fn bytes_of<'a>(file: &'a [u8], pc: &RomImage) -> &'a [u8] {
        from_image_start(file, pc).get(..pc.len).unwrap_or(&[])
    }

    /// Checks that the image is for the GPU with PCI device id `device_id`.
    pub fn check_device(&self, device_id: u16) -> Result<(), WalkError> {
        if self.pc.device_id != device_id {
            return Err(WalkError::AnotherDevice { image: self.pc.device_id, gpu: device_id });
        }
        Ok(())
    }

    /// Checks that the image carries `firmware_version`, the version the
    /// driver reports for the GPU. The two are compared without regard to
    /// case or to blanks around the driver's text.
    pub fn check_version(&self, firmware_version: &str) -> Result<(), WalkError> {
        let reported = firmware_version.trim();
        if !self.version.eq_ignore_ascii_case(reported) {
            let (image, gpu) = (self.version.clone(), reported.to_owned());
            return Err(WalkError::AnotherVersion { image, gpu });
        }
        Ok(())
    }

    /// Checks that the image is this GPU's firmware: first the device id
    /// ([`Firmware::check_device`]), then the firmware version
    /// ([`Firmware::check_version`]).
    pub fn check_identity(&self, device_id: u16, firmware_version: &str) -> Result<(), WalkError> {
        self.check_device(device_id)?;
        self.check_version(firmware_version)
    }

    /// The Power Policy Table pointer, as the performance token holds it
    /// and as it is after NVIDIA's rule has moved it ([`moved_pointer`]).
    pub fn table_pointer(&self, file: &[u8]) -> Result<TablePointer, WalkError> {
        let image = Self::bytes_of(file, &self.pc);
        let stored = bit::power_policy_table_pointer(image, &self.table)?;
        let moved = moved_pointer(stored, &self.pc, self.following.as_ref());
        Ok(TablePointer { stored, moved })
    }

    /// Reads the Power Policy Table's place and geometry: the pointer, moved
    /// where the rule says so, and the table's four header bytes. The whole
    /// table has to lie inside the file.
    pub fn policy_table(&self, file: &[u8]) -> Result<PolicyTable, WalkError> {
        let pointer = self.table_pointer(file)?;
        PolicyTable::read(from_image_start(file, &self.pc), pointer.moved)
    }
}

/// The Power Policy Table pointer before and after it is moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TablePointer {
    /// The pointer exactly as the performance token holds it.
    pub stored: u32,
    /// The pointer as it is used: where the table starts, counted from the
    /// start of the PC-compatible image.
    pub moved: u64,
}

/// NVIDIA's rule for a pointer that may lie past the PC-compatible image:
/// when it is not less than that image's length and the image that follows
/// is a UEFI image, the UEFI image's length is added to it. Otherwise the
/// pointer stays as it is. The result still counts from the start of the
/// PC-compatible image.
///
/// NVIDIA's page writes the test as "greater than the length". A pointer
/// equal to the length is the first byte past the image, where the UEFI
/// image starts and no table can be, so it is moved as well.
pub fn moved_pointer(stored: u32, pc: &RomImage, following: Option<&RomImage>) -> u64 {
    let pointer = u64::from(stored);
    match following {
        // A sum too large to hold stays too large to lie in any file.
        Some(uefi) if uefi.is_uefi() && pointer >= pc.len as u64 => {
            pointer.saturating_add(uefi.len as u64)
        }
        _ => pointer,
    }
}

/// Where the Power Policy Table is and how it is laid out, from its own
/// first four bytes: a version, the size of its header, the size of an
/// entry and the number of entries. The version is not kept and means
/// nothing to this build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PolicyTable {
    /// Where the table starts, counted from the start of the PC-compatible
    /// image.
    pub offset: u32,
    /// Size of the table's header in bytes.
    pub header_bytes: u8,
    /// Size of one entry in bytes.
    pub entry_bytes: u8,
    /// Number of entries.
    pub entries: u8,
}

impl PolicyTable {
    /// Reads the table that starts at `offset` of `image`, the file's bytes
    /// from the start of the PC-compatible image. Its header has to be at
    /// least 4 bytes, an entry at least 12, there has to be at least one
    /// entry, and the header and every entry have to lie inside `image`.
    pub fn read(image: &[u8], offset: u64) -> Result<Self, WalkError> {
        let head_bytes = usize::from(TABLE_HEADER_MIN_BYTES);
        let outside = |needed: usize| WalkError::TableOutsideFile { offset, needed };
        // An offset too large for these types lies in no file.
        let place = usize::try_from(offset).ok().zip(u32::try_from(offset).ok());
        let Some((start, offset)) = place else {
            return Err(outside(head_bytes));
        };
        let rest = image.get(start..).ok_or_else(|| outside(head_bytes))?;
        let Some(&[_version, header_bytes, entry_bytes, entries]) = rest.get(..head_bytes) else {
            return Err(outside(head_bytes));
        };
        if header_bytes < TABLE_HEADER_MIN_BYTES || entry_bytes < ENTRY_MIN_BYTES || entries == 0 {
            return Err(WalkError::TableForm { header_bytes, entry_bytes, entries });
        }
        let table = Self { offset, header_bytes, entry_bytes, entries };
        match rest.get(..table.total_bytes()) {
            Some(_) => Ok(table),
            None => Err(outside(table.total_bytes())),
        }
    }

    /// Size of the whole table in bytes: its header and every entry.
    pub fn total_bytes(&self) -> usize {
        usize::from(self.header_bytes) + usize::from(self.entry_bytes) * usize::from(self.entries)
    }

    /// Where entry `index` starts, counted from the start of the
    /// PC-compatible image. `None` when the table has no such entry.
    pub fn entry_offset(&self, index: u32) -> Option<u64> {
        if index >= u32::from(self.entries) {
            return None;
        }
        let entries_before = u64::from(index) * u64::from(self.entry_bytes);
        Some(u64::from(self.offset) + u64::from(self.header_bytes) + entries_before)
    }
}

/// Everything the walk finds in a file that is this GPU's firmware.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Walk {
    /// The images, the information table and the firmware version.
    pub firmware: Firmware,
    /// The Power Policy Table's place and geometry.
    pub table: PolicyTable,
}

/// Walks `file` from its first byte to the Power Policy Table, for the GPU
/// with PCI device id `device_id` whose driver reports `firmware_version`.
///
/// The order is the order of the reasons: first whether the file is a
/// readable image at all, then whether it is this GPU's and of this
/// version, and only then whether it gives a table.
/// [`WalkError::refuses_image`] tells the two kinds of refusal apart.
pub fn walk(file: &[u8], device_id: u16, firmware_version: &str) -> Result<Walk, WalkError> {
    let firmware = Firmware::read(file)?;
    firmware.check_identity(device_id, firmware_version)?;
    let table = firmware.policy_table(file)?;
    Ok(Walk { firmware, table })
}

#[cfg(test)]
pub(crate) mod fixture;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_refused;
