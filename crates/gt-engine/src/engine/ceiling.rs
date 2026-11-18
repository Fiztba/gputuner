//! The engine's calls for the power-ceiling override: its state, taking a
//! firmware image, and the plan of a request.
//!
//! These are thin: the rules about keeping an image are in
//! [`crate::ceiling`], those of a plan in [`crate::ceiling::plan`], and what
//! an image holds is the backend's business. No call writes to hardware,
//! the driver or the registry; taking an image writes the app's own copy of
//! it and nothing else, and the other two write nothing.

use gt_core::{
    GpuBackend, GpuId, KeyValue, MapError, OverridePlan, OverrideRequest, OverrideState,
    OverrideStatus, FIRMWARE_IMAGE_MAX_BYTES,
};

use super::{Engine, EngineGpu};
use crate::ceiling::plan::{self, Gates, PlanError};
use crate::ceiling::{CeilingError, Held, NO_IMAGE};

/// What is said when a backend gave no map and no reason either.
const NO_REASON: &str = "the GPU's backend built no map and gave no reason";

impl Engine {
    fn ceiling_gpu(&self, gpu: &GpuId) -> Result<&EngineGpu, CeilingError> {
        let found = self.gpus.iter().find(|candidate| &candidate.identity.id == gpu);
        found.ok_or_else(|| CeilingError::UnknownGpu(gpu.clone()))
    }

