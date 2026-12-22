//! The reload of the graphics driver that `gputuner service uninstall
//! --reload-driver` asks for before it stops the service, and the read
//! behind `gputuner service uninstall --will-reload`.
//!
//! - [`outlook`] only reads (`get_system`, then `get_override` for each
//!   NVIDIA GPU): whether the driver holds override values of this app's,
//!   and whether the service would reload it now, as far as can be read
//!   before anything is asked of it. The service's own guards are mirrored
//!   where the state shows them: one NVIDIA GPU, not in Safe Mode, no reload
//!   under way.
//! - [`unload`] removes this app's values through the service and, while
//!   the removal is pending, reloads the driver and waits for the end, with
//!   the same delivery, retries and wait as `gputuner override remove --now`
//!   ([`super::now::deliver_removal`], [`super::reload`]).
//!
//! Only NVIDIA GPUs are read: this app writes override values only to an
//! NVIDIA GPU's driver key, and the service reloads only where exactly one
//! NVIDIA GPU answers, so another GPU beside it (a laptop's integrated one)
//! changes nothing.

use gt_core::{OverrideState, OverrideStatus};
use gt_ipc::Method;
use serde_json::json;

use super::link::Link;
use super::text::status_name;
use super::wait::World;
use super::{now, reload, Came, Ending};
use crate::ceiling::{explain_read, state_of};
use crate::commands::list;
use crate::source::{CliError, Source};
use crate::tune::{gpus_of, when, Gpu};

/// What a reload of the graphics driver at uninstall would come to now, as
/// far as the service's answers can tell it. Read only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outlook {
    /// The driver holds override values of this app's on the GPU `gpu` (its
    /// id; the status is `on_trial`, `kept` or `removal_pending`), and
    /// nothing that can be read stands in the way of a reload: uninstall
    /// with `--reload-driver` would reload the driver now.
    Reload {
        /// The GPU's id.
        gpu: String,
        /// Its label, for the line that says so.
        label: String,
        /// The override's status.
        status: OverrideStatus,
    },
    /// The values are written to the GPU's key (`written`): whether the
    /// driver has loaded them is known only from the removal, which says
    /// `removal_pending` when it has. Uninstall removes them and reloads the
    /// driver only then; `--will-reload` cannot promise a reload.
    RemovalDecides {
        /// The GPU's id.
        gpu: String,
    },
    /// The service reports for every NVIDIA GPU that this app has no
    /// override there (`none`): the driver holds none of its values.
    Nothing,
    /// It cannot be told, or a reload cannot be done; `why` says which, in
    /// words that follow a colon. `held` is true when the service said that
    /// the driver holds values of this app's, false when that is not known.
    Cannot {
        /// Why, without a full stop.
        why: String,
        /// Whether the driver is known to hold values of this app's.
        held: bool,
    },
}

impl Outlook {
    /// Windows runs in Safe Mode, where the service reloads nothing.
    pub fn safe_mode() -> Self {
        Self::Cannot {
            why: "Windows is running in Safe Mode, where the service does not reload the graphics \
                  driver"
                .to_owned(),
            held: false,
        }
    }

    /// No connection to the service could be made: `error` says why.
    pub fn unreachable(error: &CliError) -> Self {
        Self::Cannot { why: unreachable_words(error), held: false }
    }
}

/// Why no connection was made, in words that follow a colon.
fn unreachable_words(error: &CliError) -> String {
    match error {
        CliError::ServiceNotRunning => "the GPUTuner service is not running".to_owned(),
        other => format!("the GPUTuner service could not be reached ({other})"),
    }
}

/// What one NVIDIA GPU's state says.
enum Verdict {
    /// No override of this app's: nothing held.
    Clear,
    /// The driver holds this app's values, in this status.
    Held(OverrideStatus),
    /// Written: the removal decides.
    Written,
    /// It cannot be told or done, for this reason; `held` as in
    /// [`Outlook::Cannot`].
    Cannot(String, bool),
}

/// What the state `state` of the GPU `label` says about a reload at
/// uninstall. Pure.
fn verdict(label: &str, state: &OverrideState) -> Verdict {
    if let Some(begun) = state.reload_begun_at_unix_s {
        return Verdict::Cannot(
            format!(
                "a reload of the graphics driver on {label}, begun at {}, is still under way",
                when::utc(begun)
            ),
            false,
        );
    }
    match state.status {
        OverrideStatus::None => Verdict::Clear,
        status @ (OverrideStatus::OnTrial
        | OverrideStatus::Kept
        | OverrideStatus::RemovalPending) => Verdict::Held(status),
        OverrideStatus::Written => Verdict::Written,
        OverrideStatus::Unknown => Verdict::Cannot(
            format!("the service cannot read the override journal of {label} (unknown)"),
            false,
        ),
        // A closed override: its values are gone from the key, and the
        // service reloads the driver only for an override that is written
        // or whose removal is pending, while the state does not say whether
        // the driver still holds what it loaded.
        status => Verdict::Cannot(
            format!(
                "the override on {label} was closed ({}), the service does not say whether the \
                 driver still holds what it loaded, and it reloads the driver only for an \
                 override that is written or whose removal is pending",
                status_name(status)
            ),
            false,
        ),
    }
}

