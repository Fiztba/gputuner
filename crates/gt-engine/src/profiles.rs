//! Profiles: named sets of values for one GPU model, on trial and kept, and
//! the profile that is applied when the service starts.
//!
//! The rules are in "Milestone 2" of `docs/ARCHITECTURE.md`, paragraphs
//! "Profiles" and "Start-up and the boot guard". In short:
//!
//! - A profile belongs to one GPU model, matched by PCI ids, and is never
//!   applied to another. It reaches the hardware only through the engine's
//!   one apply ([`crate::Engine::apply_profile`]).
//! - Applying a profile that is not kept puts it on trial;
//!   [`crate::Engine::keep`] makes the applied profile kept. Values that are
//!   lost while it is on trial make it `failed`; values left applied with
//!   nobody watching them, and a tripped boot guard, make it `suspect`.
//! - One kept profile per GPU model and supply (mains, battery), of values
//!   that cannot make the GPU unstable or passed the stability test, may be
//!   applied by itself: when the service starts, once per run of
//!   Windows ([`crate::Engine::start_up_apply`]), and when the supply changes
//!   ([`crate::Engine::follow_supply`]), behind the boot guard.
//! - A profile that holds a limit above the factory maximum may be marked
//!   so only once it is kept, and only by a client with the `override`
//!   level; the mark records that level (`profiles.json` lists such marks),
//!   and the start-up apply is made with it. The safeguard
//!   ([`crate::tuning::safeguard`]) makes such a profile `suspect` and takes
//!   its mark away when its limit may have been causing trouble.
//!
//! The pieces:
//!
//! - [`store`]: `profiles.json`, `start-apply.json` and
//!   `applied-at-stop.json` in the data folder, through the trust gate only.
//! - `rules`: what a change to the list has to obey. Pure.
//! - `ops`: storing, deleting and keeping a profile.
//! - `start_up`: start-up apply, the boot guard and settling its record.
//! - `switching`: the profile that follows what feeds the machine.
//! - `after_update`: what was applied before an update, applied again.
//!
//! The list lives in memory next to the tuning state of the same data
//! folder, and one operation at a time touches either. A change a client
//! asks for is written to the file first. What happens to a profile because
//! of what happened to its values (applied, dropped, lost) is true whatever
//! becomes of the file, so memory is changed first and the file follows.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use gt_core::validation::{TestOutcome, TestResult};
use gt_core::{GpuId, Profile, ProfileEvent, ProfileState, TuningValues};
use gt_platform::secure_dir::Trust;

use crate::tuning::store::{self as tuning_store, JournalEntry, TuningStoreError};
use crate::tuning::{unix_now, ApplyLevel, Home, Tuning};

mod after_update;
mod ops;
mod rules;
mod start_up;
pub mod store;
mod switching;

pub(crate) use rules::DraftGpu;
pub(crate) use start_up::{without_names, StartUp};
pub(crate) use switching::{Switching, SUPPLY_SETTLES_MS};
pub use ops::MARK_LOST_WITH_VALUES;
pub use rules::NOT_TESTED_AT_START;
pub use start_up::{Settle, BOOT_GUARD_TRIPPED};
pub use store::{
    AppliedAtStop, LeftApplied, StartPhase, StartRecord, StartRecords, StoredProfiles,
    APPLIED_AT_STOP_FILE, PROFILES_FILE, START_APPLY_FILE,
};

