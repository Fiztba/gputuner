//! The service started in Safe Mode ("At start" and "If the machine does not
//! come back" in `docs/ARCHITECTURE.md`): the graphics driver is not loaded
//! there, and the service, which install registers for Safe Mode, deletes
//! this app's override values without being asked and applies nothing.
//!
//! - *The removal* is the engine's ([`gt_engine::remove_overrides_in_safe_mode`]),
//!   the same code as the offline removal without `all`: it needs the data
//!   folder and the display class key only, no GPU backend. Every journal
//!   it touches is closed as `removed_in_safe_mode`. It **deletes values
//!   from the registry**, through the [`OfflineRegistry`] it is given.
//! - *Nothing is applied:* the slot's gate for changes to hardware is shut
//!   for the run ([`crate::slot::EngineSlot::with_safe_mode`]), so there is
//!   no tuning recovery that writes, no decision at start or on the watch,
//!   no hold and no start-up apply, and a client's apply, revert or change
//!   to the override is refused with [`SAFE_MODE_MESSAGE`].
//! - *Every step is logged.*
//!
//! Whether this is Safe Mode is decided once, by the caller of
//! [`crate::serve::serve_in`] (`gt_platform::is_safe_mode` for the real
//! service), and passed in as a value, so that all of it is tested outside
//! Safe Mode.
//!
//! *At every other start* the installed service looks whether it is still
//! registered for Safe Mode, and registers itself again when it is not
//! ([`keep_registered`]): a Windows setup over an installed Windows drops
//! the registration and keeps the values it is the way out for.

use std::path::PathBuf;

use gt_engine::{remove_overrides_in_safe_mode, OfflineRegistry, PlatformRegistry};
use gt_platform::secure_dir::Trust;

/// What a client's apply, revert or change to the override is answered in
/// Safe Mode.
pub const SAFE_MODE_MESSAGE: &str = "Windows is running in Safe Mode, where GPUTuner changes \
    nothing: the service has removed its power-ceiling override and applies nothing until Windows \
    is started normally";

/// The first line the log gets in Safe Mode.
pub const SAFE_MODE_START: &str = "Safe Mode: Windows was started in Safe Mode, so the service \
    deletes GPUTuner's own power-ceiling override values and applies nothing in this run: no \
    tuning recovery that writes, no decision about the override at start or on the watch, no hold \
    of the power limit and no start-up apply; a client's apply, revert or change to the override \
    is refused";

/// What a run in Safe Mode needs for the removal.
pub struct SafeMode {
    /// The data folder, or why its path cannot be worked out.
    pub data_dir: Result<PathBuf, String>,
    /// The rule the data folder is checked against.
    pub trust: Trust,
    /// The display class key.
    pub registry: Box<dyn OfflineRegistry + Send + Sync>,
}

impl SafeMode {
    /// Safe Mode as the installed service meets it: the machine's data
    /// folder under the machine rule, and the real class key, which **is
    /// written** by the removal.
    pub fn real() -> Self {
        Self {
            data_dir: gt_platform::dirs::machine_data_dir().map_err(|error| error.to_string()),
            trust: Trust::machine(),
            registry: Box::new(PlatformRegistry),
        }
    }
}

/// The service's registration for Safe Mode: Windows' own for the installed
/// service ([`WindowsRegistration`]), in memory in tests.
pub trait Registration: Send + Sync {
    /// Whether the service is registered, for both kinds of Safe Mode.
    /// Read-only.
    fn registered(&self) -> Result<bool, String>;
    /// Registers it. **Writes the registry.**
    fn register(&self) -> Result<(), String>;
}

/// The registration of the installed service, under its own name.
pub struct WindowsRegistration;

impl Registration for WindowsRegistration {
    fn registered(&self) -> Result<bool, String> {
        gt_platform::registered_for_safe_mode(gt_platform::SERVICE_NAME).map_err(|error| error.to_string())
    }

    fn register(&self) -> Result<(), String> {
        gt_platform::register_for_safe_mode(gt_platform::SERVICE_NAME).map_err(|error| error.to_string())
    }
}

/// Registers the service for Safe Mode again when the registration that
/// install made is gone, which **writes the registry**. Returns the line
/// for the log: none when all was in place. Not to be called in Safe Mode.
pub fn keep_registered(registration: &dyn Registration) -> Option<String> {
    let left = "without it GPUTuner cannot remove its power-ceiling override in Safe Mode";
    match registration.registered() {
        Ok(true) => None,
        Ok(false) => Some(match registration.register() {
            Ok(()) => "Safe Mode: the service was no longer registered to start in Safe Mode, as \
                       after a Windows setup, and has been registered again"
                .to_owned(),
            Err(why) => format!(
                "Safe Mode: the service is no longer registered to start in Safe Mode, and could \
                 not be registered again ({why}); {left}"
            ),
        }),
        Err(why) => Some(format!(
            "Safe Mode: whether the service is registered to start in Safe Mode could not be read \
             ({why}), so nothing was written; {left}"
        )),
    }
}

/// Deletes this app's override values in Safe Mode and returns the lines
/// for the log: the first line, then every sentence of the engine's report
/// (each value deleted with its bytes, each left alone and why, each
/// journal and what became of it, whether a restart is needed). **Deletes
/// values from the registry** through `safe.registry`.
pub fn remove_at_start(safe: &SafeMode) -> Vec<String> {
    let mut lines = vec![SAFE_MODE_START.to_owned()];
    let dir = match &safe.data_dir {
        Ok(dir) => dir,
        Err(why) => {
            lines.push(format!(
                "Safe Mode: the data folder cannot be located ({why}), so the override journals \
                 cannot be read and no override value was deleted"
            ));
            return lines;
        }
    };
    let report = remove_overrides_in_safe_mode(dir, &safe.trust, safe.registry.as_ref());
    lines.extend(report.lines().into_iter().map(|line| format!("Safe Mode: {line}")));
    lines
}

#[cfg(test)]
#[path = "safe_mode_tests.rs"]
mod tests;
