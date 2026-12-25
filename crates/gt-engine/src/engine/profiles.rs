//! The engine's profile calls: the stored profiles, storing and deleting
//! one, applying one, keeping the one that is applied, and start-up apply.
//!
//! These are thin: each hands the GPU and the engine's data folder to
//! [`crate::profiles`] and [`crate::tuning`], where the rules are. Only
//! `apply_profile` and `start_up_apply` write to hardware, and they do it
//! through the same apply as values named by hand.

use std::sync::Arc;
use std::time::Duration;

use gt_core::{Applied, GpuId, Profile, ProfileDraft, Supply, TuningState};

use super::{Engine, EngineGpu};
use crate::profiles::{DraftGpu, ProfileError, ProfilesUnreadable, Settle};
use crate::sampler::SampleEvent;
use crate::tuning::TuningError;

/// How much longer than the driver Windows may take to say that the machine
/// was unplugged or plugged in. The engine's own tests do not wait.
const SUPPLY_NOTICE: Duration = if cfg!(test) { Duration::ZERO } else { Duration::from_secs(1) };
/// How often Windows is asked in that time.
const SUPPLY_POLL: Duration = Duration::from_millis(100);

/// Where the engine learns which run of Windows this is: a value that stays
/// the same until Windows starts anew, or `None` when it cannot be told.
/// The engine reads `gt_platform::process::boot_session_marker` unless it
/// is given another source ([`Engine::set_boot_session_source`]).
pub type BootSessionSource = Arc<dyn Fn() -> Option<u64> + Send + Sync>;

impl Engine {
    /// Makes the engine ask `source` which run of Windows this is, in place
    /// of the creation time of the Windows System process. For tests of
    /// start-up apply and the boot guard; the service never calls it.
    pub fn set_boot_session_source(&mut self, source: BootSessionSource) {
        self.boot_session = source;
    }

    /// Every stored profile, of every GPU model, oldest first. From memory:
    /// no file and no hardware is read. Empty when the engine has no data
    /// folder, and when the profiles file cannot be read
    /// ([`Engine::profiles_unreadable`] then says why).
    pub fn profiles(&self) -> Vec<Profile> {
        self.tuning.profiles.list()
    }

    /// Why the stored profiles are not known, when the profiles file could
    /// not be read; `None` when it was read, or there is none. An engine
    /// that only reads and runs without administrator rights cannot open
    /// the file: the reason then says so
    /// (`needs_administrator_rights`), and the profiles are to be had
    /// through the service.
    pub fn profiles_unreadable(&self) -> Option<ProfilesUnreadable> {
        self.tuning.profiles.unreadable()
    }

    /// Stores `draft` and returns the profile as it is stored: a new
    /// profile, with a new id, when the draft names no id; a change to the
    /// profile it names otherwise. Writes the profiles file and nothing
    /// else; the only time hardware is touched is a read of the ranges the
    /// GPU reports, when the values are new.
    ///
    /// The rules ("Profiles" in the contract):
    ///
    /// - a new profile names the GPU whose model it is for; a change may
    ///   name a GPU, which must then be of the profile's model
    ///   ([`ProfileError::GpuMismatch`]);
    /// - the name is 1 to 64 characters once trimmed, and unique among the
    ///   profiles of one GPU model without regard to case; there are at
    ///   most 64 profiles; a profile sets at least one value
    ///   ([`ProfileError::Invalid`]);
    /// - new values are checked the way an apply checks them, against the
    ///   ranges a GPU of that model reports now
    ///   ([`ProfileError::OutOfRange`], or [`ProfileError::NotAvailable`]
    ///   when they cannot be checked here);
    /// - changed values make the profile `untested` again, and what is
    ///   applied from it, if anything, no longer counts as that profile (the
    ///   tuning state then names no profile, and its source is `manual`); a
    ///   new name or a new mark changes neither;
    /// - "apply at start" is refused on values that could make the GPU
    ///   unstable, and marking one profile clears the mark on every other
    ///   profile of that GPU model.
    ///
    /// Without a data folder this engine writes, profiles cannot be stored
    /// ([`ProfileError::NotAvailable`]). The listeners are told the new
    /// list.
    ///
    /// The draft is taken as from a client with the `tune` level: see
    /// [`Engine::put_profile_as`].
    pub fn put_profile(&self, draft: &ProfileDraft) -> Result<Profile, ProfileError> {
        self.put_profile_as(draft, crate::ApplyLevel::Tune)
    }