/// Why a profile was not stored or deleted. The texts are plain sentences
/// for the client; each variant is one error code on the wire.
#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    /// There is no profile with this id (`not_found`).
    #[error("there is no profile with the id {0}")]
    NotFound(String),
    /// The draft breaks a rule: its name, the limit of profiles, a mark the
    /// values do not allow, no value at all, or no GPU for a new profile
    /// (`invalid_params`).
    #[error("{0}")]
    Invalid(String),
    /// There is no GPU with the id the draft names (`invalid_params`).
    #[error("there is no GPU with the id `{0}`")]
    UnknownGpu(GpuId),
    /// A value is outside what the GPU allows now, or not on the control's
    /// step (`out_of_range`).
    #[error("{0}")]
    OutOfRange(String),
    /// Profiles cannot be stored here, the values cannot be checked on this
    /// machine, or the profile is applied and so cannot be deleted
    /// (`not_available`).
    #[error("{0}")]
    NotAvailable(String),
    /// The GPU the draft names is not of the model the profile was made for
    /// (`gpu_mismatch`).
    #[error("{0}")]
    GpuMismatch(String),
    /// The draft marks a profile that holds a value above its control's
    /// factory maximum to be applied at start, and the client does not hold
    /// the `override` level (`access_denied`). Nothing was stored.
    #[error("{0}")]
    NeedsOverride(String),
}

impl ProfileError {
    /// The error code this refusal has on the wire, as its `snake_case`
    /// name.
    pub fn wire_code(&self) -> &'static str {
        match self {
            Self::NotFound(_) => "not_found",
            Self::Invalid(_) | Self::UnknownGpu(_) => "invalid_params",
            Self::OutOfRange(_) => "out_of_range",
            Self::NotAvailable(_) => "not_available",
            Self::GpuMismatch(_) => "gpu_mismatch",
            Self::NeedsOverride(_) => "access_denied",
        }
    }
}

/// Why the stored profiles are not known: the file could not be read. They
/// are then listed as none, and no profile can be stored or changed until
/// the file can be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfilesUnreadable {
    /// What reading the file came to, as a sentence.
    pub reason: String,
    /// Whether administrator rights would cure it: the file was not opened
    /// because this process may not open it, as opposed to a file or folder
    /// that is not trusted or not usable.
    pub needs_administrator_rights: bool,
}

impl From<&TuningStoreError> for ProfilesUnreadable {
    fn from(error: &TuningStoreError) -> Self {
        Self {
            reason: error.to_string(),
            needs_administrator_rights: error.needs_administrator_rights(),
        }
    }
}

/// What telling a profile of an event came to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Noted {
    /// Whether there is a profile with that id.
    pub found: bool,
    /// Whether the file holds what memory holds now.
    pub saved: bool,
}

struct Mem {
    /// The profiles, oldest first; `Err` when the file could not be read.
    list: Result<Vec<Profile>, ProfilesUnreadable>,
    /// The ids of the profiles whose start mark was made with the
    /// `override` level (see [`store::StoredProfiles::override_marks`]).
    marks: Vec<String>,
    /// Whether the file holds what `list` holds.
    saved: bool,
}

/// The stored profiles of one data folder, in memory.
pub(crate) struct Profiles {
    mem: Mutex<Mem>,
}

/// What is said when administrator rights would cure a failed save.
const NEEDS_SERVICE: &str =
    ". Profiles need the installed service, or a foreground run of it with administrator rights";

impl Profiles {
    /// Reads the profiles from `store`, when there is one. Read-only:
    /// nothing is created. Without a folder there are none.
    pub(crate) fn load(store: Option<&(PathBuf, Trust)>) -> Self {
        let stored = match store {
            Some((dir, trust)) => {
                store::load_stored(dir, trust).map_err(|e| ProfilesUnreadable::from(&e))
            }
            None => Ok(store::StoredProfiles::default()),
        };
        let marks = stored.as_ref().map(|stored| stored.override_marks.clone()).unwrap_or_default();
        let list = stored.map(|stored| stored.profiles);
        Self { mem: Mutex::new(Mem { list, marks, saved: true }) }
    }

    /// The level the start mark of the profile `id` was made with:
    /// [`ApplyLevel::Override`] for a mark an `override` client made on a
    /// limit above the factory maximum, [`ApplyLevel::Tune`] for every other.
    pub(crate) fn mark_level(&self, id: &str) -> ApplyLevel {
        if self.mem().marks.iter().any(|marked| marked == id) {
            ApplyLevel::Override
        } else {
            ApplyLevel::Tune
        }
    }

