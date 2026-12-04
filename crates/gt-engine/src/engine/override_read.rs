//! The engine's read of the firmware image from the driver, on request
//! ("The service reads the firmware image itself" in `docs/ARCHITECTURE.md`).
//! It writes nothing but what taking an image writes: the app's own copy of
//! the image and its record ([`crate::ceiling::files`]). It sets nothing in
//! the driver; the read itself wakes a sleeping GPU, which is why nothing
//! but a client's request makes it.

use gt_core::{GpuBackend, GpuId, ImageSource, OverrideState};

use super::{Engine, EngineGpu};
use crate::ceiling::{image_read, journal, CeilingError, Held};

/// What [`Engine::read_firmware_image`] came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirmwareRead {
    /// True when an image was read from the driver and kept by this call;
    /// false when a usable image was already held and nothing was read.
    pub read: bool,
    /// The override's state afterwards, as [`Engine::override_state`] gives
    /// it.
    pub state: OverrideState,
}

impl Engine {
    /// Reads the firmware image of `gpu` from the driver and keeps it, when
    /// a client asks for it. In this order:
    ///
    /// 1. The GPU is known ([`CeilingError::UnknownGpu`]); its PCI ids are
    ///    known and its backend can read the image at all, which the backend
    ///    answers without calling the driver ([`CeilingError::CannotReadImage`]).
    /// 2. *Not in place of a usable image* (rule 3): when an image is held
    ///    that the backend does not refuse as another GPU's or another
    ///    firmware version's, nothing is read, and the answer is the state as
    ///    it is with `read: false`, also when that image does not reconcile
    ///    today.
    /// 3. *Only what can be the factory image* (rule 2): the key, read now,
    ///    holds no override value and could be read, and the override's
    ///    status is none of `written`, `on_trial`, `kept`, `removal_pending`,
    ///    `removed_externally` and `unknown`; otherwise
    ///    [`CeilingError::ReadRefused`], each with its sentence.
    /// 4. The read ([`GpuBackend::read_firmware_image`]). A failure is
    ///    [`CeilingError::ReadFailed`], with a sentence that ends in the
    ///    file.
    /// 5. The key is read again. An image that arrived beside values, or
    ///    when the key could not be read again, is dropped
    ///    ([`CeilingError::ReadRefused`]).
    /// 6. From here exactly what [`Engine::put_firmware_image`] does (the
    ///    size limits, the backend's refusal, the keeping, `look_now` and the
    ///    `override` event), with the image recorded as the driver's.
    ///
    /// One operation of the override runs at a time: the override journal's
    /// lock is held from the first read of the state to the end, as for an
    /// apply, a removal or a keep, so no override is written or removed
    /// between the checks and the keeping.
    pub fn read_firmware_image(&self, gpu: &GpuId) -> Result<FirmwareRead, CeilingError> {
        let found = self.ceiling_gpu(gpu)?;
        if let Some(why) = self.image_read_unavailable(found) {
            return Err(CeilingError::CannotReadImage(why));
        }
        let _one = journal::lock();
        if self.usable_image_held(found) {
            let state = self.override_view(found).state;
            return Ok(FirmwareRead { read: false, state });
        }
        let view = self.override_view(found);
        if let Some(why) = image_read::refusal(view.state.status, &view.key) {
            return Err(CeilingError::ReadRefused(why));
        }
        let backend: &dyn GpuBackend = found.backend.as_ref();
        let image = backend
            .read_firmware_image(gpu)
            .map_err(|error| CeilingError::ReadFailed(image_read::failed(&error.to_string())))?;
        let key = backend.read_override_values(gpu).map_err(|error| error.to_string());
        if let Some(why) = image_read::after_read(&key) {
            return Err(CeilingError::ReadRefused(why));
        }
        let state = self.take_image(found, &image, ImageSource::Driver)?;
        Ok(FirmwareRead { read: true, state })
    }

    /// Whether an image is held for `found` that may be used in place of a
    /// read: one is held and used, and the backend does not refuse it as
    /// another GPU's or another firmware version's
    /// ([`gt_core::MapError::refuses_image`]). An image that does not
    /// reconcile today, or could not be compared, counts as usable (rule 3).
    /// Read-only: it reads the image and asks the backend for a map.
    fn usable_image_held(&self, found: &EngineGpu) -> bool {
        let held = self.images.held(self.store.as_ref(), found.identity.pci.as_ref());
        let Held::Image { bytes, .. } = held else { return false };
        let backend: &dyn GpuBackend = found.backend.as_ref();
        match backend.build_power_map(&found.identity.id, &bytes) {
            Ok(_) => true,
            Err(refused) => !refused.refuses_image(),
        }
    }
}