    /// [`Engine::put_profile`] for a client with `level`, as the service
    /// decided it from the client's token. It matters for one thing only: a
    /// profile that holds a value above its control's factory maximum may be
    /// marked "apply at start" only by a client with
    /// [`crate::ApplyLevel::Override`] ([`ProfileError::NeedsOverride`],
    /// `access_denied` on the wire), and only once it is `kept`
    /// ([`ProfileError::Invalid`], with a sentence that says it has to be
    /// applied and kept first). The mark records the level, and the start-up
    /// apply is made with it. Changed values lose such a mark, as they make
    /// the profile `untested`. A mark that was made with `override` stays
    /// through a change that keeps the values, whoever makes it.
    pub fn put_profile_as(
        &self,
        draft: &ProfileDraft,
        level: crate::ApplyLevel,
    ) -> Result<Profile, ProfileError> {
        let named = match &draft.gpu {
            Some(id) => {
                let found = self.gpus.iter().find(|gpu| &gpu.identity.id == id);
                Some(found.ok_or_else(|| ProfileError::UnknownGpu(id.clone()))?)
            }
            None => None,
        };
        let gpu = named.map(|found| DraftGpu {
            id: found.identity.id.clone(),
            pci: found.identity.pci,
        });
        // The GPU whose ranges the values are checked against: the one the
        // draft names, or else the first of the profile's model.
        let of_model = |model: &gt_core::PciIds| {
            let is = |gpu: &&EngineGpu| gpu.identity.pci.as_ref() == Some(model);
            let found = named.filter(is).or_else(|| self.gpus.iter().find(is))?;
            Some(self.tuning_target(found))
        };
        self.tuning.put_profile(&self.tuning_home(), draft, gpu.as_ref(), of_model, level)
    }

    /// Deletes the profile with the id `id` and returns what it was.
    /// Refused while what is applied to a GPU came from it: put that back,
    /// or apply something else, first ([`ProfileError::NotAvailable`]).
    /// Writes the profiles file and nothing else.
    pub fn delete_profile(&self, id: &str) -> Result<Profile, ProfileError> {
        self.tuning.delete_profile(&self.tuning_home(), id)
    }

    /// Applies the stored profile `id` to `gpu`. **Writes to hardware**,
    /// through the same apply as [`Engine::apply`], with the source
    /// `profile` and the profile's id in the journal entry and in the
    /// tuning state.
    ///
    /// A profile is applied only to a GPU of the model it was made for
    /// ([`TuningError::GpuMismatch`]); an id that names no profile is
    /// [`TuningError::NoSuchProfile`]. When the values read back, a profile
    /// that is not kept is on trial, and a kept one stays kept. A profile
    /// that was on trial on this GPU before, and is replaced, is untested
    /// again.
    ///
    /// `level` is the access level of the client, as for [`Engine::apply`]:
    /// a profile that holds a value above its control's factory maximum is
    /// applied only with [`crate::ApplyLevel::Override`], and only within
    /// the ceiling in force.
    pub fn apply_profile(
        &self,
        gpu: &GpuId,
        id: &str,
        level: crate::ApplyLevel,
    ) -> Result<Applied, TuningError> {
        let found = self.tuning_gpu_to_write(gpu)?;
        self.tuning.apply_profile(&self.tuning_home(), || self.tuning_target(found), id, level)
    }

    /// Marks the profile that is applied to `gpu` as kept: the user
    /// confirms it after using it. Returns the profile and the tuning state
    /// of the GPU, which names it. Writes the profiles file and nothing
    /// else.
    ///
    /// With nothing applied, with values applied by hand, with a profile
    /// that is neither on trial nor kept, and while what is applied is not
    /// known, it is refused with [`TuningError::NotAvailable`] and a
    /// sentence that says which.
    pub fn keep(&self, gpu: &GpuId) -> Result<(Profile, TuningState), TuningError> {
        self.tuning_gpu(gpu)?;
        self.tuning.keep(&self.tuning_home(), gpu)
    }

