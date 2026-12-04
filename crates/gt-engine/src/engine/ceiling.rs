//! The engine's calls for the power-ceiling override that write nothing to
//! the registry: its state, taking a firmware image, and the plan of a
//! request. Apply and removal are in `override_write`.
//!
//! These are thin: the rules about keeping an image are in
//! [`crate::ceiling`], those of a plan in [`crate::ceiling::plan`], those
//! of the state in `crate::ceiling::state`, and what an image holds is the
//! backend's business. No call here writes to hardware, the driver or the
//! registry; taking an image writes the app's own copy of it and nothing
//! else, and the other two write nothing.

use gt_core::{
    GpuBackend, GpuId, ImageRead, ImageSource, KeyValue, MapError, MapFieldKind, OverridePlan,
    OverrideRequest, OverrideState, OverrideStatus, OverrideValue, PlannedValue, ProofRecord,
    FIRMWARE_IMAGE_MAX_BYTES,
};

use super::{Engine, EngineGpu};
use crate::tuning::Raised;
use crate::ceiling::at_start::{driver_holds, DriverHolds};
use crate::ceiling::plan::{self, Gates, PlanError};
use crate::ceiling::{
    image_read, journal, proofs, state, CeilingError, Held, OverrideJournal, ProofKey, NO_IMAGE,
};

/// The override's state with what it was worked out from: the journal as
/// it was read (`None` when there is none, or it could not be read), the
/// key as it was read, and why the status is `unknown`, when it is.
pub(super) struct OverrideView {
    pub state: OverrideState,
    pub journal: Option<OverrideJournal>,
    pub key: Result<Vec<OverrideValue>, String>,
    pub unknown: Option<String>,
}

/// What is said when a backend gave no map and no reason either.
const NO_REASON: &str = "the GPU's backend built no map and gave no reason";

impl Engine {
    pub(super) fn ceiling_gpu(&self, gpu: &GpuId) -> Result<&EngineGpu, CeilingError> {
        let found = self.gpus.iter().find(|candidate| &candidate.identity.id == gpu);
        found.ok_or_else(|| CeilingError::UnknownGpu(gpu.clone()))
    }

    /// The state of the power-ceiling override on a GPU, from a fresh read
    /// for this call. Read-only: it reads the firmware image the app keeps,
    /// the override journal, and asks the GPU's backend. For a GPU the
    /// engine does not know it fails with [`CeilingError::UnknownGpu`];
    /// otherwise it always answers:
    ///
    /// - `status` and `own` come from the override journal of the GPU (in
    ///   the data folder; an engine without one has none) and the key: see
    ///   [`crate::ceiling::state`]. `own` is there exactly while the status
    ///   is `written`, `on_trial` or `kept`, with `restart_needed` true while the driver has
    ///   not loaded the values yet: from what it reports of every maximum they touch (the
    ///   factory value: not loaded; the planned one: loaded), and, when that tells nothing,
    ///   while this is the run of Windows they were written in.
    /// - `reload_begun_at_unix_s` is when a reload of the graphics driver that this app
    ///   began is under way, from the override journal's record of it.
    /// - `keep_possible_in_s` is, for an override on trial (not the proof) inside the two
    ///   minutes after such a reload, how many of them are left as the watch counts them:
    ///   what `keep_override` waits for, and what the guard settles after.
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
    ///   the map when there is one, and marked `own` when an open override
    ///   journal names it with exactly those bytes. When they cannot be read
    ///   (a backend with no such key answers "not supported") there are
    ///   none, and `key_error` is the backend's sentence.
    /// - `check` is the check after the driver loaded of the journal that is
    ///   there, open or closed; `proof` is the record of the proof for the
    ///   GPU's model, firmware version and driver branch; a passed one only
    ///   while the image held is the one it proved.
    /// - After any deletion of this app's values in a run of Windows in which
    ///   the driver may have loaded them, the status is `removal_pending`
    ///   until Windows starts again: that is how a client learns that a
    ///   restart is needed.
    /// - `image_read` says whether [`Engine::read_firmware_image`] may be
    ///   asked for now, and why not: possible exactly when the GPU's PCI ids
    ///   are known, its backend can read the image at all (a lookup, no call
    ///   into the driver) and nothing in the key or the status stands in the
    ///   way ([`crate::ceiling::image_read::refusal`]), from the key and the
    ///   status read above. It does not say whether the read is needed: it
    ///   is also possible while a usable image is held. No call into the
    ///   driver is made for it.
    pub fn override_state(&self, gpu: &GpuId) -> Result<OverrideState, CeilingError> {
        let found = self.ceiling_gpu(gpu)?;
        Ok(self.override_view(found).state)
    }

