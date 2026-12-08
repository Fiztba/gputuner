//! An icon file read into resources: each image one `RT_ICON`, and one
//! `RT_GROUP_ICON` that lists them.
//!
//! Written from Microsoft Learn's "Icons" (the icon file's and the icon
//! group's layouts, <https://learn.microsoft.com/en-us/previous-versions/ms997538(v=msdn.10)>):
//! - the file: `ICONDIR` (6 bytes: reserved 0, type 1, count), then one
//!   `ICONDIRENTRY` per image (16 bytes: width, height, colour count,
//!   reserved, planes, bit count, the image's size in bytes, its offset in
//!   the file); a width or height of 0 means 256;
//! - the resource: `GRPICONDIR` (the same 6 bytes), then one
//!   `GRPICONDIRENTRY` per image (14 bytes: the first 12 bytes of the
//!   `ICONDIRENTRY`, then the 16-bit id of the image's `RT_ICON`); each
//!   `RT_ICON` holds the image's bytes as the file has them.
//!
//! The images here are PNG-encoded or a device-independent bitmap
//! (starting with a 40-byte `BITMAPINFOHEADER`); anything else is refused.

/// One image of the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    /// The first 12 bytes of its `ICONDIRENTRY`.
    pub entry: [u8; 12],
    /// Its bytes.
    pub data: Vec<u8>,
}

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// The images of an icon file, in the file's order.
pub fn read(file: &[u8]) -> Result<Vec<Image>, String> {
    if file.len() < 6 {
        return Err(format!("{} bytes are too few for an icon file's header", file.len()));
    }
    let u16_at = |at: usize| u16::from_le_bytes([file[at], file[at + 1]]);
    let u32_at = |at: usize| u32::from_le_bytes([file[at], file[at + 1], file[at + 2], file[at + 3]]);
    if u16_at(0) != 0 || u16_at(2) != 1 {
        return Err("not an icon file (its header's reserved word is not 0 or its type is not 1)".to_string());
    }
    let count = usize::from(u16_at(4));
    if count == 0 {
        return Err("the icon file holds no image".to_string());
    }
    if file.len() < 6 + 16 * count {
        return Err(format!("the icon file is too short for its {count} directory entries"));
    }
    let mut images = Vec::with_capacity(count);
    for i in 0..count {
        let at = 6 + 16 * i;
        let size = u32_at(at + 8) as usize;
        let offset = u32_at(at + 12) as usize;
        let end = offset.checked_add(size).filter(|&end| end <= file.len());
        let Some(end) = end else {
            return Err(format!(
                "image {} of the icon file lies outside it ({size} bytes at {offset}, the file has {})",
                i + 1,
                file.len()
            ));
        };
        if size == 0 || offset < 6 + 16 * count {
            return Err(format!("image {} of the icon file is empty or overlaps the directory", i + 1));
        }
        let data = file[offset..end].to_vec();
        let png = data.starts_with(&PNG_SIGNATURE);
        let dib = data.len() >= 40 && data[0..4] == 40u32.to_le_bytes();
        if !png && !dib {
            return Err(format!("image {} of the icon file is neither PNG nor a bitmap", i + 1));
        }
        let mut entry = [0u8; 12];
        entry.copy_from_slice(&file[at..at + 12]);
        images.push(Image { entry, data });
    }
    Ok(images)
}

/// The `GRPICONDIR` for the images, whose `RT_ICON` ids are `first_id`,
/// `first_id + 1`, and so on.
pub fn group(images: &[Image], first_id: u16) -> Result<Vec<u8>, String> {
    let count = u16::try_from(images.len()).map_err(|_| "too many images".to_string())?;
    if usize::from(first_id) + images.len() > usize::from(u16::MAX) + 1 {
        return Err("the icons' ids would pass 65535".to_string());
    }
    let mut bytes = Vec::with_capacity(6 + 14 * images.len());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&count.to_le_bytes());
    for (i, image) in images.iter().enumerate() {
        bytes.extend_from_slice(&image.entry);
        bytes.extend_from_slice(&(first_id + i as u16).to_le_bytes());
    }
    Ok(bytes)
}
