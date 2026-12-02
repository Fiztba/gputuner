//! What the service decides about an override journal at its start, again
//! on its watch while a decision waits for the GPU, and whenever a display
//! adapter comes back and brings a new engine. Pure: the caller reads the
//! journal, the run of Windows, what it knows of the GPU now and what the
//! driver reports, and carries out the decision.
//!
//! The service decides from what the driver reports, not from the run of
//! Windows ("Without a restart of Windows" in `docs/ARCHITECTURE.md`, as
//! brief P18-S settles it): a driver can load without this app. For a
//! journal whose values are meant to be in the key ([`decide`]); values
//! that are gone or changed (`removed_externally`) and a journal that
//! cannot be read (`unknown`) are settled before this, as they were:
//!
//! 1. A deletion decided earlier that could not be made: it is made now.
//! 2. The GPU is missing, its backend is degraded, its display adapter's
//!    device reports a problem to Windows (a problem number in the
//!    configuration manager's record, known through [`DeviceProblems`]; a
//!    device that is merely switched off to save power has none), its
//!    firmware version or its power policies cannot be read. With a reload
//!    this process of the service began under way, nothing: the wait counted from Windows'
//!    answer decides (the supervisor: `reload_failed`, one more restart).
//!    In the run of Windows of the
//!    write, with no reload of this app's begun and no first run recorded,
//!    nothing (the driver cannot be asked, and nothing of this app's
//!    loaded it). Otherwise, while the override is not kept: once
//!    discovery has had a minute the values are deleted
//!    (`removed_at_start`); until then the decision waits. A kept
//!    override stays.
//! 3. The firmware version or the GPU is not the one of the journal: the
//!    values are deleted (`identity_changed`).
//! 4. A reload this app began to load the values, found by another process
//!    of the service than the one that began it: it did not end in an
//!    orderly way, and the values are deleted (`removed_at_start`).
//! 5. Kept, or on trial (a check has passed): nothing; while the record of
//!    a reload whose check passed is in progress in this process, its two
//!    minutes go on.
//! 6. A reload of this app's is under way: the check after the driver
//!    loaded is made at once ([`Decision::CheckNow`]), whatever the driver
//!    reports. Its verdict decides as the check two minutes into a first
//!    run does: the planned change, `on_trial`; every touched maximum still
//!    at factory, deleted (`ineffective`) with no second restart, since the
//!    driver holds nothing of them; anything else, deleted (`unexpected`)
//!    and the adapter restarted once more so that the driver lets go of
//!    what it loaded. A reload whose record does not say that the restart
//!    is known to have happened ([`super::journal::ReloadRecord::restarted`])
//!    and a driver that reports every touched maximum at factory make no
//!    verdict: the driver may never have reloaded, so the check records no
//!    proof and takes the record back, and the override stays `written`
//!    (brief P46-F; the check decides this, since it reads afresh).
//! 7. No reload of this app's under way, and the driver reports every
//!    touched maximum at its factory value: nothing; it still waits for a
//!    driver load.
//! 8. No reload under way, and the driver reports exactly the planned
//!    change: this is the first run under the values, whatever the run of
//!    Windows. A run of Windows that cannot be told deletes the values
//!    (`removed_at_start`); no first run recorded begins it, and the check
//!    follows two minutes later; a first run of this run of Windows still
//!    owes its check; one of an earlier run still in progress did not end
//!    in an orderly way (`removed_at_start`).
//! 9. No reload under way, and the driver reports anything else: the check
//!    is made at once, and finds it unplanned (`unexpected`).
//!
//! For a journal whose values this app has deleted while the driver may
//! still hold them (`removal_pending`), or one that is closed and still has
//! a reload record, [`decide_removed`].

use gt_core::{PciIds, PowerPolicyEntry};

use super::check::{judge_check, Verdict};
use super::journal::{Closing, OverrideJournal, ReloadPurpose};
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
    /// The problem number Windows reports on its display adapter's device
    /// (the "Code N" of Device Manager), when it is known to have one.
    /// `None` when it has none, and also when that is not known (no seam,
    /// a GPU that matches no single adapter, a status that could not be
    /// read): the rule fires only on what is known.
    pub device_problem: Option<u32>,
}