    /// The state of the power-ceiling override on a GPU, from a fresh read
    /// for this call. Read-only: it reads the firmware image the app keeps,
    /// and asks the GPU's backend. For a GPU the engine does not know it
    /// fails with [`CeilingError::UnknownGpu`]; otherwise it always answers:
    ///
    /// - `status` is [`OverrideStatus::None`]: this build writes no
    ///   override.
    /// - `image` is the firmware image held for the GPU's model, or `None`.
    ///   A stored image is read through the trust gate and checked against
    ///   its record (size and SHA-256) now; one that cannot be read, or no
    ///   longer matches, is not used and counts as none.
    /// - `map` and `no_map_reason`: exactly one of them is there. With an
    ///   image, the backend builds the map now
    ///   ([`gt_core::GpuBackend::build_power_map`]); nothing about a map is
    ///   kept from one call to the next. When it gives none, the reason is
    ///   its sentence. With no image the reason says that none has been
    ///   given yet, or why the stored one is not used.
    /// - `key_values` are the values in the GPU's driver key
    ///   ([`gt_core::GpuBackend::read_override_values`]), each explained by
    ///   the map when there is one. When they cannot be read (a backend
    ///   with no such key answers "not supported") there are none, and
    ///   `key_error` is the backend's sentence.
    pub fn override_state(&self, gpu: &GpuId) -> Result<OverrideState, CeilingError> {
        let found = self.ceiling_gpu(gpu)?;
        let backend: &dyn GpuBackend = found.backend.as_ref();
        let held = self.images.held(self.store.as_ref(), found.identity.pci.as_ref());
        let (image, map, no_map_reason) = match held {
            Held::None => (None, None, Some(NO_IMAGE.to_owned())),
            Held::NotUsed(why) => (None, None, Some(why)),
            Held::Image { info, bytes } => match backend.build_power_map(gpu, &bytes) {
                Ok(map) => (Some(info), Some(map), None),
                Err(error) => {
                    let why = Some(error.to_string()).filter(|text| !text.trim().is_empty());
                    (Some(info), None, why.or_else(|| Some(NO_REASON.to_owned())))
                }
            },
        };
        let (key_values, key_error) = match backend.read_override_values(gpu) {
            Ok(values) => {
                let explain = |value| KeyValue::explain(value, map.as_ref());
                (values.into_iter().map(explain).collect(), None)
            }
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        Ok(OverrideState {
            gpu: gpu.clone(),
            status: OverrideStatus::None,
            image,
            map,
            no_map_reason,
            key_values,
            key_error,
        })
    }

    /// Takes `image`, a firmware image file a user gave, for a GPU, and
    /// returns the override's state as [`Engine::override_state`] gives it
    /// afterwards. It writes nothing but the app's own copy of the image
    /// and its record ([`crate::ceiling::files`]).
    ///
    /// - An image that is empty, or longer than
    ///   [`FIRMWARE_IMAGE_MAX_BYTES`], is refused before the backend sees it
    ///   ([`CeilingError::Empty`], [`CeilingError::TooLarge`]).
    /// - The backend builds the map first. A backend that builds none at
    ///   all refuses the image ([`CeilingError::NotSupported`]), and so does
    ///   an image that is not this GPU's firmware
    ///   ([`CeilingError::ImageRefused`], with the backend's sentence).
    ///   Nothing is kept then, and an image held before stays as it was.
    /// - Every other outcome keeps the image, in place of the one held for
    ///   that GPU model: a map, and also an image that does not reconcile
    ///   today or could not be compared, because the driver may still hold
    ///   values from before it last loaded.
    /// - It is kept in the data folder, through the trust gate, when the
    ///   engine has a folder it writes. A folder that cannot be written is
    ///   [`CeilingError::NotKept`], and the image is then not held at all.
    ///   An engine without such a folder (direct mode, or no data folder)
    ///   holds the image in memory until it goes, and says so with
    ///   `stored: false`.
    ///
    /// When an image was kept, the baselines are looked at again at the
    /// next refresh without waiting for their usual pace: an untrusted
    /// baseline is taken again as soon as the image's map proves that the
    /// machine is at factory.
    pub fn put_firmware_image(
        &self,
        gpu: &GpuId,
        image: &[u8],
    ) -> Result<OverrideState, CeilingError> {
        let found = self.ceiling_gpu(gpu)?;
        if image.is_empty() {
            return Err(CeilingError::Empty);
        }
        if image.len() > FIRMWARE_IMAGE_MAX_BYTES {
            let (bytes, max) = (image.len(), FIRMWARE_IMAGE_MAX_BYTES);
            return Err(CeilingError::TooLarge { bytes, max });
        }
        let backend: &dyn GpuBackend = found.backend.as_ref();
        match backend.build_power_map(gpu, image) {
            Err(MapError::NotSupported(why)) => return Err(CeilingError::NotSupported(why)),
            Err(refused) if refused.refuses_image() => {
                return Err(CeilingError::ImageRefused(refused.to_string()))
            }
            Ok(_) | Err(_) => {}
        }
        let Some(model) = found.identity.pci.as_ref() else {
            return Err(CeilingError::NotSupported(format!(
                "the PCI ids of {gpu} are not known, so a firmware image cannot be kept for its \
                 model"
            )));
        };
        self.images.keep(self.store.as_ref(), self.writes, model, image)?;
        self.live().look_now = true;
        self.override_state(gpu)
    }

    /// Works out what `request` would write on `gpu`. Reads only: it takes
    /// the override's state as [`Engine::override_state`] gives it now (a
    /// fresh map from the image held, in memory or stored, and a fresh read
    /// of the key), and asks the GPU's backend to encode the values
    /// ([`gt_core::GpuBackend::encode_override_values`]), which is pure.
    /// Nothing is written and nothing is kept. The rules are in
    /// [`crate::ceiling::plan`].
    ///
    /// A GPU the engine does not know is [`PlanError::UnknownGpu`]; a
    /// request that is neither the proof nor ceilings is
    /// [`PlanError::Invalid`], before anything is read.
    pub fn plan_override(
        &self,
        gpu: &GpuId,
        request: &OverrideRequest,
    ) -> Result<OverridePlan, PlanError> {
        let found = self.ceiling_gpu(gpu).map_err(|_| PlanError::UnknownGpu(gpu.clone()))?;
        request.check_shape().map_err(|error| PlanError::Invalid(error.to_string()))?;
        let state = self.override_state(gpu).map_err(|error| match error {
            CeilingError::UnknownGpu(gpu) => PlanError::UnknownGpu(gpu),
            other => PlanError::Invalid(other.to_string()),
        })?;
        let gates = Gates {
            proof_passed: self.proof_passed(gpu),
            unvalidated_allowed: self.unvalidated_overrides_allowed(),
        };
        let backend: &dyn GpuBackend = found.backend.as_ref();
        plan::plan(&state, request, gates, |map, changes| {
            backend.encode_override_values(gpu, map, changes)
        })
    }

    /// Whether a proof has passed for `gpu`: its model, firmware version and
    /// driver branch. Always no in this build: the record of passed proofs
    /// comes with the part that writes.
    fn proof_passed(&self, gpu: &GpuId) -> bool {
        let _ = gpu;
        false
    }

    /// Whether "allow unvalidated overrides" is switched on for this
    /// machine. Always no in this build: the switch comes with the part
    /// that writes.
    fn unvalidated_overrides_allowed(&self) -> bool {
        false
    }
}