    /// Applies, to each GPU, the profile of its model that is marked "apply
    /// at start". **Writes to hardware**, through the same apply as
    /// everything else, with the source `start_up`. Returns plain lines for
    /// the service log, one per decision. To be called by the service once,
    /// after [`Engine::recover_tuning_at_start`], on its first engine; it
    /// never waits on a client.
    ///
    /// A profile is applied only when it is `kept` and every value in it is
    /// of the kind that cannot make the GPU unstable, and only behind the
    /// boot guard, whose record (`start-apply.json` in the data folder) is
    /// written and flushed before the apply:
    ///
    /// - when this run of Windows cannot be told from the last one, nothing
    ///   is applied;
    /// - a record still "in progress" from another run of Windows means the
    ///   last start-up apply may have brought the machine down: nothing is
    ///   applied to that GPU, the profile becomes `suspect`, and the record
    ///   is cleared;
    /// - a record from this run of Windows, in any phase, means the apply
    ///   was already attempted: it is not repeated. One still "in
    ///   progress" was left by a service that ended inside the two minutes
    ///   while Windows ran on: it is settled as stopped when this start's
    ///   recovery found its journal entry, or taken up again for two
    ///   minutes when the journal still holds its values, so that the boot
    ///   guard does not trip on it at the next start of Windows;
    /// - otherwise the record is written "in progress", and the profile is
    ///   applied. An apply that fails clears the record and leaves the
    ///   profile kept; the incident is recorded.
    ///
    /// Nothing is applied on top of values that are already applied, or
    /// whose fate is not known.
    ///
    /// A profile that holds a value above its control's factory maximum is
    /// applied as well (slice 6, part (b)), by the same apply, with the
    /// level its mark was made with, `override`, and only while the
    /// power-ceiling override on that GPU is `on_trial` or `kept` at that
    /// moment; on a machine with a platform controller that writes the
    /// controller's GPU target first, then the policy's limit. Otherwise it
    /// is passed over with a line that says why, and the profile and its
    /// mark stay as they are. The service calls this after the override's
    /// decisions at start and the hold, so the order is the contract's: the
    /// decisions, then the boot guard, then the apply. Such an apply is
    /// watched by the safeguard: the boot guard sets it aside when it does
    /// not survive its two minutes, or when its record is found "in
    /// progress" at a later start of Windows (the profile becomes `suspect`
    /// and loses its mark, and the incident is `set_aside`).
    pub fn start_up_apply(&self) -> Vec<String> {
        if self.is_closed() {
            return Vec::new();
        }
        let session = (self.boot_session)();
        let targets = || self.gpus.iter().map(|gpu| self.tuning_target(gpu)).collect();
        let ceiling_now = |gpu: &GpuId| self.ceiling_in_force_now(gpu);
        // What cannot be told counts as mains.
        let now = self.system_source.read(crate::engine::unix_now_ms()).ok();
        let supply = now.and_then(|sample| Supply::of(sample.on_ac)).unwrap_or(Supply::Mains);
        let home = self.tuning_home();
        self.tuning.start_up_apply(&home, session, supply, self.replaces, targets, &ceiling_now)
    }

    /// Tells the engine that an update has put this service in the place of
    /// the one that ran in `process`: the start-up apply then begins with
    /// what that one had applied ("What was applied before an update is
    /// applied again" in the contract).
    pub fn set_replaces(&mut self, process: u32) {
        self.replaces = Some(process);
    }

    /// Notes what is applied, for the service an update puts in the place
    /// of this one, which runs in `process`. To be called at a stop that
    /// was asked for, before anything is put back. Writes a file of the
    /// data folder and never hardware. Returns a line for the log when that
    /// failed.
    pub fn note_applied_at_stop(&self, process: u32) -> Option<String> {
        self.tuning.note_applied(&self.tuning_home(), process, (self.boot_session)())
    }

    /// Takes a sample of the machine's, for the supply the profiles follow
    /// ([`Engine::follow_supply`]); of a GPU's sample what it draws is
    /// noted, for the moment the machine goes on battery. In memory only.
    pub fn supply_sample(&self, event: &SampleEvent) {
        let now = self.tuning.awake_ms();
        let sample = match event {
            SampleEvent::System { sample } => sample,
            SampleEvent::Gpu { gpu, sample } => {
                return self.tuning.sharing.drew(gpu, sample.power_mw, now);
            }
        };
        let gpus = || self.gpus.iter().map(|gpu| gpu.identity.id.clone()).collect();
        let supply = Supply::of(sample.on_ac);
        self.tuning.sharing.supply(supply, now);
        self.tuning.switching.saw(supply, now, gpus);
    }

    /// Asks Windows what feeds the machine and notes a change of it, for the
    /// power limit the driver lets go of then
    /// ([`Engine::check_applied_logged`]). To be called several times a
    /// second: a plug that is only touched is over before the next sample.
    /// Only reads.
    pub fn look_at_supply(&self) {
        let supply = Supply::of(self.system_source.on_mains());
        self.tuning.sharing.supply(supply, self.tuning.awake_ms());
    }