/// What Windows says of the device of each GPU, from its configuration
/// manager's record, without asking the device or a vendor library: the
/// seam the service gives the engines ([`crate::Engine::use_device_status`]).
/// An engine given none knows of no problem, and decides as before.
pub trait DeviceProblems: Send + Sync {
    /// The problem number Windows reports on the display adapter of `gpu`;
    /// `None` when it reports none, when the GPU cannot be matched to
    /// exactly one display adapter, and when the status cannot be read.
    /// Only reads.
    fn problem_of(&self, gpu: &gt_core::GpuIdentity) -> Option<u32>;
}

/// A device problem number in the words of a log line: `code 43
/// (CM_PROB_FAILED_POST_START)`. Pure.
pub fn problem_words(code: u32) -> String {
    match gt_platform::devices::problem_name(code) {
        Some(name) => format!("code {code} ({name})"),
        None => format!("code {code}"),
    }
}

/// What the driver reports now of the values a journal names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverHolds {
    /// Every maximum the journal touches reads its factory value: the
    /// driver holds nothing of them.
    Factory,
    /// Exactly the planned change, and no other (the check would pass).
    Planned,
    /// Anything else, in a sentence.
    Other(String),
    /// The power policies could not be read, in a sentence.
    Unread(String),
}

/// What the driver holds of `journal`'s values, from the power policies as
/// read now (`Err` is why they could not be). Pure.
pub fn driver_holds(journal: &OverrideJournal, now: Result<&[PowerPolicyEntry], String>) -> DriverHolds {
    let policies = match now {
        Ok(policies) if !policies.is_empty() => policies,
        Ok(_) => return DriverHolds::Unread("the driver reported no power policy".to_owned()),
        Err(why) => return DriverHolds::Unread(why),
    };
    // Nothing to judge by: never "at factory" (an empty list would pass
    // every test below without one policy read).
    if journal.written.is_empty() {
        return DriverHolds::Unread(
            "the override journal names no value to compare what the driver reports with"
                .to_owned(),
        );
    }
    // A policy the values touch that the driver does not report tells
    // nothing either way.
    let missing = journal.written.iter().find(|value| {
        !policies.iter().any(|policy| policy.index == value.touches.policy)
    });
    if let Some(value) = missing {
        return DriverHolds::Unread(format!(
            "the driver does not report policy {}, which {} touches",
            value.touches.policy, value.name
        ));
    }
    let at_factory = journal.written.iter().all(|value| {
        let policy = policies.iter().find(|policy| policy.index == value.touches.policy);
        let read = policy.and_then(|policy| match value.touches.field {
            gt_core::MapFieldKind::Minimum => policy.min_raw,
            gt_core::MapFieldKind::Default => policy.default_raw,
            gt_core::MapFieldKind::Maximum => policy.max_raw,
        });
        read == Some(value.touches.factory)
    });
    if at_factory {
        return DriverHolds::Factory;
    }
    let finding = judge_check(&journal.policies, &journal.written, policies);
    match finding.verdict {
        Verdict::Passed => DriverHolds::Planned,
        Verdict::NotMoved | Verdict::Unexpected => DriverHolds::Other(finding.text),
    }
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
    /// A reload this app began loaded the planned values: the check after
    /// the driver loaded is made now.
    CheckNow,
    /// The record of a reload whose check passed is in progress in this
    /// process: its two minutes go on.
    GuardGoesOn,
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

/// Why a GPU that is there is not well now, if it is not: its backend
/// degraded (or the generic one), its display adapter's device reporting a
/// problem to Windows, or its firmware version unread. The one rule for
/// "this GPU is not well" that the decisions at start ([`decide`]) and the
/// end of the wait after a reload ([`crate::Engine::well_for_reload`])
/// both use; the power policies are read by each where it needs them.
/// Pure.
pub fn not_well(gpu: &GpuNow) -> Option<String> {
    match gpu {
        GpuNow { degraded: Some(why), .. } => Some(format!("its backend was degraded ({why})")),
        GpuNow { device_problem: Some(code), .. } => Some(format!(
            "its display adapter's device reports a problem to Windows ({})",
            problem_words(*code)
        )),
        GpuNow { firmware_version: None, .. } => {
            Some("the firmware version it runs could not be read".to_owned())
        }
        _ => None,
    }
}

/// Why the GPU of `journal` cannot be asked now, if it cannot: missing,
/// not well ([`not_well`]), or (unless `driver` is not needed) its power
/// policies unread. Pure.
fn unwell(gpu: Option<&GpuNow>, driver: &DriverHolds, driver_needed: bool) -> Option<String> {
    let Some(gpu) = gpu else { return Some("the GPU was not found".to_owned()) };
    not_well(gpu).or_else(|| match driver {
        DriverHolds::Unread(why) if driver_needed => {
            Some(format!("its power policies could not be read ({why})"))
        }
        _ => None,
    })
}

/// Decides about `journal`, whose values are in the key as written, from
/// the run of Windows this is (`None` when it cannot be told), what is
/// known of its GPU (`None`: the GPU was not found), whether discovery has
/// had a minute, and what the driver reports of the values. Pure.
pub fn decide(
    journal: &OverrideJournal,
    now: Option<u64>,
    gpu: Option<&GpuNow>,
    discovery_had_a_minute: bool,
    driver: &DriverHolds,
) -> Decision {
    if let Some(owed) = &journal.owed {
        return Decision::Delete { how: owed.how, reason: owed.reason.clone() };
    }
    let reload = journal.reload.as_ref().filter(|record| record.purpose == ReloadPurpose::Load);
    let on_trial = journal.on_trial();
    // Without a reload of this app's under way, a report that cannot be
    // read waits for the next look, as a check that cannot read does.
    let driver_needed = !on_trial && reload.is_some_and(|record| record.under_way());
    if let Some(why) = unwell(gpu, driver, driver_needed) {
        // After a reload this process of the service began, the wait from
        // Windows' answer decides: without a well engine with the GPU
        // within it, the values are deleted and the override is closed as
        // `reload_failed` (the supervisor's part C).
        if reload.is_some_and(|record| record.under_way() && !record.from_another_process()) {
            return Decision::Nothing(format!(
                "{why}; a reload of the graphics driver that GPUTuner began is under way, and \
                 the wait after Windows' answer decides: without a well engine with the GPU \
                 within it, the values are deleted and the override is closed as reload failed"
            ));
        }
        let untouched = reload.is_none() && journal.first_run.is_none() && !on_trial;
        if untouched && same_session(journal.boot_session, now) {
            return Decision::Nothing(format!(
                "this is the run of Windows the values were written in and {why}, so the driver \
                 cannot be asked; nothing of GPUTuner's loaded it, and it still waits for a \
                 restart of Windows or a reload of the driver"
            ));
        }
        if !journal.is_kept() {
            if !discovery_had_a_minute {
                return Decision::Wait(format!(
                    "{why}; the decision waits until discovery has had a minute"
                ));
            }
            let not_yet = if on_trial {
                "the override on trial had not been kept"
            } else {
                "no check after the driver loaded had passed yet"
            };
            return Decision::Delete {
                how: Closing::RemovedAtStart,
                reason: format!("{why} once discovery had had a minute, and {not_yet}"),
            };
        }
    }
    let Some(gpu) = gpu else {
        return Decision::Nothing(
            "the GPU was not found; the override is kept, so its values stay".to_owned(),
        );
    };
    if let Some(identity) = identity_changed(journal, gpu) {
        return identity;
    }
    if reload.is_some_and(|record| record.from_another_process()) {
        return Decision::Delete {
            how: Closing::RemovedAtStart,
            reason: "the reload of the graphics driver that GPUTuner began to load the values did \
                     not end in an orderly way: the service's process that began it ended before \
                     the reload was settled"
                .to_owned(),
        };
    }
    if journal.is_kept() {
        return Decision::Nothing("the override is kept".to_owned());
    }
    if on_trial {
        if journal.reload.as_ref().is_some_and(|record| record.checked_at_unix_s.is_some()) {
            return Decision::GuardGoesOn;
        }
        return Decision::Nothing(
            "the override is on trial: the check after the driver loaded has passed".to_owned(),
        );
    }
    let reload = reload.filter(|record| record.under_way());
    match (driver, reload) {
        (DriverHolds::Factory, None) => Decision::Nothing(
            "the driver reports every maximum the values touch at its factory value, so it has \
             not loaded them; it still waits for a restart of Windows or a reload of the driver"
                .to_owned(),
        ),
        (DriverHolds::Planned, None) => first_run(journal, now),
        // A reload of this app's under way, whatever the driver reports,
        // and a driver that loaded something unplanned without one: the
        // check decides at once, and records the proof's outcome.
        (DriverHolds::Factory | DriverHolds::Planned | DriverHolds::Other(_), Some(_))
        | (DriverHolds::Other(_), None) => Decision::CheckNow,
        // A report that cannot be read with a reload under way was seen by
        // `unwell`.
        (DriverHolds::Unread(_), _)
            if journal.first_run.is_some_and(|first| Some(first.boot_session) == now) =>
        {
            Decision::CheckOwed
        }
        (DriverHolds::Unread(why), _) => Decision::Nothing(format!(
            "the power policies could not be read ({why}), so whether the driver has loaded the \
             values is looked at again when the service starts next or the display adapter comes \
             back"
        )),
    }
}

/// The first run under the values, which the driver reports loaded with no
/// reload of this app's under way (step 7). Pure.
fn first_run(journal: &OverrideJournal, now: Option<u64>) -> Decision {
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

/// The deletion when the GPU is not the one of the journal (step 3), or
/// `None` when it is. Pure.
fn identity_changed(journal: &OverrideJournal, gpu: &GpuNow) -> Option<Decision> {
    if let Some(version) = &gpu.firmware_version {
        if version != written_for(journal) {
            return Some(Decision::Delete {
                how: Closing::IdentityChanged,
                reason: format!(
                    "the GPU runs the firmware version {version}, and the values were written for {}",
                    written_for(journal)
                ),
            });
        }
    }
    if let (Some(was), Some(is)) = (&journal.identity.pci, &gpu.pci) {
        if was != is {
            return Some(Decision::Delete {
                how: Closing::IdentityChanged,
                reason: format!(
                    "the GPU is not the model the values were written for (PCI ids {} now, {} \
                     then)",
                    pci_words(is),
                    pci_words(was)
                ),
            });
        }
    }
    None
}

/// Whether the GPU now is the one of the journal: the sentence that says
/// why not, or `None`. For the checks of a reload. Pure.
pub fn not_the_journals(journal: &OverrideJournal, gpu: &GpuNow) -> Option<String> {
    match identity_changed(journal, gpu) {
        Some(Decision::Delete { reason, .. }) => Some(reason),
        _ => None,
    }
}

/// What is decided about a journal whose values this app has deleted while
/// the driver may still hold them, or one that is closed and still has a
/// reload record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removed {
    /// Nothing changes, for the reason given (for the log), or nothing to
    /// say when `None`.
    Nothing(Option<String>),
    /// The driver reports every touched maximum at its factory value: the
    /// removal is complete. A pending removal is closed, so that the state
    /// is `none`; a closed journal no longer waits for a driver load; a
    /// reload record is closed.
    Settled,
    /// A reload of this app's was made to let go of the values, and the
    /// driver still holds a touched maximum raised: the record is closed,
    /// and a restart of Windows is needed after all.
    StillHeld(String),
    /// Only for the entry of a removal of values this app did not write: a
    /// reload of this app's was made to let go of them, the driver loaded
    /// again, and whether it reports the factory values cannot be checked,
    /// for the reason given. The record is closed and the removal no longer
    /// waits for a load (a restart of Windows would check no more); nothing
    /// is said to be back at factory.
    NotChecked(String),
}

/// What the driver and the key come to after override values this app did
/// not write were deleted ([`decide_foreign_removed`]). This app does not
/// know what those values did, so the factory values are those of the
/// firmware image's map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForeignHolds {
    /// The key holds no override value, and the driver reports every power
    /// policy's minimum, default and maximum as the map of the firmware
    /// image holds them: nothing of the deleted values is left.
    Factory,
    /// The key holds override values again, or the driver reports
    /// something else than the image holds, in a sentence.
    Held(String),
    /// It cannot be checked, in a sentence: no firmware image is held, none
    /// that maps the policies, or the key cannot be read.
    NotChecked(String),
    /// The power policies could not be read, in a sentence.
    Unread(String),
}

