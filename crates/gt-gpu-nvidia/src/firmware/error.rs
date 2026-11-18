//! Why the walk through a firmware image file stopped, as a sentence the
//! user can act on, and which of the two kinds of refusal it is.

use gt_core::ceiling::{MapError, FIRMWARE_IMAGE_MAX_BYTES};

use super::images::MAX_IMAGES;

/// Why the walk through a firmware image file stopped.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WalkError {
    /// The file is larger than a firmware image file may be.
    #[error(
        "the file holds {bytes} bytes, and a firmware image file holds {max} bytes at most",
        max = FIRMWARE_IMAGE_MAX_BYTES
    )]
    TooLarge {
        /// Size of the file in bytes.
        bytes: usize,
    },
    /// No 512-byte boundary of the file holds the start of an image.
    #[error("the file is not a firmware image: no image starts anywhere in it")]
    NoImage,
    /// An image's length field cannot be right.
    #[error(
        "the file is cut short or damaged: the image that starts at {start:#x} says it is \
         {len:#x} bytes long, and the file holds {available:#x} bytes from there"
    )]
    ImageCutShort {
        /// Where the image starts in the file.
        start: usize,
        /// The length its data structure gives.
        len: usize,
        /// How many bytes the file holds from the image's start.
        available: usize,
    },
    /// An image is not marked as the last, and no image follows it.
    #[error(
        "the file is cut short or damaged: the image that starts at {start:#x} is not the \
         last, and no image follows it"
    )]
    NoFollowingImage {
        /// Where the image starts in the file.
        start: usize,
    },
    /// The file holds more images than this build follows.
    #[error("the file holds more than {max} images one after another", max = MAX_IMAGES)]
    TooManyImages,
    /// The file holds images, and none of them is PC-compatible.
    #[error("the file holds no PC-compatible image")]
    NoPcImage,
    /// The PC-compatible image is another vendor's.
    #[error("the firmware image is not NVIDIA's: it is for PCI vendor {vendor_id:04X}")]
    NotNvidia {
        /// The vendor id the image carries.
        vendor_id: u16,
    },
    /// The PC-compatible image holds no information table.
    #[error(
        "the firmware image has no information table: its signature was found {signatures} \
         time(s), and never with a checksum that holds"
    )]
    NoInformationTable {
        /// How many places carry the id and the signature.
        signatures: usize,
    },
    /// More than one place passes for the information table's header.
    #[error("the firmware image has {count} places that pass for its information table, not one")]
    SeveralInformationTables {
        /// How many places pass.
        count: usize,
    },
    /// The information table's tokens do not all lie inside the image.
    #[error(
        "the firmware image is cut short or damaged: the information table at \
         {header_offset:#x} does not lie inside the PC-compatible image"
    )]
    InformationTableCutShort {
        /// Where the table's header starts in the PC-compatible image.
        header_offset: usize,
    },
    /// The information table says its tokens are shorter than a token is.
    #[error(
        "the firmware image's information table has tokens of {token_bytes} bytes, too short \
         to read"
    )]
    TokenSizeTooSmall {
        /// The token size the header gives.
        token_bytes: u8,
    },
    /// The firmware version cannot be read from the image. The text says
    /// what is wrong with its BIOS data.
    #[error("the firmware image's version cannot be read: {0}")]
    NoBiosData(String),
    /// The image is for another GPU model.
    #[error(
        "the firmware image is for another GPU: it is for PCI device {image:04X}, and this GPU \
         is device {gpu:04X}"
    )]
    AnotherDevice {
        /// The device id the image carries.
        image: u16,
        /// The GPU's device id.
        gpu: u16,
    },
    /// The image is another firmware version than the GPU runs.
    #[error(
        "the firmware image is version {image}, and this GPU runs version {gpu}; the image has \
         to be the firmware this GPU runs"
    )]
    AnotherVersion {
        /// The version the image carries.
        image: String,
        /// The version the driver reports for the GPU.
        gpu: String,
    },
    /// The image does not say where its Power Policy Table is. The text
    /// says what is wrong with its performance token or that token's data.
    #[error("the firmware image does not say where its power policy table is: {0}")]
    NoPerformanceData(String),
    /// The Power Policy Table pointer is zero.
    #[error("the firmware image names no power policy table")]
    NoPolicyTable,
    /// The table, or part of it, lies outside the file.
    #[error(
        "the firmware image's power policy table does not lie inside the file: it starts at \
         {offset:#x} of the PC-compatible image and needs {needed} bytes"
    )]
    TableOutsideFile {
        /// Where the table starts, from the start of the PC-compatible image.
        offset: u64,
        /// How many bytes the table needs there.
        needed: usize,
    },
    /// The table's four header bytes do not describe a table this build can
    /// compare.
    #[error(
        "the firmware image's power policy table has a form this build does not know: a header \
         of {header_bytes} bytes and {entries} entries of {entry_bytes} bytes"
    )]
    TableForm {
        /// The header size the table gives.
        header_bytes: u8,
        /// The entry size the table gives.
        entry_bytes: u8,
        /// The entry count the table gives.
        entries: u8,
    },
}

impl WalkError {
    /// True when the file is at fault as a whole: it is not a readable
    /// firmware image of this GPU in this firmware version, and is not
    /// kept. False when the image is this GPU's and only gives no Power
    /// Policy Table.
    ///
    /// Only the reasons that are found after the image has been shown to be
    /// this GPU's are of the second kind; anything else, a reason added
    /// later included, refuses the file.
    pub fn refuses_image(&self) -> bool {
        use WalkError::{NoPerformanceData, NoPolicyTable, TableForm, TableOutsideFile};
        let no_table = matches!(
            self,
            NoPerformanceData(_) | NoPolicyTable | TableOutsideFile { .. } | TableForm { .. }
        );
        !no_table
    }
}

impl From<WalkError> for MapError {
    fn from(error: WalkError) -> Self {
        if error.refuses_image() {
            MapError::NotThisGpu(error.to_string())
        } else {
            MapError::DoesNotReconcile(error.to_string())
        }
    }
}
