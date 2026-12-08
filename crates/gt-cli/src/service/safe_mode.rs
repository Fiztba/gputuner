//! The ways out of a power-ceiling override that install and uninstall
//! take care of ("If the machine does not come back" in the contract):
//!
//! - Install registers the service for Safe Mode, as a step of its own
//!   between the registration (step 6) and the start (step 7), so that the
//!   service also starts in Safe Mode, where it deletes this app's override
//!   values by itself. An upgrade registers it when it is missing. When a
//!   later step fails, a registration this install made is removed again.
//! - Uninstall first removes this app's override values (the offline
//!   removal without `all`), once the service is stopped and before it is
//!   deleted, and in the end removes the Safe Mode registration.
//!
//! Everything goes through [`super::env::WaysOut`]; its real methods that
//! change something **WRITE THE REGISTRY**.

use super::env::Env;
use super::Progress;
use crate::ceiling::offline::Removal;

/// The name of the step in messages.
pub const STEP: &str = "Step 6b (Safe Mode registration)";

/// The name of the removal in uninstall's messages.
pub const STEP_REMOVAL: &str = "Removing GPUTuner's override values";

/// What the service does in Safe Mode, for the lines that say it is
/// registered.
const IN_SAFE_MODE: &str = "it also starts in Safe Mode, where it removes GPUTuner's override \
                            values by itself";

/// Install's step 6b: registers the service for Safe Mode unless it is
/// already registered. Returns whether this install made the registration
/// (seen missing before), which a later failure undoes; a registration
/// whose state could not be read is made all the same and not undone.
pub fn register(env: &Env<'_>, progress: &mut Progress<'_>) -> Result<bool, String> {
    let before = env.ways_out.registered_for_safe_mode();
    if before == Ok(true) {
        progress.say(format!("The service is already registered for Safe Mode: {IN_SAFE_MODE}."));
        return Ok(false);
    }
    env.ways_out.register_for_safe_mode().map_err(|error| {
        format!(
            "The service could not be registered for Safe Mode ({error}). Without that \
             registration it does not start in Safe Mode, and cannot remove an override there."
        )
    })?;
    progress.say(format!("Registered the service for Safe Mode: {IN_SAFE_MODE}."));
    Ok(before == Ok(false))
}

/// What install puts back when a step after 6b fails: removes the Safe Mode
/// registration it made. One line.
pub fn undo(env: &Env<'_>) -> String {
    match env.ways_out.unregister_for_safe_mode() {
        Ok(()) => {
            "Put back: the Safe Mode registration this install made was removed again.".to_owned()
        }
        Err(error) => format!(
            "The Safe Mode registration this install made could not be removed again ({error}). \
             'gputuner service uninstall' removes it."
        ),
    }
}

/// Uninstall's removal of this app's override values from the data folder
/// `data_dir`: says every line of the engine's report and returns it.
pub fn remove_overrides(
    env: &Env<'_>,
    data_dir: &std::path::Path,
    progress: &mut Progress<'_>,
) -> Removal {
    progress.say("Removing GPUTuner's override values from the display adapters' registry keys:");
    let removal = env.ways_out.remove_own_overrides(data_dir);
    for line in &removal.lines {
        progress.say(format!("  {line}"));
    }
    removal
}

/// Uninstall's last change: removes the Safe Mode registration, when there
/// is one or when it cannot be told. Returns whether none is left.
pub fn unregister(env: &Env<'_>, progress: &mut Progress<'_>) -> bool {
    if env.ways_out.registered_for_safe_mode() == Ok(false) {
        progress.say("The service is not registered for Safe Mode.");
        return true;
    }
    match env.ways_out.unregister_for_safe_mode() {
        Ok(()) => {
            progress.say("Removed the service's Safe Mode registration.");
            true
        }
        Err(error) => {
            progress.warn(format!(
                "The service's Safe Mode registration could not be removed ({error}). Run \
                 'gputuner service uninstall' again to remove it."
            ));
            false
        }
    }
}