/// Whether the driver's numbers are those of the firmware image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AtFactory {
    /// Every one is.
    Yes,
    /// Not all: the numbers that are not, in a sentence.
    No(String),
    /// A policy of the map is not reported by the driver, in a sentence:
    /// nothing can be told.
    Missing(String),
}

/// Whether `policies`, as the driver reports them now, are every policy of
/// `map` at what the firmware image holds: its minimum, default and
/// maximum. Pure.
pub fn at_map_factory(map: &gt_core::PowerMap, policies: &[PowerPolicyEntry]) -> AtFactory {
    use gt_core::MapFieldKind;
    let mut differ = Vec::new();
    for policy in &map.policies {
        let Some(read) = policies.iter().find(|read| read.index == policy.index) else {
            return AtFactory::Missing(format!(
                "the driver does not report policy {}, which the map of the firmware image holds",
                policy.index
            ));
        };
        for kind in MapFieldKind::ALL {
            let now = match kind {
                MapFieldKind::Minimum => read.min_raw,
                MapFieldKind::Default => read.default_raw,
                MapFieldKind::Maximum => read.max_raw,
            };
            let factory = policy.field(kind).factory;
            if now != Some(factory) {
                let shown = |raw: u32| gt_core::format_policy_value(policy.unit, raw);
                let now = now.map_or_else(|| "nothing".to_owned(), shown);
                differ.push(format!(
                    "the {} of policy {} reads {now}, where the firmware image holds {}",
                    kind.label(),
                    policy.index,
                    shown(factory)
                ));
            }
        }
    }
    match differ.is_empty() {
        true => AtFactory::Yes,
        false => AtFactory::No(differ.join("; ")),
    }
}

