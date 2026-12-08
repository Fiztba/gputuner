//! The reload of the graphics driver at uninstall ("The removal reloads the
//! graphics driver" in `docs/ARCHITECTURE.md`):
//!
//! - `gputuner service uninstall --reload-driver`: before the service is
//!   stopped, where the service says the driver holds override values of
//!   this app's, the service is asked to remove them and to reload the
//!   driver, and the end is waited for ([`before_stop`]). One line says what
//!   came of it; where nothing is held nothing is said; anything else is a
//!   warning, and uninstall goes on as before.
//! - `gputuner service uninstall --will-reload`: only reads, and answers by
//!   its exit code ([`will_reload`]): 0, uninstall with `--reload-driver`
//!   would reload the driver now; 1, the driver holds none of this app's
//!   values; 2, it cannot be told or cannot be done.
//!
//! Both go through [`super::env::WaysOut`]; the real one asks the running
//! service with the code of `gputuner override remove --now`.

use super::env::Env;
use super::Progress;
use crate::ceiling::reload::text::status_name;
use crate::ceiling::reload::unload::{Outlook, Unloaded};

/// The exit code of `--will-reload` when uninstall would reload the driver.
pub const WOULD_RELOAD: u8 = 0;
/// The exit code of `--will-reload` when the driver holds none of this
/// app's values.
pub const NOTHING_TO_RELOAD: u8 = 1;
/// The exit code of `--will-reload` when it cannot be told or done.
pub const CANNOT_TELL: u8 = 2;

/// The line uninstall says when the reload ended with the driver holding
/// none of the values.
pub const RELOADED: &str =
    "Reloaded the graphics driver: it holds none of GPUTuner's override values now.";

/// What `--will-reload` answers for `outlook`: the exit code and the one
/// line it prints. Pure.
pub fn answer(outlook: &Outlook) -> (u8, String) {
    match outlook {
        Outlook::Reload { label, status, .. } => (
            WOULD_RELOAD,
            format!(
                "Uninstall would reload the graphics driver now: it holds GPUTuner's override \
                 values on {label} ({}).",
                status_name(*status)
            ),
        ),
        Outlook::Nothing => (
            NOTHING_TO_RELOAD,
            "Uninstall has nothing to reload: the graphics driver holds none of GPUTuner's \
             override values."
                .to_owned(),
        ),
        Outlook::RemovalDecides { gpu } => (
            CANNOT_TELL,
            format!(
                "Uninstall cannot tell now whether it would reload the graphics driver: GPUTuner's \
                 override values are written to the driver key of {gpu} (written), and whether \
                 the driver has loaded them is known only once they are removed."
            ),
        ),
        Outlook::Cannot { why, .. } => (
            CANNOT_TELL,
            format!("Uninstall cannot reload the graphics driver now: {why}."),
        ),
    }
}

/// `service uninstall --will-reload`: asks what a reload would come to and
/// returns the exit code and the line to print. Only reads; needs no
/// rights.
pub fn will_reload(env: &Env<'_>) -> (u8, String) {
    answer(&env.ways_out.driver_outlook())
}

/// The warning when no reload was asked for: `why`, and what the driver
/// holds meanwhile (`held` when the service said it holds values of this
/// app's). Pure.
pub fn not_asked(why: &str, held: bool) -> String {
    if held {
        format!(
            "The graphics driver was not reloaded: {why}. It holds GPUTuner's override values \
             until Windows restarts."
        )
    } else {
        format!(
            "The graphics driver was not reloaded: {why}. If it holds GPUTuner's override \
             values, it holds them until Windows restarts."
        )
    }
}

/// The warning when the removal and the reload were asked for and did not
/// end with the driver holding none of the values. Pure.
pub fn not_done(why: &str) -> String {
    format!(
        "The graphics driver did not let go of GPUTuner's override values: {why}. It holds them \
         until Windows restarts."
    )
}

/// Uninstall's step under `--reload-driver`, before the service is stopped:
/// asks what a reload would come to and, where the driver holds values of
/// this app's (or may, while they are written), has the service remove
/// them and reload the driver. Says one line of what came of it, a warning
/// where it did not end with the driver holding none, and nothing where
/// nothing is held. Never fails: uninstall goes on either way.
pub fn before_stop(env: &Env<'_>, progress: &mut Progress<'_>) {
    let gpu = match env.ways_out.driver_outlook() {
        Outlook::Nothing => return,
        Outlook::Cannot { why, held } => {
            progress.warn(not_asked(&why, held));
            return;
        }
        Outlook::Reload { gpu, .. } | Outlook::RemovalDecides { gpu } => gpu,
    };
    match env.ways_out.unload_driver(&gpu) {
        Unloaded::Reloaded => progress.say(RELOADED),
        Unloaded::NothingHeld => {}
        Unloaded::NotDone { why } => progress.warn(not_done(&why)),
    }
}