    fn mem(&self) -> MutexGuard<'_, Mem> {
        self.mem.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every profile, oldest first. None when the file cannot be read.
    pub(crate) fn list(&self) -> Vec<Profile> {
        self.mem().list.clone().unwrap_or_default()
    }

    /// The profile with the id `id`.
    pub(crate) fn get(&self, id: &str) -> Option<Profile> {
        self.mem().list.as_ref().ok()?.iter().find(|profile| profile.id == id).cloned()
    }

    /// Whether the file holds what memory holds now.
    pub(crate) fn saved(&self) -> bool {
        self.mem().saved
    }

    /// Writes the file when it is behind memory (a set aside or an event
    /// whose save failed). `None` when it is not behind, or nothing is
    /// stored here; `Err` is why it still could not be written. Called
    /// with the tuning operation held.
    pub(crate) fn write_if_behind(&self, home: &Home<'_>) -> Option<Result<(), String>> {
        let (dir, trust) = home.writable()?;
        let (list, marks) = {
            let mem = self.mem();
            if mem.saved {
                return None;
            }
            (mem.list.as_ref().ok()?.clone(), mem.marks.clone())
        };
        let written = store::save_stored(dir, trust, &list, &marks).map_err(|error| error.to_string());
        if written.is_ok() {
            let mut mem = self.mem();
            // Only when memory is still what was written.
            if mem.list.as_ref().ok() == Some(&list) && mem.marks == marks {
                mem.saved = true;
            }
        }
        Some(written)
    }

    /// Why the profiles are not known, when the file could not be read.
    pub(crate) fn unreadable(&self) -> Option<ProfilesUnreadable> {
        self.mem().list.as_ref().err().cloned()
    }

    /// Reads the file again when an earlier read failed. The folder is
    /// judged afresh each time.
    pub(crate) fn reload_if_unreadable(&self, home: &Home<'_>) {
        let Some((dir, trust)) = home.store else { return };
        if self.mem().list.is_ok() {
            return;
        }
        let loaded = store::load_stored(dir, trust).map_err(|e| ProfilesUnreadable::from(&e));
        let mut mem = self.mem();
        mem.saved = loaded.is_ok();
        mem.marks = loaded.as_ref().map(|s| s.override_marks.clone()).unwrap_or_default();
        mem.list = loaded.map(|stored| stored.profiles);
    }

    /// Changes the list on a client's behalf: the file first, and memory
    /// only when the file was written and flushed. `change` works on a copy
    /// and says whether anything changed; when nothing did, nothing is
    /// written. The listeners are told the new list. On a refusal, and when
    /// the file cannot be written, nothing changed.
    pub(crate) fn change<T>(
        &self,
        home: &Home<'_>,
        change: impl FnOnce(&mut Vec<Profile>) -> Result<(T, bool), ProfileError>,
    ) -> Result<T, ProfileError> {
        self.change_marked(home, |list, _| change(list))
    }

