//! The engine's machine settings (the adapter rating and "allow unvalidated
//! overrides").
//!
//! They live in `settings.json` in the data folder and nowhere else. A
//! change is written there first and only then taken into use, so the engine
//! never reports a rating that would be gone after a restart.

use std::path::PathBuf;
use std::sync::PoisonError;

use gt_core::MachineSettings;

use super::{Engine, SetAdapterRatingError, SettingsHome};
use crate::settings_store::{self, SettingsStoreError, Trust};

impl Engine {
    /// Loads the machine settings from `dir` and stores later changes
    /// there, and only there. `trust` says who may own and write the
    /// directory; the service uses [`Trust::machine`]. A directory or file
    /// that fails that check is not read, and settings start empty. A
    /// corrupt file is treated as empty settings and moved aside. See
    /// [`settings_store::load`]; what went wrong is kept for
    /// [`Engine::settings_failures`]. [`Engine::start`] does this itself
    /// with the folder the baselines are stored in.
    pub fn use_settings_dir(&mut self, dir: PathBuf, trust: Trust) {
        let loaded = settings_store::load(&dir, &trust);
        *self.settings.get_mut().unwrap_or_else(PoisonError::into_inner) = loaded.settings;
        self.settings_failures = loaded.failures;
        self.settings_home = SettingsHome::Dir(dir, trust);
    }

    /// Takes the settings stored in `dir` into use without changing anything
    /// on disk, and refuses every later change. For an engine that only
    /// reads (the command line's direct mode): an unusable file stays where
    /// it is, and what went wrong is kept for [`Engine::settings_failures`].
    pub(super) fn read_settings_from(&mut self, dir: &std::path::Path, trust: &Trust) {
        match settings_store::read(dir, trust) {
            Ok(stored) => {
                let settings = stored.unwrap_or_default();
                *self.settings.get_mut().unwrap_or_else(PoisonError::into_inner) = settings;
            }
            Err(error) => self.settings_failures.push(error),
        }
    }

    /// Refuses every later change to the settings, for `reason`, and notes
    /// the reason as a failure when `failed` is set (the folder could not be
    /// located), as opposed to an engine that only reads by design.
    pub(super) fn settings_nowhere(&mut self, reason: String, failed: bool) {
        if failed {
            self.settings_failures.push(SettingsStoreError::NoDirectory { reason: reason.clone() });
        }
        self.settings_home = SettingsHome::Nowhere(reason);
    }

    /// The machine settings as they stand now.
    pub fn settings(&self) -> MachineSettings {
        *self.settings.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Problems met while loading the settings file at start.
    pub fn settings_failures(&self) -> &[SettingsStoreError] {
        &self.settings_failures
    }

    /// Stores (`Some`) or clears (`None`) the adapter rating and returns the
    /// settings now in force. The rating is validated first; it is then
    /// written to the settings file and only after that taken into use, so a
    /// refused or unsaved rating leaves both the file and the engine as they
    /// were. This changes the app's own settings file and nothing else. The
    /// file goes to the data folder or the call fails: it is never written
    /// anywhere else, and when there is no folder it may go to (the data
    /// folder could not be located, or the engine only reads) the call fails
    /// too.
    ///
    /// A rating other than the one stored before (cleared included) also
    /// makes the adapter budget forget the limit its drain guard learned:
    /// see [`Engine::store_adapter_rating`], which gives the lines for the
    /// log as well.
    pub fn set_adapter_rating(
        &self,
        rating_mw: Option<u32>,
    ) -> Result<MachineSettings, SetAdapterRatingError> {
        self.store_adapter_rating(rating_mw).map(|(settings, _)| settings)
    }

    /// As [`Engine::set_adapter_rating`], with the lines for the log: once a
    /// rating other than the one before is stored, the total draw limit the
    /// drain guard learned is forgotten (it was learned for the adapter
    /// before), which writes the budget's numbers' file too. Storing the
    /// same rating again forgets nothing.
    pub fn store_adapter_rating(
        &self,
        rating_mw: Option<u32>,
    ) -> Result<(MachineSettings, Vec<String>), SetAdapterRatingError> {
        let before = self.settings().adapter_rating_mw;
        let settings = self.change_settings(|next| next.set_adapter_rating_mw(rating_mw))?;
        let lines = if settings.adapter_rating_mw == before {
            Vec::new()
        } else {
            self.forget_learned_for_rating(before)
        };
        Ok((settings, lines))
    }

    /// Switches "allow unvalidated overrides" on (`true`) or off (`false`)
    /// for this machine and returns the settings now in force. It is stored
    /// the way the adapter rating is, in the same file, and refused the
    /// same way when there is no folder it may go to
    /// ([`SetAdapterRatingError::NotSaved`]): a switch that would be gone
    /// after a restart is never taken into use. This changes the app's own
    /// settings file and nothing else. Switching it off leaves an override
    /// that is written as it is: it only decides whether a ceiling may be
    /// written from now on.
    pub fn set_allow_unvalidated_overrides(
        &self,
        allow: bool,
    ) -> Result<MachineSettings, SetAdapterRatingError> {
        self.change_settings(|next| {
            next.allow_unvalidated_overrides = allow;
            Ok(())
        })
    }

    /// Changes the settings with `change`, writes them to the settings file
    /// and only then takes them into use. A refused change, or one that
    /// could not be saved, leaves both the file and the engine as they were.
    fn change_settings(
        &self,
        change: impl FnOnce(&mut MachineSettings) -> Result<(), gt_core::SettingsError>,
    ) -> Result<MachineSettings, SetAdapterRatingError> {
        // Held across the write so two callers cannot interleave their saves.
        let mut current = self.settings.lock().unwrap_or_else(PoisonError::into_inner);
        let mut next = *current;
        // The settings in memory are empty when the file could not be read
        // at start. A change made from them would then be written over
        // settings that are in the file after all, and erase the other
        // setting without a word: where the load failed, the change is made
        // to what the file holds now, when it can be read now.
        if let SettingsHome::Dir(dir, trust) = &self.settings_home {
            if !self.settings_failures.is_empty() {
                if let Ok(Some(stored)) = settings_store::read(dir, trust) {
                    next = stored;
                }
            }
        }
        change(&mut next)?;
        match &self.settings_home {
            SettingsHome::Memory => {}
            SettingsHome::Dir(dir, trust) => {
                settings_store::save(dir, trust, &next).map_err(SetAdapterRatingError::NotSaved)?;
            }
            SettingsHome::Nowhere(reason) => {
                let reason = reason.clone();
                let error = SettingsStoreError::NoDirectory { reason };
                return Err(SetAdapterRatingError::NotSaved(error));
            }
        }
        *current = next;
        Ok(next)
    }
}