    /// The override journal of `gpu`, read now: `None` when the engine has
    /// no data folder, or the folder holds none for the GPU. Read-only.
    pub(super) fn override_journal(&self, gpu: &GpuId) -> Result<Option<OverrideJournal>, String> {
        match &self.store {
            None => Ok(None),
            Some((dir, trust)) => journal::load(dir, trust, gpu).map_err(|error| error.to_string()),
        }
    }

    /// The maxima a ceiling of this app's in force wrote on `found`: the
    /// maximum fields among the values of its override journal, when that
    /// journal is of ceilings (not the proof) and the override is `on_trial`
    /// or `kept` (judged from the journal, the key and the run of Windows,
    /// as [`Engine::override_state`] judges it). Empty otherwise, and when
    /// the journal or the key cannot be read (fail closed). Read-only: it
    /// reads the override journal and asks the GPU's backend for the key.
    pub(super) fn raised_ceilings(&self, found: &EngineGpu) -> Vec<Raised> {
        let gpu = &found.identity.id;
        let Ok(Some(entry)) = self.override_journal(gpu) else { return Vec::new() };
        if entry.proof || !entry.on_trial() {
            return Vec::new();
        }
        let backend: &dyn GpuBackend = found.backend.as_ref();
        let key = backend.read_override_values(gpu).map_err(|error| error.to_string());
        let judged = state::judge(&Ok(Some(entry.clone())), &key, (self.boot_session)());
        if !matches!(judged.status, OverrideStatus::OnTrial | OverrideStatus::Kept) {
            return Vec::new();
        }
        let maximum = |value: &&PlannedValue| value.touches.field == MapFieldKind::Maximum;
        let raised = |value: &PlannedValue| Raised {
            role: value.touches.role,
            unit: value.touches.unit,
            max: value.value,
            factory: value.touches.factory,
        };
        entry.written.iter().filter(maximum).map(raised).collect()
    }