    /// Whether the driver may be sharing the power out anew, so that the
    /// power limit of `gpu` it let go of is no loss. The driver was a tenth
    /// of a second ahead of Windows with it, so where Windows says nothing
    /// yet it is asked for up to [`SUPPLY_NOTICE`] longer.
    pub(super) fn shares_power_anew(&self, gpu: &GpuId) -> bool {
        let mut waited = Duration::ZERO;
        loop {
            self.look_at_supply();
            if self.tuning.sharing.anew(gpu, self.tuning.awake_ms()) {
                return true;
            }
            if waited >= SUPPLY_NOTICE {
                return false;
            }
            std::thread::sleep(SUPPLY_POLL);
            waited += SUPPLY_POLL;
        }
    }

    /// Whether the supply has changed and a GPU's profile has not followed
    /// yet. From memory.
    pub fn supply_changed(&self) -> bool {
        self.tuning.switching.due().is_some()
    }

    /// Has the profiles follow the supply, once it has changed for good: the
    /// one marked for the new supply takes the place of what is applied, or
    /// one that is marked for the other alone is put back ("A profile for
    /// each power source" in the contract). **Writes to hardware.** A GPU
    /// that is left alone, and one on which something is under way, waits.
    /// Returns the lines for the log.
    pub fn follow_supply(&self) -> Vec<String> {
        let Some((supply, due)) = self.tuning.switching.due() else { return Vec::new() };
        let mut lines = Vec::new();
        for gpu in self.gpus.iter().filter(|gpu| due.contains(&gpu.identity.id)) {
            if self.is_closed() {
                break;
            }
            if !self.gpu_state(&gpu.identity.id).may_be_asked() {
                continue;
            }
            let ceiling_now = |gpu: &GpuId| self.ceiling_in_force_now(gpu);
            let (home, session) = (self.tuning_home(), (self.boot_session)());
            let target = self.tuning_target(gpu);
            let followed = self.tuning.follow_supply(&home, target, supply, session, &ceiling_now);
            lines.extend(followed.unwrap_or_default());
        }
        lines
    }

    /// How many applies the service has made by itself in this run, at its
    /// start and since: each is owed a settling two minutes after it
    /// ([`Engine::settle_start_up_apply`]). From memory.
    pub fn automatic_applies_made(&self) -> u64 {
        self.tuning.start_up.made()
    }

    /// How many start-up applies of this run of the service are not
    /// settled yet: applied by [`Engine::start_up_apply`], and neither
    /// settled by [`Engine::settle_start_up_apply`] nor ended by a revert or
    /// another apply. While it is not zero, the service owes the engine a
    /// settling: after two minutes, or at a stop. From memory.
    pub fn start_up_applies_pending(&self) -> usize {
        self.tuning.start_up.len()
    }

    /// Settles the record of the start-up applies made in this run of the
    /// service, and returns lines for the log (none when there is nothing
    /// to settle). Writes only the service's own record, never hardware
    /// (but for the one case below), so it is safe at a Windows shutdown
    /// too.
    ///
    /// - [`Settle::Survived`], two minutes after the start-up apply: the
    ///   controls are read back, and only when the values are still in
    ///   place does the record become "survived". Otherwise it stays "in
    ///   progress", and the boot guard trips at the next start of Windows.
    ///   A start-up apply of a limit above the factory maximum that is not
    ///   in place is set aside by the safeguard there and then: what is
    ///   still applied is put back, **which writes to hardware**, its
    ///   profile is `suspect` and loses its mark, and its record is cleared
    ///   once that is stored.
    /// - [`Settle::Stopped`], when a stop request or a Windows shutdown
    ///   arrives before that: the record becomes "stopped".
    ///
    /// Each start-up apply is settled once: a second call finds nothing.
    /// One whose values were put back or replaced on purpose within its two
    /// minutes has already been settled as "stopped".
    pub fn settle_start_up_apply(&self, how: Settle) -> Vec<String> {
        // "Survived" reads the controls back, which a closed engine does
        // not: the record stays owed, for the next engine. "Stopped" writes
        // the service's own record only.
        if how == Settle::Survived && self.is_closed() {
            return Vec::new();
        }
        self.tuning.settle_start_up(&self.tuning_home(), &self.tuning_targets(), how)
    }
}