/// Decides about `journal`, the entry of a removal of values this app did
/// not write ([`super::journal::Closing::ForeignRemoved`]), while the
/// driver may still hold what it loaded from them (`pending`) or it has a
/// reload record, from what the driver and the key come to. Pure.
///
/// - Back at the image's factory values: the removal is complete
///   ([`Removed::Settled`]).
/// - After a reload of this app's: still held, the record is closed and a
///   restart of Windows is needed after all ([`Removed::StillHeld`]); not
///   to be checked, the record is closed and nothing is claimed
///   ([`Removed::NotChecked`]).
/// - Without one (a driver load this app did not make, or none): it waits.
pub fn decide_foreign_removed(journal: &OverrideJournal, pending: bool, holds: &ForeignHolds) -> Removed {
    let record = journal.reload.as_ref();
    match holds {
        ForeignHolds::Factory if pending || record.is_some() => Removed::Settled,
        ForeignHolds::Factory => Removed::Nothing(None),
        ForeignHolds::Unread(why) => Removed::Nothing(Some(format!(
            "the power policies could not be read ({why}), so whether the driver still holds what \
             it loaded from the values GPUTuner did not write is not known"
        ))),
        ForeignHolds::Held(why) => match record {
            Some(record) => Removed::StillHeld(format!(
                "after the restart of the display adapter GPUTuner made (restart {} of the \
                 request), {why}",
                record.attempt
            )),
            None => Removed::Nothing(None),
        },
        ForeignHolds::NotChecked(why) => match record {
            Some(_) => Removed::NotChecked(why.clone()),
            None => Removed::Nothing(None),
        },
    }
}

/// Decides about `journal` (not `written`), whose values this app deleted
/// while the driver may still hold them (`pending` true: the status is
/// `removal_pending`), or which has a reload record, from what the driver
/// reports. Pure.
pub fn decide_removed(journal: &OverrideJournal, pending: bool, driver: &DriverHolds) -> Removed {
    let record = journal.reload.as_ref();
    match driver {
        DriverHolds::Factory if pending || record.is_some() => Removed::Settled,
        DriverHolds::Factory => Removed::Nothing(None),
        DriverHolds::Unread(why) => Removed::Nothing(Some(format!(
            "whether the driver still holds what GPUTuner deleted is not known ({why})"
        ))),
        DriverHolds::Planned | DriverHolds::Other(_) => match record {
            Some(record) => Removed::StillHeld(format!(
                "after the restart of the display adapter GPUTuner made (restart {} of the \
                 request), the driver still reports a maximum the values touched above its \
                 factory value",
                record.attempt
            )),
            None => Removed::Nothing(None),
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