    /// The override's state on `found` with what it was worked out from,
    /// from a fresh read. Read-only.
    pub(super) fn override_view(&self, found: &EngineGpu) -> OverrideView {
        let gpu = &found.identity.id;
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
        let key = backend.read_override_values(gpu).map_err(|error| error.to_string());
        let journal = self.override_journal(gpu);
        // Whether the driver has loaded the values, from what it reports,
        // while they are meant to be in the key.
        let loaded = match journal.as_ref().ok().and_then(Option::as_ref) {
            Some(entry) if entry.is_written() => match self.driver_report(found, entry) {
                DriverHolds::Planned => Some(true),
                DriverHolds::Factory => Some(false),
                DriverHolds::Other(_) | DriverHolds::Unread(_) => None,
            },
            _ => None,
        };
        let judged = state::judge_loaded(&journal, &key, (self.boot_session)(), loaded);
        let journal = journal.ok().flatten();
        let reload_begun_at_unix_s = journal
            .as_ref()
            .and_then(OverrideJournal::reload_under_way)
            .map(|record| record.begun_at_unix_s);
        let explain = |value: &OverrideValue| KeyValue::explain(value.clone(), map.as_ref());
        let mut key_values: Vec<KeyValue> =
            key.as_ref().map(|values| values.iter().map(explain).collect()).unwrap_or_default();
        state::mark_own(&mut key_values, journal.as_ref());
        // The entry of a removal of somebody else's values keeps what was
        // found after the driver loaded again in its `check`; it is not a
        // check of this app's values.
        let foreign = journal.as_ref().filter(|entry| entry.is_foreign_removal());
        let foreign_removed = foreign.map(|entry| state::foreign_removed(entry, judged.status));
        let check = match foreign {
            Some(_) => None,
            None => journal.as_ref().and_then(|journal| journal.check.clone()),
        };
        let held = image.as_ref().map(|info| proofs::HeldImage {
            sha256: info.sha256.as_str(),
            taken_at_unix_s: info.taken_at_unix_s,
        });
        // A record that cannot be read shows no record here (the wire has
        // no place for why); every plan says why it is blocked.
        let proof = self.proof_record_for(found, held).ok().flatten();
        // The proof is never kept, so nothing waits for Keep there.
        let keep_possible_in_s = journal
            .as_ref()
            .filter(|entry| judged.status == OverrideStatus::OnTrial && !entry.proof)
            .and_then(|entry| self.keep_wait(entry))
            .and_then(|wait| wait.seconds_left());
        // From what was read above and a lookup in the backend: no call
        // into the driver is made for it.
        let reason = self
            .image_read_unavailable(found)
            .or_else(|| image_read::refusal(judged.status, &key));
        let image_read = reason.map_or_else(ImageRead::possible, ImageRead::not_possible);
        let state = OverrideState {
            gpu: gpu.clone(),
            status: judged.status,
            image,
            map,
            no_map_reason,
            key_values,
            key_error: key.as_ref().err().cloned(),
            own: judged.own,
            check,
            proof,
            reload_begun_at_unix_s,
            keep_possible_in_s,
            foreign_removed,
            image_read,
        };
        OverrideView { state, journal, key, unknown: judged.unknown }
    }

    /// Why the firmware image cannot be read from the driver for `found` at
    /// all, whatever the override's state: its PCI ids are not known (no
    /// model to keep an image for), or its backend has no such read. `None`
    /// when it can. Calls nothing in the driver: the backend only looks its
    /// call up ([`GpuBackend::can_read_firmware_image`]).
    pub(super) fn image_read_unavailable(&self, found: &EngineGpu) -> Option<String> {
        if found.identity.pci.is_none() {
            return Some(image_read::no_model(found.identity.id.as_str()));
        }
        let backend: &dyn GpuBackend = found.backend.as_ref();
        let can = backend.can_read_firmware_image(&found.identity.id);
        can.err().map(|why| image_read::cannot_read(&why.to_string()))
    }

    /// What the driver of `found` reports now of the values `journal`
    /// names ([`crate::ceiling::at_start::driver_holds`]). Read-only: it
    /// reads the power policies, and, for a journal whose values are no
    /// longer meant to be in the key, the key: a value somebody else holds
    /// under one of its names is left out ([`OverrideJournal::without_theirs`]),
    /// since what the driver reports of that field is not about this app's
    /// values (the rest of a partly removed override).
    pub(super) fn driver_report(&self, found: &EngineGpu, journal: &OverrideJournal) -> DriverHolds {
        let backend: &dyn GpuBackend = found.backend.as_ref();
        if !journal.is_written() {
            if let Ok(key) = backend.read_override_values(&found.identity.id) {
                return self.driver_report_without_theirs(found, journal, &key);
            }
        }
        self.driver_report_of(found, journal)
    }

    /// [`Engine::driver_report_of`] for `journal` without the values
    /// somebody else holds under its names in `key` now. When that leaves
    /// none, the answer is not known ([`DriverHolds::Unread`], with the
    /// names): what the driver reports of those fields tells nothing about
    /// what it loaded from this app's values, so nothing may be settled as
    /// "at factory" on it. While one is left it is judged: the driver loads
    /// all of a journal's values together. Read-only.
    pub(super) fn driver_report_without_theirs(
        &self,
        found: &EngineGpu,
        journal: &OverrideJournal,
        key: &[OverrideValue],
    ) -> DriverHolds {
        let ours = journal.without_theirs(key);
        if ours.written.is_empty() && !journal.written.is_empty() {
            let names: Vec<&str> = journal.written.iter().map(|value| value.name.as_str()).collect();
            return DriverHolds::Unread(format!(
                "somebody else holds a value under every name GPUTuner wrote ({}) now, so what the \
                 driver reports of those fields does not tell whether it still holds what it \
                 loaded from GPUTuner's",
                names.join(", ")
            ));
        }
        self.driver_report_of(found, &ours)
    }

