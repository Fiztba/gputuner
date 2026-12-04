//! The power-ceiling override, as far as this build goes: keeping a firmware
//! image, saying what state the override is in, writing and removing the
//! override, and what the service decides in the runs of Windows after the
//! write (the decisions at start in [`at_start`], the check after the
//! driver loaded in [`check`], the record of proofs in [`proofs`]). Only
//! the engine's override apply, removal, and the deletions decided at start
//! or by the check write the registry, through the GPU's backend, and only
//! after the override journal ([`journal`]) has been written and flushed.
//! The other files written are the app's own copy of an image a user gave
//! it, that journal and the record of proofs.
//!
//! The rules, from "The map" in `docs/ARCHITECTURE.md`:
//!
//! - *The image* is a file the user provides, at most
//!   [`gt_core::FIRMWARE_IMAGE_MAX_BYTES`] long. This crate never looks
//!   inside it: the GPU's backend does, behind
//!   [`gt_core::GpuBackend::build_power_map`].
//! - *It is kept* whenever it is this GPU's, also when it does not reconcile
//!   with the driver today. An image that is not this GPU's is refused and
//!   not kept, and the one kept before stays.
//! - *One image per GPU model*, in the data folder through the trust gate
//!   ([`files`]) when the engine has a folder it may write; otherwise in
//!   memory for the life of the engine. A stored image is checked against
//!   its record every time it is read.
//! - *The map is never kept.* It is built again from the image and a fresh
//!   read of the driver and of the GPU's driver key on every use.
//!
//! The engine's calls are in `engine/ceiling.rs`
//! ([`crate::Engine::override_state`], [`crate::Engine::put_firmware_image`],
//! [`crate::Engine::plan_override`]) and `engine/override_write.rs`
//! ([`crate::Engine::apply_override`], [`crate::Engine::remove_override`]).
//! The plan of an override, which reads only, is worked out in [`plan`];
//! what the journal and the key come to together in `state`.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use gt_core::{
    FirmwareImageInfo, GpuBackend, GpuId, ImageSource, PciIds, FIRMWARE_IMAGE_MAX_BYTES,
};
use gt_platform::hash::{self, HashError};
use gt_platform::secure_dir::Trust;

use crate::tuning::{unix_now, TuningStoreError};

pub mod at_start;
pub mod check;
pub mod files;
pub mod hold;
pub mod image_read;
pub mod journal;
pub mod offline;
mod override_error;
pub mod plan;
pub mod proofs;
pub(crate) mod state;
pub(crate) mod watch;

pub use files::{
    image_file_name, record_file_name, ImageRecord, IMAGE_FILE_PREFIX, IMAGE_RECORD_VERSION,
    MAX_IMAGE_RECORD_BYTES,
};
pub use journal::{
    journal_file_name, process_token, Closing, DeletedAfterLoad, FirstRun, JournalIdentity,
    JournalStatus, KeptBy, Owed, OverrideFile, OverrideJournal, ReloadPurpose, ReloadRecord,
    OVERRIDE_FILE_PREFIX,
};
pub use hold::{decide_hold, Hold, HoldInputs, HOLD_FAILURES};
pub use offline::{
    remove_overrides_in_safe_mode, remove_overrides_offline, remove_overrides_offline_with,
    OfflineMode, OfflineRegistry, OfflineReport, OfflineValue, PlatformRegistry,
};
pub use proofs::{ProofKey, PROOFS_FILE};
pub use override_error::OverrideError;
pub use plan::{Gates, PlanError};
pub use state::OWN_MAY_BE_IN_EFFECT;

/// Why there is no map when no firmware image is held for a GPU.
pub const NO_IMAGE: &str = "no firmware image has been given for this GPU yet";

