//! The two files a firmware image is kept in, and nothing else.
//!
//! For each GPU model (its PCI ids, as a profile is tied to a model) the
//! data folder holds:
//!
//! - `firmware-<ids>.rom`: the image file, byte for byte as it was given;
//! - `firmware-<ids>.json`: its record: the model, the image's SHA-256 and
//!   size, when it was taken, and where it came from (a file a user gave, or
//!   the driver; a record without it is a file's).
//!
//! `<ids>` is the vendor, device, subsystem vendor and subsystem device id
//! (four hexadecimal digits each) and the revision (two), in lowercase,
//! joined by hyphens. A part the machine does not report is written `xxxx`
//! (`xx` for the revision). Example: `firmware-10de-2860-1043-1bd3-a1.rom`.
//!
//! Both files are read and written exactly like the profiles
//! ([`crate::profiles::store`]): only through [`gt_platform::secure_dir`],
//! with the folder checked each time, the size capped before a byte is read,
//! and a change written to a new protected file that is flushed and moved
//! over the old one.
//!
//! The two files cannot be replaced in one step. The image is written
//! first and its record second, and the image is checked against the record
//! (size and SHA-256) every time it is read: whatever an interrupted write,
//! or anyone else, leaves behind is a pair that does not match, and a pair
//! that does not match is not used.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use gt_core::{FirmwareImageInfo, ImageSource, PciIds, FIRMWARE_IMAGE_MAX_BYTES};
use gt_platform::hash;
use gt_platform::secure_dir::{self, Kind, SecureDirError, Trust};
use serde::{Deserialize, Serialize};

use crate::trusted;
use crate::tuning::store::{self as tuning_store, TuningStoreError};

/// What the name of both files starts with.
pub const IMAGE_FILE_PREFIX: &str = "firmware-";
/// The version a record is written with. A record of another version is
/// not used.
pub const IMAGE_RECORD_VERSION: u32 = 1;
/// A record larger than this is not read. A record is about 300 bytes.
pub const MAX_IMAGE_RECORD_BYTES: u64 = 16 * 1024;

/// One read or write of a pair at a time in this process, so that a reader
/// never sees the new image next to the old record.
static PAIR: Mutex<()> = Mutex::new(());

fn pair() -> MutexGuard<'static, ()> {
    PAIR.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What both file names of `model` have in common.
fn stem(model: &PciIds) -> String {
    let four = |id: Option<u16>| id.map_or_else(|| "xxxx".to_owned(), |id| format!("{id:04x}"));
    let two = |id: Option<u8>| id.map_or_else(|| "xx".to_owned(), |id| format!("{id:02x}"));
    format!(
        "{IMAGE_FILE_PREFIX}{:04x}-{:04x}-{}-{}-{}",
        model.vendor_id,
        model.device_id,
        four(model.subsystem_vendor_id),
        four(model.subsystem_device_id),
        two(model.revision_id)
    )
}

/// The name of the file the firmware image of `model` is kept in.
pub fn image_file_name(model: &PciIds) -> String {
    format!("{}.rom", stem(model))
}

/// The name of the file the record of that image is kept in.
pub fn record_file_name(model: &PciIds) -> String {
    format!("{}.json", stem(model))
}

/// What is recorded beside a stored firmware image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageRecord {
    /// The record's version, [`IMAGE_RECORD_VERSION`].
    pub version: u32,
    /// The GPU model the image was taken for.
    pub gpu_model: PciIds,
    /// SHA-256 of the image file, as 64 lowercase hexadecimal digits.
    pub sha256: String,
    /// Size of the image file in bytes.
    pub bytes: u32,
    /// When the image was taken, in seconds since the Unix epoch.
    pub taken_at_unix_s: u64,
    /// Where the image came from: a file a user gave, or the driver. A
    /// record written before this was recorded has none and is a file's;
    /// [`IMAGE_RECORD_VERSION`] did not change for it, so such a record is
    /// still used.
    #[serde(default)]
    pub source: ImageSource,
}

impl ImageRecord {
    /// What keeps this record from vouching for the image of `model`, if
    /// anything. Pure.
    fn flaw(&self, model: &PciIds) -> Option<String> {
        if self.version != IMAGE_RECORD_VERSION {
            let found = self.version;
            return Some(format!(
                "it has version {found} and this build reads version {IMAGE_RECORD_VERSION}"
            ));
        }
        if &self.gpu_model != model {
            return Some("it names another GPU model".to_owned());
        }
        let digit = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
        if self.sha256.len() != 2 * hash::SHA256_BYTES || !self.sha256.bytes().all(digit) {
            return Some("its SHA-256 is not 64 lowercase hexadecimal digits".to_owned());
        }
        let most = FIRMWARE_IMAGE_MAX_BYTES as u64;
        if self.bytes == 0 || u64::from(self.bytes) > most {
            let bytes = self.bytes;
            return Some(format!("it names an image of {bytes} bytes, where 1 to {most} are kept"));
        }
        None
    }

    fn info(self) -> FirmwareImageInfo {
        FirmwareImageInfo {
            sha256: self.sha256,
            bytes: self.bytes,
            stored: true,
            taken_at_unix_s: self.taken_at_unix_s,
            source: self.source,
        }
    }
}

/// What the data folder holds for one GPU model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Stored {
    /// Nothing: no image was ever kept for the model.
    None,
    /// The image, which matches its record.
    Image {
        /// What the record says about it.
        info: FirmwareImageInfo,
        /// The image file's bytes.
        bytes: Vec<u8>,
    },
    /// Something is there and is not used. The sentence says why.
    NotUsed(String),
}