    /// [`Profiles::change`], with the ids of the profiles whose start mark
    /// was made with the `override` level beside the list, to change as
    /// well. A change of the marks alone is written too.
    pub(crate) fn change_marked<T>(
        &self,
        home: &Home<'_>,
        change: impl FnOnce(&mut Vec<Profile>, &mut Vec<String>) -> Result<(T, bool), ProfileError>,
    ) -> Result<T, ProfileError> {
        let Some((dir, trust)) = home.writable() else {
            return Err(ProfileError::NotAvailable(format!(
                "profiles cannot be stored here: {}{NEEDS_SERVICE}",
                home.memory_reason
            )));
        };
        self.reload_if_unreadable(home);
        let (mut next, marks_before) = {
            let mem = self.mem();
            match &mem.list {
                Ok(list) => (list.clone(), mem.marks.clone()),
                Err(unreadable) => {
                    return Err(ProfileError::NotAvailable(format!(
                        "profiles cannot be stored here, because the stored profiles cannot be \
                         read: {}",
                        unreadable.reason
                    )))
                }
            }
        };
        let mut marks = marks_before.clone();
        let (value, changed) = change(&mut next, &mut marks)?;
        let marks = store::standing_marks(&next, &marks);
        if changed || marks != marks_before {
            let stored = tuning_store::ensure_dir(dir, trust)
                .and_then(|()| store::save_stored(dir, trust, &next, &marks));
            if let Err(error) = stored {
                let hint = if error.needs_administrator_rights() { NEEDS_SERVICE } else { "" };
                return Err(ProfileError::NotAvailable(format!(
                    "the profiles could not be stored: {error}{hint}"
                )));
            }
            let mut mem = self.mem();
            mem.list = Ok(next.clone());
            mem.marks = marks;
            mem.saved = true;
            drop(mem);
            if changed {
                home.events.publish_profiles(&next);
            }
        }
        Ok(value)
    }

    /// Sets the profile `id` aside for the safeguard: it becomes `suspect`
    /// with `why` as its reason, and loses its "apply at start" mark, so
    /// that no start applies it again. Memory is changed whatever happens
    /// to the file, because what the safeguard saw has already happened; a
    /// file that could not be written follows with the next change, or at
    /// the service's next look or its stop ([`Tuning::catch_up`]). The
    /// listeners are told when anything changed.
    pub(crate) fn set_aside(&self, home: &Home<'_>, id: &str, why: String) -> Noted {
        let (next, marks) = {
            let mut mem = self.mem();
            let saved = mem.saved;
            let Ok(list) = &mut mem.list else { return Noted::default() };
            let Some(profile) = list.iter_mut().find(|profile| profile.id == id) else {
                return Noted { found: false, saved };
            };
            let changed = profile.state != ProfileState::Suspect
                || profile.automatic.any()
                || profile.state_detail.as_deref() != Some(why.as_str());
            if !changed {
                return Noted { found: true, saved };
            }
            profile.state = ProfileState::Suspect;
            profile.state_detail = Some(why);
            profile.automatic = gt_core::Automatic::NONE;
            profile.updated_at_unix_s = unix_now();
            let next = list.clone();
            mem.marks.retain(|marked| marked != id);
            (next, mem.marks.clone())
        };
        let saved = home
            .writable()
            .is_some_and(|(dir, trust)| store::save_stored(dir, trust, &next, &marks).is_ok());
        self.mem().saved = saved;
        home.events.publish_profiles(&next);
        Noted { found: true, saved }
    }