    /// [`Engine::driver_report`] for exactly the values `journal` names.
    pub(super) fn driver_report_of(&self, found: &EngineGpu, journal: &OverrideJournal) -> DriverHolds {
        let backend: &dyn GpuBackend = found.backend.as_ref();
        let power = backend.read_power(&found.identity.id);
        if power.value.policies.is_empty() {
            let errors: Vec<String> = power.errors.iter().map(ToString::to_string).collect();
            let why = match errors.is_empty() {
                true => "the driver reported none".to_owned(),
                false => errors.join("; "),
            };
            return driver_holds(journal, Err(why));
        }
        driver_holds(journal, Ok(&power.value.policies))
    }

    /// Sends the `override` event ([`crate::EngineEvent::Override`]) with
    /// `now` to the engine's listeners, unless it is the same as `before`:
    /// the event goes out on every change of the override's state, and only
    /// then. `before` is `None` when the caller knows that something changed
    /// without having the state from before (an image taken).
    pub(super) fn tell_override(&self, before: Option<&OverrideState>, now: &OverrideState) {
        if before != Some(now) {
            self.events.publish_override(now);
        }
    }

    /// The override's state on `found` now, from a fresh read, sent to the
    /// listeners when it is not `before` ([`Engine::tell_override`]).
    /// Read-only but for the event.
    pub(super) fn override_after(&self, found: &EngineGpu, before: &OverrideState) -> OverrideState {
        let now = self.override_view(found).state;
        self.tell_override(Some(before), &now);
        now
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
    /// When an image was kept, the `override` event goes to the engine's
    /// listeners with the state afterwards, and the baselines are looked at
    /// again at the next refresh without waiting for their usual pace: an
    /// untrusted
    /// baseline is taken again as soon as the image's map proves that the
    /// machine is at factory.
    ///
    /// The image is recorded as a file's (`source: file`).
    pub fn put_firmware_image(
        &self,
        gpu: &GpuId,
        image: &[u8],
    ) -> Result<OverrideState, CeilingError> {
        let found = self.ceiling_gpu(gpu)?;
        self.take_image(found, image, ImageSource::File)
    }

    /// What [`Engine::put_firmware_image`] does once the GPU is found, for
    /// an image from `source`: the size limits, the backend's refusal, the
    /// keeping, `look_now` and the `override` event. Shared with
    /// [`Engine::read_firmware_image`], which takes what the driver handed
    /// over the same way.
    pub(super) fn take_image(
        &self,
        found: &EngineGpu,
        image: &[u8],
        source: ImageSource,
    ) -> Result<OverrideState, CeilingError> {
        let gpu = &found.identity.id;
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
        self.images.keep(self.store.as_ref(), self.writes, model, image, source)?;
        self.live().look_now = true;
        let state = self.override_view(found).state;
        // An image was taken: the state's `image` (and, with it, the map)
        // is that of the new image.
        self.tell_override(None, &state);
        Ok(state)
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
        let gates = self.plan_gates(gpu);
        let backend: &dyn GpuBackend = found.backend.as_ref();
        plan::plan(&state, request, gates, |map, changes| {
            backend.encode_override_values(gpu, map, changes)
        })
    }

    /// The key of the record of proofs for `found` as it is now: its PCI
    /// ids, the firmware version the driver reports and the driver branch,
    /// as last re-read. `None` when one of them is not known.
    pub(super) fn proof_key(&self, found: &EngineGpu) -> Option<ProofKey> {
        let identity = self.identity(&found.identity.id).unwrap_or_else(|| found.identity.clone());
        ProofKey::of(
            identity.pci.as_ref(),
            identity.vbios_version.as_deref(),
            identity.driver.branch.as_deref(),
        )
    }

    /// The outcome of the proof on `found`'s model, firmware version and
    /// driver branch, from the record of proofs in the data folder, read
    /// now. `Ok(None)` when none was recorded (the file is not there, or
    /// holds nothing for the key), when the engine has no data folder, and
    /// when the identity is not wholly known. A record that is there and
    /// cannot be read is `Err` with why: it may hold a failed proof, so it
    /// is never taken for "no record" ([`Engine::plan_gates`] blocks every
    /// plan on it). A passed proof is there only for the firmware image it
    /// proved: the one held now, `held` (`None`: none is held;
    /// [`proofs::Proofs::get`]). Read-only.
    pub(super) fn proof_record_for(
        &self,
        found: &EngineGpu,
        held: Option<proofs::HeldImage<'_>>,
    ) -> Result<Option<ProofRecord>, String> {
        let Some((dir, trust)) = self.store.as_ref() else { return Ok(None) };
        let Some(key) = self.proof_key(found) else { return Ok(None) };
        let all = proofs::load(dir, trust).map_err(|error| error.to_string())?;
        Ok(all.get(&key, held).cloned())
    }

    /// The SHA-256 of the firmware image held for `found` now and when it
    /// was taken, when one is held and used. Read-only.
    pub(super) fn held_image(&self, found: &EngineGpu) -> Option<(String, u64)> {
        match self.images.held(self.store.as_ref(), found.identity.pci.as_ref()) {
            Held::Image { info, .. } => Some((info.sha256, info.taken_at_unix_s)),
            Held::None | Held::NotUsed(_) => None,
        }
    }

    /// Whether a proof has passed for `gpu`: its model, firmware version and
    /// driver branch, as the record of proofs says, for the firmware image
    /// held now ([`Engine::proof_record_for`]). `Err` with why when the
    /// record cannot be read: then nothing is known, neither a pass nor a
    /// failure.
    pub(super) fn proof_passed(&self, gpu: &GpuId) -> Result<bool, String> {
        let Ok(found) = self.ceiling_gpu(gpu) else { return Ok(false) };
        let image = self.held_image(found);
        let held = image.as_ref().map(|(sha256, taken_at_unix_s)| proofs::HeldImage {
            sha256: sha256.as_str(),
            taken_at_unix_s: *taken_at_unix_s,
        });
        Ok(self.proof_record_for(found, held)?.is_some_and(|record| record.passed))
    }

    /// What a plan of `gpu` asks besides the state, read now: whether a
    /// proof has passed, or why the record of proofs cannot be read; whether "allow unvalidated overrides" is switched
    /// on for this machine ([`Engine::set_allow_unvalidated_overrides`]; off,
    /// every ceiling is blocked by `unvalidated_not_allowed`, and the proof
    /// needs no switch); and what the soft limit `adapter_rating` is worked
    /// out from: the adapter rating stored in the machine settings, the
    /// adapter budget's numbers from memory (the user's own limit, the
    /// reserve, the most the CPU package has drawn since the service
    /// started), and, on a machine
    /// with more than one GPU, the other GPUs' highest power limits, for
    /// which their controls are read. Read-only.
    pub(super) fn plan_gates(&self, gpu: &GpuId) -> Gates {
        let settings = self.settings();
        let numbers = self.tuning.budget.fit_figures();
        let (other_gpus_mw, other_gpu_unknown) = self.other_gpus_highest(gpu);
        let proof = self.proof_passed(gpu);
        Gates {
            proof_passed: proof.as_ref().is_ok_and(|passed| *passed),
            proof_unread: proof.err(),
            unvalidated_allowed: settings.allow_unvalidated_overrides,
            adapter: plan::AdapterFigures {
                rating_mw: settings.adapter_rating_mw,
                own_limit_mw: numbers.own_limit_mw,
                reserve_mw: numbers.reserve_mw,
                cpu_most_mw: numbers.cpu_most_mw,
                other_gpus_mw,
                other_gpu_unknown,
            },
        }
    }
}
