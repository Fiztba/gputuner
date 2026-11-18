//! The expansion ROM images a firmware file holds.
//!
//! NVIDIA documents how the first image is found (open-gpu-doc, "BIOS
//! Information Table"): on a 512-byte boundary, by the bytes `55 AA`, and
//! confirmed by the characters `PCIR` behind the image's pointer to its PCI
//! data structure. The fields of that structure are the PCI Firmware
//! Specification's. Each image is followed by the next until one is marked
//! as the last.
//!
//! Pure, and without `unsafe`: every read is bounds-checked, and both loops
//! are bounded (the boundaries of the file, and [`MAX_IMAGES`]).

use gt_core::decode::read_u16_le;

use super::WalkError;

/// Images start on a boundary of this many bytes, and an image's length is
/// counted in units of it.
pub const BLOCK_BYTES: usize = 512;
/// PCI vendor id of NVIDIA.
pub const NVIDIA_VENDOR_ID: u16 = 0x10DE;
/// Code type of a PC-compatible image.
pub const CODE_TYPE_PC: u8 = 0;
/// Code type of a UEFI image.
pub const CODE_TYPE_UEFI: u8 = 3;
/// The most images followed in one file. A file with more is refused.
pub const MAX_IMAGES: usize = 16;

/// The two bytes an image starts with.
const IMAGE_SIGNATURE: [u8; 2] = [0x55, 0xAA];
/// Where an image holds the offset of its PCI data structure.
const DATA_STRUCTURE_POINTER: usize = 0x18;
/// The four characters a PCI data structure starts with.
const DATA_STRUCTURE_SIGNATURE: [u8; 4] = *b"PCIR";
// Fields of the PCI data structure, counted from its start.
const VENDOR_ID: usize = 0x04;
const DEVICE_ID: usize = 0x06;
const IMAGE_LENGTH: usize = 0x10;
const CODE_TYPE: usize = 0x14;
const INDICATOR: usize = 0x15;
/// Bytes of the data structure this build reads: up to the indicator.
const DATA_STRUCTURE_BYTES: usize = INDICATOR + 1;
/// The indicator bit that marks the last image.
const LAST_IMAGE: u8 = 0x80;

/// One image of a firmware file, as its PCI data structure describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RomImage {
    /// Where the image starts, counted from the start of the file.
    pub start: usize,
    /// Its length in bytes, as its data structure gives it.
    pub len: usize,
    /// PCI vendor id the image is for.
    pub vendor_id: u16,
    /// PCI device id the image is for.
    pub device_id: u16,
    /// What kind of code it holds: 0 is PC-compatible, 3 is UEFI.
    pub code_type: u8,
    /// True when the image is marked as the last one.
    pub last: bool,
}

impl RomImage {
    /// True for a PC-compatible image.
    pub fn is_pc_compatible(&self) -> bool {
        self.code_type == CODE_TYPE_PC
    }

    /// True for a UEFI image.
    pub fn is_uefi(&self) -> bool {
        self.code_type == CODE_TYPE_UEFI
    }

    /// Where the image ends, counted from the start of the file. `None`
    /// when that is not a number this machine can hold.
    pub fn end(&self) -> Option<usize> {
        self.start.checked_add(self.len)
    }
}

/// An image as it was found, before its length is judged.
struct Found {
    image: RomImage,
    /// Where its PCI data structure ends, counted from the image's start.
    structure_end: usize,
}

/// The image that starts at `start`, when the bytes there are one: the
/// signature, and the PCI data structure behind its pointer, all inside the
/// file. `None` for anything else. The length is not judged here.
fn image_at(file: &[u8], start: usize) -> Option<Found> {
    let rest = file.get(start..)?;
    if rest.get(..IMAGE_SIGNATURE.len())? != IMAGE_SIGNATURE {
        return None;
    }
    let pointer = usize::from(read_u16_le(rest, DATA_STRUCTURE_POINTER)?);
    let structure_end = pointer.checked_add(DATA_STRUCTURE_BYTES)?;
    let structure = rest.get(pointer..structure_end)?;
    if structure.get(..DATA_STRUCTURE_SIGNATURE.len())? != DATA_STRUCTURE_SIGNATURE {
        return None;
    }
    let blocks = usize::from(read_u16_le(structure, IMAGE_LENGTH)?);
    let image = RomImage {
        start,
        len: blocks.checked_mul(BLOCK_BYTES)?,
        vendor_id: read_u16_le(structure, VENDOR_ID)?,
        device_id: read_u16_le(structure, DEVICE_ID)?,
        code_type: *structure.get(CODE_TYPE)?,
        last: structure.get(INDICATOR)? & LAST_IMAGE != 0,
    };
    Some(Found { image, structure_end })
}

/// Refuses an image whose length cannot be right: one that would end past
/// the end of the file, or one too short to hold its own data structure
/// (a length of zero included).
fn whole(file: &[u8], found: Found) -> Result<RomImage, WalkError> {
    let Found { image, structure_end } = found;
    let available = file.len().saturating_sub(image.start);
    if image.len > available || image.len < structure_end {
        return Err(WalkError::ImageCutShort { start: image.start, len: image.len, available });
    }
    Ok(image)
}

/// Finds every image of `file`, in the order they follow each other.
///
/// The first image is the first 512-byte boundary that holds one; whatever
/// precedes it is passed over. From there each image must be followed
/// directly by the next, until one is marked as the last. A file that ends
/// before that, or an image whose length runs past the end of the file, is
/// refused: it is cut short or damaged.
pub fn find_images(file: &[u8]) -> Result<Vec<RomImage>, WalkError> {
    // One candidate for each boundary of the file, so the search is bounded
    // by the file's length.
    let mut boundaries = (0..file.len()).step_by(BLOCK_BYTES);
    let first = boundaries.find_map(|start| image_at(file, start));
    let mut next = first.ok_or(WalkError::NoImage)?;
    let mut images = Vec::new();
    for _ in 0..MAX_IMAGES {
        let image = whole(file, next)?;
        images.push(image);
        if image.last {
            return Ok(images);
        }
        // `whole` has shown that the image ends inside the file.
        let follows = image.end().and_then(|end| image_at(file, end));
        next = follows.ok_or(WalkError::NoFollowingImage { start: image.start })?;
    }
    Err(WalkError::TooManyImages)
}

/// The PC-compatible image of NVIDIA's among `images`: the first of code
/// type 0 whose vendor id is NVIDIA's. Together with it comes the image
/// that starts directly after it, when there is one.
pub fn pc_image(images: &[RomImage]) -> Result<(RomImage, Option<RomImage>), WalkError> {
    let wanted = |image: &RomImage| image.is_pc_compatible() && image.vendor_id == NVIDIA_VENDOR_ID;
    let mut from_it = images.iter().skip_while(|image| !wanted(image));
    match from_it.next() {
        Some(pc) => Ok((*pc, from_it.next().copied())),
        None => match images.iter().find(|image| image.is_pc_compatible()) {
            Some(other) => Err(WalkError::NotNvidia { vendor_id: other.vendor_id }),
            None => Err(WalkError::NoPcImage),
        },
    }
}