/// Why a firmware image was not taken, or the override's state not given.
/// The texts are plain sentences for the client.
#[derive(Debug, thiserror::Error)]
pub enum CeilingError {
    /// There is no GPU with this id.
    #[error("there is no GPU with the id `{0}`")]
    UnknownGpu(GpuId),
    /// The image holds no bytes at all. Nothing was kept.
    #[error("the firmware image is empty")]
    Empty,
    /// The image is longer than the app keeps. Nothing was kept.
    #[error("the firmware image is {bytes} bytes long, more than the {max} bytes accepted")]
    TooLarge {
        /// The length that was given.
        bytes: usize,
        /// The most that is accepted.
        max: usize,
    },
    /// The power-ceiling override does not exist for this GPU: its backend
    /// builds no map, or its PCI ids are not known, so that there is no
    /// model to keep an image for. Nothing was kept.
    #[error("{0}")]
    NotSupported(String),
    /// The image is not this GPU's firmware. Nothing was kept, and an image
    /// held before stays as it was.
    #[error("{0}")]
    ImageRefused(String),
    /// Windows could not compute the image's SHA-256. Nothing was kept.
    #[error("the firmware image was not kept: {0}")]
    NotHashed(HashError),
    /// The image could not be written to the data folder. It is not held
    /// anywhere else instead.
    #[error("the firmware image was not kept: {0}")]
    NotKept(TuningStoreError),
    /// The firmware image cannot be read from the driver for this GPU at
    /// all: its backend has no such read, or the driver's library lacks the
    /// call. Nothing was read. The sentence ends in the fallback, a file.
    #[error("{0}")]
    CannotReadImage(String),
    /// The firmware image was not read from the driver, or what was read was
    /// dropped, because what the driver holds may not be the factory image:
    /// the key holds override values, or cannot be read, or the override's
    /// status says the driver may hold values (rule 2 of "The service reads
    /// the firmware image itself"). The sentence says what the user can do.
    #[error("{0}")]
    ReadRefused(String),
    /// The driver did not hand the image over. Nothing was kept. The
    /// sentence ends in the fallback, a file.
    #[error("{0}")]
    ReadFailed(String),
}

/// Whose fault a [`CeilingError`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CeilingFault {
    /// The request's: it names a GPU that is not there, or an image that is
    /// empty, too large, not this GPU's, or for a GPU with no override.
    /// Asking again with the same request gives the same answer.
    Request,
    /// The service's: the image was fine and could not be kept.
    Service,
    /// Neither: the machine as it is now stands in the way of a read of the
    /// image from the driver (the key, the override's status, the driver's
    /// answer). Asking again may be answered otherwise once that changes.
    Machine,
}

impl CeilingError {
    /// Whether the request was at fault or the service. A service answers
    /// the first as a mistake in the parameters, and the second as its own
    /// failure.
    pub fn fault(&self) -> CeilingFault {
        match self {
            Self::UnknownGpu(_)
            | Self::Empty
            | Self::TooLarge { .. }
            | Self::NotSupported(_)
            | Self::ImageRefused(_)
            | Self::CannotReadImage(_) => CeilingFault::Request,
            Self::NotHashed(_) | Self::NotKept(_) => CeilingFault::Service,
            Self::ReadRefused(_) | Self::ReadFailed(_) => CeilingFault::Machine,
        }
    }

    /// Whether the failure is one that administrator rights cure: the image
    /// was not kept because Windows refused to create the protected data
    /// folder or denied access to it. False for everything else, a folder
    /// or file that is not trusted included.
    pub fn needs_administrator_rights(&self) -> bool {
        matches!(self, Self::NotKept(cause) if cause.needs_administrator_rights())
    }
}

/// What an engine holds for one GPU model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Held {
    /// No image.
    None,
    /// An image: in memory, or stored and found to match its record.
    Image {
        /// Its hash, its size, where it is kept and when it was taken.
        info: FirmwareImageInfo,
        /// The image file's bytes.
        bytes: Vec<u8>,
    },
    /// An image is stored and is not used. The sentence says why.
    NotUsed(String),
}

impl From<files::Stored> for Held {
    fn from(stored: files::Stored) -> Self {
        match stored {
            files::Stored::None => Self::None,
            files::Stored::Image { info, bytes } => Self::Image { info, bytes },
            files::Stored::NotUsed(why) => Self::NotUsed(why),
        }
    }
}

/// An image held in memory.
struct InMemory {
    model: PciIds,
    info: FirmwareImageInfo,
    bytes: Vec<u8>,
}

/// The firmware images of one engine. Those kept in the data folder are
/// read from there each time; an engine that has no folder it may write
/// holds what it is given here, one image per GPU model, until it goes.
#[derive(Default)]
pub(crate) struct Images {
    in_memory: Mutex<Vec<InMemory>>,
}

