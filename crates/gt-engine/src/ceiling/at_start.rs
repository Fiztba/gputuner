//! What the service decides about an override journal at its start, and
//! again on its watch while a decision waits for the GPU. Pure: the caller
//! reads the journal, the run of Windows and what it knows of the GPU now,
//! and carries out the decision.
//!
//! The table ("At start" in "The power-ceiling override" of
//! `docs/ARCHITECTURE.md`, as brief P9-E settles it), for a journal whose
//! values are meant to be in the key. Values that are gone or changed
//! (`removed_externally`) and a journal that cannot be read (`unknown`) are
//! settled before this, as they were.
//!
//! 1. This is the run of Windows of the write: nothing; it still waits for
//!    a restart.
//! 2. A deletion decided earlier that could not be made: it is made now.
//! 3. The override is not kept (before a check has passed, or on trial),
//!    and the GPU is missing or its backend is degraded: once discovery has
//!    had a minute the values are deleted (`removed_at_start`); until then
//!    the decision waits. A kept override stays.
//! 4. The firmware version or the GPU is not the one of the journal: the
//!    values are deleted (`identity_changed`).
//! 5. Kept, or on trial (a check has passed): nothing.
//! 6. This run of Windows cannot be told: the first run could not be told
//!    from a later one, so the values are deleted (`removed_at_start`).
//! 7. No first run is recorded: this is the first run under the values; it
//!    is recorded as in progress, and the check follows two minutes later.
//! 8. The first run is this one: still waiting for the check (the service
//!    started again within the run).
//! 9. The first run is an earlier one and is still in progress: it did not
//!    end in an orderly way; the values are deleted (`removed_at_start`).

use gt_core::PciIds;

use super::journal::{Closing, OverrideJournal};
use super::state::same_session;

/// What is known of the GPU of a journal now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuNow {
    /// Why its backend is degraded, or why it runs on the generic backend;
    /// `None` when it came up whole.
    pub degraded: Option<String>,
    /// Its PCI ids, when they are known.
    pub pci: Option<PciIds>,
    /// The firmware version the driver reports now, when it could be read.
    pub firmware_version: Option<String>,
}

/// What is decided about one journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Nothing changes, for the reason given (for the log).
    Nothing(String),
    /// The decision waits for discovery to have had a minute.
    Wait(String),
    /// The first run under the values begins: it is recorded as in
    /// progress with this run of Windows.
    BeginFirstRun(u64),
    /// The first run under the values is this one: the check is still owed.
    CheckOwed,
    /// The values are deleted, and the journal closed as `how`, for the
    /// reason given.
    Delete {
        /// How the journal is closed.
        how: Closing,
        /// Why, in a sentence.
        reason: String,
    },
}

/// The firmware version a journal's values were computed for, as the driver
/// reported it when they were written (the map's version when the driver's
/// was not known).
fn written_for(journal: &OverrideJournal) -> &str {
    journal.identity.vbios_version.as_deref().unwrap_or(&journal.identity.firmware_version)
}

/// Decides about `journal`, whose values are in the key as written, from
/// the run of Windows this is (`None` when it cannot be told), what is
/// known of its GPU (`None`: the GPU was not found), and whether discovery
/// has had a minute. Pure.
pub fn decide(
    journal: &OverrideJournal,
    now: Option<u64>,
    gpu: Option<&GpuNow>,
    discovery_had_a_minute: bool,
) -> Decision {
    if same_session(journal.boot_session, now) {
        return Decision::Nothing(
            "this is the run of Windows the values were written in, so the driver has not \
             loaded them; it still waits for a restart of Windows"
                .to_owned(),
        );
    }
    if let Some(owed) = &journal.owed {
        return Decision::Delete { how: owed.how, reason: owed.reason.clone() };
    }
    let unwell = match gpu {
        None => Some("the GPU was not found".to_owned()),
        Some(GpuNow { degraded: Some(why), .. }) => {
            Some(format!("its backend was degraded ({why})"))
        }
        Some(GpuNow { firmware_version: None, .. }) => {
            Some("the firmware version it runs could not be read".to_owned())
        }
        Some(_) => None,
    };
    if let (Some(why), false) = (&unwell, journal.is_kept()) {
        if !discovery_had_a_minute {
            return Decision::Wait(format!(
                "{why}; the decision waits until discovery has had a minute"
            ));
        }
        let not_yet = if journal.on_trial() {
            "the override on trial had not been kept"
        } else {
            "no check after the driver loaded had passed yet"
        };
        return Decision::Delete {
            how: Closing::RemovedAtStart,
            reason: format!("{why} once discovery had had a minute, and {not_yet}"),
        };
    }
    let Some(gpu) = gpu else {
        return Decision::Nothing(
            "the GPU was not found; the override is kept, so its values stay".to_owned(),
        );
    };
    if let Some(version) = &gpu.firmware_version {
        if version != written_for(journal) {
            return Decision::Delete {
                how: Closing::IdentityChanged,
                reason: format!(
                    "the GPU runs the firmware version {version}, and the values were written for \
                     {}",
                    written_for(journal)
                ),
            };
        }
    }
    if let (Some(was), Some(is)) = (&journal.identity.pci, &gpu.pci) {
        if was != is {
            return Decision::Delete {
                how: Closing::IdentityChanged,
                reason: format!(
                    "the GPU is not the model the values were written for (PCI ids {} now, {} \
                     then)",
                    pci_words(is),
                    pci_words(was)
                ),
            };
        }
    }
    if journal.is_kept() {
        return Decision::Nothing("the override is kept".to_owned());
    }
    if journal.on_trial() {
        return Decision::Nothing(
            "the override is on trial: the check after the driver loaded has passed".to_owned(),
        );
    }
    let Some(now) = now else {
        return Decision::Delete {
            how: Closing::RemovedAtStart,
            reason: "this run of Windows cannot be told from the last, so the first run under the \
                     values cannot be watched"
                .to_owned(),
        };
    };
    match journal.first_run {
        None => Decision::BeginFirstRun(now),
        Some(first) if first.boot_session == now => Decision::CheckOwed,
        Some(_) => Decision::Delete {
            how: Closing::RemovedAtStart,
            reason: "the first run of Windows under the values did not end in an orderly way: it \
                     ended before the check after the driver loaded was made"
                .to_owned(),
        },
    }
}

/// PCI ids in a sentence. Pure.
fn pci_words(pci: &PciIds) -> String {
    let part = |value: Option<u16>| value.map_or_else(|| "?".to_owned(), |v| format!("{v:04x}"));
    format!(
        "{:04x}:{:04x} {}:{}",
        pci.vendor_id,
        pci.device_id,
        part(pci.subsystem_vendor_id),
        part(pci.subsystem_device_id)
    )
}

#[cfg(test)]
#[path = "at_start_tests.rs"]
mod tests;