/// What a reload of the graphics driver at uninstall would come to now.
/// `safe_mode` says that Windows runs in Safe Mode; otherwise `connect`
/// makes the connection the reads go through. Only reads: nothing is sent
/// that changes anything.
pub(crate) fn outlook(
    safe_mode: bool,
    connect: impl FnOnce() -> Result<Box<dyn Source>, CliError>,
) -> Outlook {
    if safe_mode {
        return Outlook::safe_mode();
    }
    let mut source = match connect() {
        Ok(source) => source,
        Err(error) => return Outlook::unreachable(&error),
    };
    let cannot = |why: String| Outlook::Cannot { why, held: false };
    let system = match source.call(Method::GetSystem, json!({})) {
        Ok(system) => system,
        Err(error) => {
            return cannot(format!("the service did not say which GPUs there are ({error})"))
        }
    };
    let nvidia: Vec<&str> = list(&system["gpus"])
        .iter()
        .filter(|listed| listed["identity"]["vendor"].as_str() == Some("nvidia"))
        .filter_map(|listed| listed["identity"]["id"].as_str())
        .collect();
    let gpus: Vec<Gpu> =
        gpus_of(&system).into_iter().filter(|gpu| nvidia.contains(&gpu.id.as_str())).collect();
    if gpus.is_empty() {
        return cannot(
            "the service finds no NVIDIA GPU, so it cannot say what the graphics driver holds"
                .to_owned(),
        );
    }
    let mut holding: Vec<(&Gpu, Verdict)> = Vec::new();
    for gpu in &gpus {
        let read = source
            .call(Method::GetOverride, json!({ "gpu": gpu.id }))
            .map_err(explain_read)
            .and_then(|reply| state_of(&reply, &gpu.id));
        let state = match read {
            Ok(state) => state,
            Err(error) => {
                return cannot(format!(
                    "the service did not give the override's state on {} ({error})",
                    gpu.label()
                ))
            }
        };
        match verdict(&gpu.label(), &state) {
            Verdict::Clear => {}
            Verdict::Cannot(why, held) => return Outlook::Cannot { why, held },
            other => holding.push((gpu, other)),
        }
    }
    let held = holding.iter().any(|(_, verdict)| matches!(verdict, Verdict::Held(_)));
    let Some((gpu, found)) = holding.pop() else { return Outlook::Nothing };
    if gpus.len() != 1 {
        return Outlook::Cannot {
            why: format!(
                "this machine has {} NVIDIA GPUs, and the service reloads the graphics driver only \
                 where there is exactly one",
                gpus.len()
            ),
            held,
        };
    }
    match found {
        Verdict::Held(status) => {
            Outlook::Reload { gpu: gpu.id.clone(), label: gpu.label(), status }
        }
        _ => Outlook::RemovalDecides { gpu: gpu.id.clone() },
    }
}

/// What came of [`unload`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unloaded {
    /// The driver was reloaded, and the service reports the override gone
    /// (`none`): it holds none of this app's values.
    Reloaded,
    /// The removal closed the override without a removal pending: the
    /// service read that the driver holds none of the values, so nothing
    /// was reloaded.
    NothingHeld,
    /// The driver may still hold the values: `why` says what happened, in
    /// words that follow a colon.
    NotDone {
        /// Why, without a full stop.
        why: String,
    },
}

/// The words for a request of the removal or the reload that failed with
/// `error`. A refusal for the level is said for what it is: the uninstall
/// that asks runs elevated, and the service decides.
fn failed_words(what: &str, error: &CliError) -> String {
    match error {
        CliError::OverrideNeedsElevation { said, .. } => {
            let said = said.as_deref().map(|s| format!(": {s}")).unwrap_or_default();
            format!(
                "the service refused {what} because this process does not hold its override \
                 level{said}"
            )
        }
        other => format!("the service did not carry out {what} ({other})"),
    }
}

/// Removes this app's values on the GPU `gpu` through the service and,
/// when the removal is pending, reloads the graphics driver and waits for
/// the end, for at most [`super::wait::WAIT_LIMIT`], as `override remove
/// --now --yes` does. `connect` makes the first connection, at the
/// impersonation level (removing needs the `override` level); `world`
/// makes the connections after a reload and keeps the clock. Never fails:
/// what went wrong is in [`Unloaded::NotDone`].
pub(crate) fn unload(
    connect: impl FnOnce() -> Result<Box<dyn Source>, CliError>,
    world: &mut dyn World,
    gpu: &str,
) -> Unloaded {
    let not_done = |why: String| Unloaded::NotDone { why };
    let mut source = match connect() {
        Ok(source) => source,
        Err(error) => return not_done(unreachable_words(&error)),
    };
    let gpu = Gpu { id: gpu.to_owned(), name: None, model: None, settable: true };
    let mut link = Link::new(source.as_mut());
    let state = match now::deliver_removal(&mut link, world, &gpu, None) {
        Ok((_, state, _)) => state,
        Err(error) => return not_done(failed_words("the removal of the values", &error)),
    };
    if state.status != OverrideStatus::RemovalPending {
        if now::deleted_none(state.status) {
            return not_done(format!(
                "the service deleted none of the values ({})",
                status_name(state.status)
            ));
        }
        return Unloaded::NothingHeld;
    }
    let reloaded = match reload(&mut link, world, &gpu, Some(&state)) {
        Ok(reloaded) => reloaded,
        Err(error) => return not_done(failed_words("the reload", &error)),
    };
    match (&reloaded.came, reloaded.ending()) {
        (_, Ending::Removed) => Unloaded::Reloaded,
        (Came::WindowsRestartNeeded, _) => not_done(
            "Windows answered that it cannot restart the display adapter now and needs a restart \
             of Windows"
                .to_owned(),
        ),
        (Came::TimedOut { why, .. }, _) => not_done(format!(
            "the reload did not end within {} s ({why})",
            super::wait::WAIT_LIMIT.as_secs()
        )),
        (Came::Ended(state), _) => not_done(format!(
            "after the reload the service reports the override as {}",
            status_name(state.status)
        )),
    }
}