/// Why a file of the pair was not read, as a sentence.
fn not_read(error: &TuningStoreError) -> String {
    if error.needs_administrator_rights() {
        format!(
            "the firmware image kept for this GPU, if there is one, cannot be read without \
             administrator rights ({error})"
        )
    } else {
        format!("the firmware image kept for this GPU cannot be read, so it is not used: {error}")
    }
}

/// Why a record does not vouch for its image, as a sentence.
fn bad_record(path: &Path, flaw: &str) -> String {
    format!(
        "the firmware image kept for this GPU is not used, because its record cannot be used: \
         {}: {flaw}. Give the image again",
        path.display()
    )
}

/// The sentence for an image that no longer matches its record.
fn changed(path: &Path, how: &str) -> String {
    format!(
        "the firmware image kept for this GPU has changed since it was taken and is not used: \
         {} {how}. Give the image again",
        path.display()
    )
}

/// Reads what `dir` holds for `model`, and checks the image against its
/// record: the size first, then the SHA-256. Read-only: nothing is created,
/// moved or changed, and a pair that does not match is left as it is. A
/// folder or file that fails the trust check is not opened.
pub(crate) fn read(dir: &Path, trust: &Trust, model: &PciIds) -> Stored {
    let _pair = pair();
    let record_name = record_file_name(model);
    let failed = |name: &str, error| not_read(&tuning_store::failed(dir, name, trust, error));
    let record = match secure_dir::read_file(dir, &record_name, trust, MAX_IMAGE_RECORD_BYTES) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Stored::None,
        Err(error) => return Stored::NotUsed(failed(&record_name, error)),
    };
    let record_path = trusted::file_in(dir, &record_name);
    let record: ImageRecord = match serde_json::from_slice(&record) {
        Ok(record) => record,
        Err(error) => {
            return Stored::NotUsed(bad_record(&record_path, &format!("it is not valid: {error}")))
        }
    };
    if let Some(flaw) = record.flaw(model) {
        return Stored::NotUsed(bad_record(&record_path, &flaw));
    }
    let image_name = image_file_name(model);
    let image_path = trusted::file_in(dir, &image_name);
    let recorded = u64::from(record.bytes);
    let sizes = |found: u64| format!("is {found} bytes long where its record says {recorded}");
    let most = FIRMWARE_IMAGE_MAX_BYTES as u64;
    let image = match secure_dir::read_file(dir, &image_name, trust, most) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Stored::NotUsed(changed(&image_path, "is no longer there")),
        Err(SecureDirError::TooLarge { size, .. }) => {
            return Stored::NotUsed(changed(&image_path, &sizes(size)))
        }
        Err(error) => return Stored::NotUsed(failed(&image_name, error)),
    };
    if image.len() as u64 != recorded {
        return Stored::NotUsed(changed(&image_path, &sizes(image.len() as u64)));
    }
    match hash::sha256_hex(&image) {
        Ok(found) if found == record.sha256 => {}
        Ok(_) => {
            let how = "no longer has the SHA-256 its record names";
            return Stored::NotUsed(changed(&image_path, how));
        }
        Err(error) => {
            return Stored::NotUsed(format!(
                "the firmware image kept for this GPU could not be checked against its record, \
                 so it is not used: {error}"
            ))
        }
    }
    Stored::Image { info: record.info(), bytes: image }
}

/// Refuses to write over a file that fails the file check: what is not
/// trusted is not read, and not replaced either. A file that is not there,
/// and one that passes, are not in the way.
fn in_the_way(dir: &Path, name: &str, trust: &Trust) -> Result<(), TuningStoreError> {
    match secure_dir::check_file(&trusted::file_in(dir, name), trust) {
        Ok(_) => Ok(()),
        Err(missing) if missing.is_not_found() => Ok(()),
        Err(error) => Err(tuning_store::failed(dir, name, trust, error)),
    }
}

/// Keeps `image` for `model` in `dir`, in place of the one kept before:
/// the image file first, then its record. `sha256` is the image's SHA-256
/// and `source` where it came from. The folder is created protected when
/// it is missing and must pass the trust check either way; never the old
/// app's folders. Returns what the record now says. When the call fails
/// before the image file was replaced, the pair kept before is untouched.
pub(crate) fn write(
    dir: &Path,
    trust: &Trust,
    model: &PciIds,
    image: &[u8],
    sha256: String,
    taken_at_unix_s: u64,
    source: ImageSource,
) -> Result<FirmwareImageInfo, TuningStoreError> {
    let (image_name, record_name) = (image_file_name(model), record_file_name(model));
    let within = image.len() <= FIRMWARE_IMAGE_MAX_BYTES;
    let Some(bytes) = u32::try_from(image.len()).ok().filter(|_| within) else {
        // A file this size would be refused when it is read back.
        let (size, max) = (image.len() as u64, FIRMWARE_IMAGE_MAX_BYTES as u64);
        let path = trusted::file_in(dir, &image_name);
        return Err(TuningStoreError::Io { path, source: SecureDirError::TooLarge { size, max } });
    };
    let version = IMAGE_RECORD_VERSION;
    let record =
        ImageRecord { version, gpu_model: *model, sha256, bytes, taken_at_unix_s, source };
    let json = serde_json::to_vec_pretty(&record).map_err(|source| TuningStoreError::Encode {
        path: trusted::file_in(dir, &record_name),
        source,
    })?;
    let _pair = pair();
    tuning_store::ensure_dir(dir, trust)?;
    for name in [&image_name, &record_name] {
        in_the_way(dir, name, trust)?;
    }
    for (name, contents) in [(&image_name, image), (&record_name, &json[..])] {
        secure_dir::write_file(dir, name, trust, Kind::Data, contents)
            .map_err(|error| tuning_store::failed(dir, name, trust, error))?;
    }
    Ok(record.info())
}

#[cfg(test)]
#[path = "files_tests.rs"]
mod tests;