    /// Tells every profile of the GPU model of `id` that holds exactly
    /// `values`, that one among them, what a test of these came to: a result
    /// is of the values, whatever they are called. A result that says something
    /// replaces the last one; a test that was not finished says nothing and
    /// changes nothing. A failure makes a profile `failed`, kept or not,
    /// and takes its "apply at start" mark away. As with [`Profiles::note`],
    /// memory is changed whatever happens to the file.
    pub(crate) fn tested(
        &self,
        home: &Home<'_>,
        id: &str,
        values: &TuningValues,
        result: &TestResult,
    ) -> Noted {
        let (next, marks) = {
            let mut mem = self.mem();
            let saved = mem.saved;
            let Ok(list) = &mut mem.list else { return Noted::default() };
            let model = list.iter().find(|profile| profile.id == id).map(|profile| profile.gpu_model);
            let failed = result.outcome == TestOutcome::Failed;
            let mut told = Vec::new();
            for profile in list.iter_mut() {
                if Some(profile.gpu_model) != model || profile.values != *values {
                    continue;
                }
                told.push(profile.id.clone());
                match result.outcome {
                    TestOutcome::NotFinished => continue,
                    TestOutcome::Measured => profile.tests.comparison = Some(result.clone()),
                    // A wrong answer is one, whichever test found it.
                    TestOutcome::Passed | TestOutcome::Failed => {
                        profile.tests.stability = Some(result.clone());
                    }
                }
                profile.updated_at_unix_s = result.at_unix_s;
                if failed {
                    profile.record(ProfileEvent::TestFailed, None, result.at_unix_s);
                    profile.state_detail = Some(format!("a test of it failed: {}", result.detail));
                    profile.automatic = gt_core::Automatic::NONE;
                }
                profile.refresh_computed();
            }
            if told.is_empty() || result.outcome == TestOutcome::NotFinished {
                return Noted { found: !told.is_empty(), saved };
            }
            let next = list.clone();
            if failed {
                mem.marks.retain(|marked| !told.contains(marked));
            }
            (next, mem.marks.clone())
        };
        let saved = home
            .writable()
            .is_some_and(|(dir, trust)| store::save_stored(dir, trust, &next, &marks).is_ok());
        self.mem().saved = saved;
        home.events.publish_profiles(&next);
        Noted { found: true, saved }
    }

    /// Tells the profile `id` what happened to its values: `event`, at
    /// `at_unix_s`, with `detail` as the reason of the state it leads to.
    /// An apply also sets when the profile was last applied. Memory is
    /// changed whatever happens to the file, because the event has already
    /// happened; a file that could not be written follows with the next
    /// change. The listeners are told when anything changed.
    pub(crate) fn note(
        &self,
        home: &Home<'_>,
        id: &str,
        event: ProfileEvent,
        detail: Option<String>,
        at_unix_s: u64,
    ) -> Noted {
        let next = {
            let mut mem = self.mem();
            let saved = mem.saved;
            let Ok(list) = &mut mem.list else { return Noted::default() };
            let Some(profile) = list.iter_mut().find(|profile| profile.id == id) else {
                return Noted { found: false, saved };
            };
            let mut changed = profile.record(event, detail, at_unix_s);
            if event == ProfileEvent::Applied && profile.last_applied_at_unix_s != Some(at_unix_s) {
                profile.last_applied_at_unix_s = Some(at_unix_s);
                changed = true;
            }
            if !changed {
                return Noted { found: true, saved };
            }
            let next = list.clone();
            (next, mem.marks.clone())
        };
        let (next, marks) = next;
        // An engine with no folder to write holds its list in memory only.
        let saved = home
            .writable()
            .is_some_and(|(dir, trust)| store::save_stored(dir, trust, &next, &marks).is_ok());
        self.mem().saved = saved;
        home.events.publish_profiles(&next);
        Noted { found: true, saved }
    }
}

impl Tuning {
    /// The profile `entry` says its values came from, when that profile is
    /// still there and still holds those values. `None` for values named by
    /// hand, and for a profile whose values were changed since: what is
    /// applied is then not that profile any more.
    pub(crate) fn profile_of(&self, entry: &JournalEntry) -> Option<Profile> {
        let profile = self.profiles.get(entry.profile.as_deref()?)?;
        rules::carries(&entry.applied, entry.vf_shape_asked, &profile).then_some(profile)
    }

    /// The profile whose values are exactly what `entry` applied: the one
    /// they came from, or, for values named by hand, the first stored one of
    /// that GPU `model` that holds the same.
    pub(crate) fn profile_like(&self, entry: &JournalEntry, model: Option<gt_core::PciIds>) -> Option<Profile> {
        let whole = |profile: &Profile| profile.values.controls() == entry.applied.controls();
        self.profile_of(entry).filter(whole).or_else(|| {
            self.profiles.list().into_iter().find(|profile| {
                Some(profile.gpu_model) == model
                    && whole(profile)
                    && rules::carries(&entry.applied, entry.vf_shape_asked, profile)
            })
        })
    }
}