impl Images {
    fn in_memory(&self) -> MutexGuard<'_, Vec<InMemory>> {
        self.in_memory.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What is held for `model`: the image this engine holds in memory when
    /// it has one, otherwise what `store` holds, read through the trust gate
    /// and checked against its record now. A GPU whose PCI ids are not known
    /// has no model, and so no image. Read-only.
    pub(crate) fn held(&self, store: Option<&(PathBuf, Trust)>, model: Option<&PciIds>) -> Held {
        let Some(model) = model else { return Held::None };
        if let Some(found) = self.in_memory().iter().find(|held| &held.model == model) {
            return Held::Image { info: found.info.clone(), bytes: found.bytes.clone() };
        }
        match store {
            Some((dir, trust)) => files::read(dir, trust, model).into(),
            None => Held::None,
        }
    }

    /// Keeps `image` for `model`, in place of the one held before: in
    /// `store` when the engine `writes` it, in memory otherwise, recorded as
    /// coming from `source`. A folder that cannot be written is an error,
    /// never a reason to hold the image in memory instead. Returns what is
    /// now held.
    pub(crate) fn keep(
        &self,
        store: Option<&(PathBuf, Trust)>,
        writes: bool,
        model: &PciIds,
        image: &[u8],
        source: ImageSource,
    ) -> Result<FirmwareImageInfo, CeilingError> {
        // The caller has checked the length; nothing empty and nothing
        // longer is kept by either way, whoever calls.
        if image.is_empty() {
            return Err(CeilingError::Empty);
        }
        let within = image.len() <= FIRMWARE_IMAGE_MAX_BYTES;
        let Some(bytes) = u32::try_from(image.len()).ok().filter(|_| within) else {
            let (bytes, max) = (image.len(), FIRMWARE_IMAGE_MAX_BYTES);
            return Err(CeilingError::TooLarge { bytes, max });
        };
        let sha256 = hash::sha256_hex(image).map_err(CeilingError::NotHashed)?;
        let taken_at_unix_s = unix_now();
        if let Some((dir, trust)) = store.filter(|_| writes) {
            return files::write(dir, trust, model, image, sha256, taken_at_unix_s, source)
                .map_err(CeilingError::NotKept);
        }
        let info = FirmwareImageInfo { sha256, bytes, stored: false, taken_at_unix_s, source };
        let mut in_memory = self.in_memory();
        in_memory.retain(|held| &held.model != model);
        in_memory.push(InMemory { model: *model, info: info.clone(), bytes: image.to_vec() });
        Ok(info)
    }
}

/// Whether the image held for a GPU gives, now, a map that proves the
/// machine is at factory: nothing in the key, and the driver reporting what
/// the image holds ([`gt_core::PowerMap::proves_factory`]). No image, one
/// that is not used, and no map are all "no". Read-only: it reads the image
/// and asks the backend.
pub(crate) fn proves_factory(
    images: &Images,
    store: Option<&(PathBuf, Trust)>,
    backend: &dyn GpuBackend,
    gpu: &GpuId,
    model: Option<&PciIds>,
) -> bool {
    match images.held(store, model) {
        Held::Image { bytes, .. } => {
            backend.build_power_map(gpu, &bytes).is_ok_and(|map| map.proves_factory())
        }
        Held::None | Held::NotUsed(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gt_platform::secure_dir::SecureDirError;

    #[test]
    fn a_bad_request_is_told_from_a_service_that_could_not_keep_the_image() {
        let request = [
            CeilingError::UnknownGpu(GpuId::new("nope")),
            CeilingError::Empty,
            CeilingError::TooLarge { bytes: 3, max: 2 },
            CeilingError::NotSupported("only for NVIDIA GPUs".into()),
            CeilingError::ImageRefused("another device".into()),
        ];
        for error in &request {
            assert_eq!(error.fault(), CeilingFault::Request, "{error}");
            assert!(!error.needs_administrator_rights(), "{error}");
        }
        let path = PathBuf::from(r"C:\ProgramData\GPUTuner2");
        // What a service without administrator rights meets.
        let not_created = SecureDirError::Api { call: "CreateDirectoryW", code: 0x8007_051b };
        let no_rights =
            CeilingError::NotKept(TuningStoreError::NotCreated { path: path.clone(), source: not_created });
        assert_eq!(no_rights.fault(), CeilingFault::Service);
        assert!(no_rights.needs_administrator_rights());
        // Rights do not cure a folder that is not trusted.
        let owner = SecureDirError::Owner { sid: "S-1-5-21-1".into() };
        let untrusted = CeilingError::NotKept(TuningStoreError::Untrusted { path, source: owner });
        assert_eq!(untrusted.fault(), CeilingFault::Service);
        assert!(!untrusted.needs_administrator_rights());
        let unhashed = CeilingError::NotHashed(HashError::Api { call: "BCryptHashData", status: 1 });
        assert_eq!(unhashed.fault(), CeilingFault::Service);
        assert!(!unhashed.needs_administrator_rights());
    }

    #[test]
    fn an_engine_without_a_folder_holds_one_image_per_model_in_memory() {
        let model = |device_id| PciIds {
            vendor_id: 0x10DE,
            device_id,
            subsystem_vendor_id: None,
            subsystem_device_id: None,
            revision_id: None,
        };
        let images = Images::default();
        assert_eq!(images.held(None, Some(&model(1))), Held::None);
        // A GPU whose PCI ids are not known has no model, and so no image.
        assert_eq!(images.held(None, None), Held::None);
        let file = ImageSource::File;
        let info = images.keep(None, false, &model(1), b"first", file).unwrap();
        assert_eq!(info.sha256, hash::sha256_hex(b"first").unwrap());
        assert_eq!((info.bytes, info.stored, info.source), (5, false, file));
        let held = Held::Image { info, bytes: b"first".to_vec() };
        assert_eq!(images.held(None, Some(&model(1))), held);
        assert_eq!(images.held(None, Some(&model(2))), Held::None);
        // A newer one takes its place, with where it came from; another
        // model's is its own.
        let driver = images.keep(None, false, &model(1), b"second", ImageSource::Driver).unwrap();
        assert_eq!(driver.source, ImageSource::Driver);
        images.keep(None, false, &model(2), b"other", file).unwrap();
        let bytes_of = |device_id| match images.held(None, Some(&model(device_id))) {
            Held::Image { bytes, .. } => bytes,
            other => panic!("an image is held: {other:?}"),
        };
        assert_eq!(bytes_of(1), b"second");
        assert_eq!(bytes_of(2), b"other");
        assert_eq!(images.in_memory().len(), 2);
        // An engine that has a folder and does not write it holds what it
        // is given in memory as well, and never looks for a way around.
        let nowhere = (PathBuf::from(r"Z:\no\such\folder"), Trust::machine());
        let kept = images.keep(Some(&nowhere), false, &model(3), b"third", file).unwrap();
        assert!(!kept.stored);
        // Nothing empty and nothing longer than the app keeps is held,
        // whoever asks.
        let too_long = vec![0_u8; FIRMWARE_IMAGE_MAX_BYTES + 1];
        let refused = images.keep(None, false, &model(1), &too_long, file).unwrap_err();
        assert!(matches!(refused, CeilingError::TooLarge { bytes, max }
            if bytes == FIRMWARE_IMAGE_MAX_BYTES + 1 && max == FIRMWARE_IMAGE_MAX_BYTES));
        let refused = images.keep(None, false, &model(1), &[], file).unwrap_err();
        assert!(matches!(refused, CeilingError::Empty), "{refused}");
        assert_eq!(bytes_of(1), b"second", "what was held stays");
    }

    #[test]
    fn the_messages_are_plain_sentences() {
        let unknown = CeilingError::UnknownGpu(GpuId::new("g9"));
        assert_eq!(unknown.to_string(), "there is no GPU with the id `g9`");
        assert_eq!(CeilingError::Empty.to_string(), "the firmware image is empty");
        let large = CeilingError::TooLarge { bytes: 2_097_153, max: 2_097_152 };
        assert_eq!(
            large.to_string(),
            "the firmware image is 2097153 bytes long, more than the 2097152 bytes accepted"
        );
        // The backend's own sentence is passed on as it is.
        let refused = CeilingError::ImageRefused("the image is for device 2684".into());
        assert_eq!(refused.to_string(), "the image is for device 2684");
        let unsupported = CeilingError::NotSupported("only for NVIDIA GPUs".into());
        assert_eq!(unsupported.to_string(), "only for NVIDIA GPUs");
        let unhashed = CeilingError::NotHashed(HashError::Api { call: "BCryptHashData", status: 1 });
        assert!(unhashed.to_string().starts_with("the firmware image was not kept: "), "{unhashed}");
    }
}
