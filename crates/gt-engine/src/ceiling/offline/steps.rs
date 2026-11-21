//! The steps of a removal that touch the journals and the key: the journal
//! first, the deletions with the key read back, and the journals settled.

use std::collections::HashSet;
use std::path::Path;

use gt_platform::secure_dir::Trust;

use super::{outcome, Open, OfflineMode, OfflineRegistry, OfflineReport, OfflineValue, Removal};
use super::report::NotDeleted;
use crate::ceiling::journal::{self, JournalStatus, Owed};
use crate::ceiling::state::same_session;
use crate::tuning::unix_now;

/// Records in every open journal, and flushes, that its values are to be
/// deleted. Returns why one could not, when one could not; that journal is
/// reported and gets nothing deleted.
pub(super) fn record_first(
    dir: &Path,
    trust: &Trust,
    open: &mut [Open],
    removal: Removal,
    report: &mut OfflineReport,
) -> Option<String> {
    let mut first_failure = None;
    for entry in open.iter_mut() {
        let mut owed = entry.journal.clone();
        owed.owed = Some(Owed { how: removal.how, reason: removal.reason.to_owned() });
        match journal::save(dir, trust, &owed) {
            Ok(()) => {
                entry.journal = owed;
                entry.recorded = true;
            }
            Err(error) => {
                report.journal_failed = true;
                let what = format!(
                    "it could not record first that its values are to be deleted ({error}), so \
                     nothing was deleted for it"
                );
                report.journals.push(outcome(&entry.file, Some(&entry.journal), what));
                first_failure.get_or_insert(format!(
                    "the override journal {} could not record the deletion first ({error})",
                    entry.file
                ));
            }
        }
    }
    first_failure
}

/// Deletes every value of `targets` (each once), reads the key back, and
/// puts each in the report as deleted or failed. Returns the values that
/// are gone.
pub(super) fn delete_all(
    registry: &dyn OfflineRegistry,
    targets: Vec<OfflineValue>,
    report: &mut OfflineReport,
) -> Vec<OfflineValue> {
    let mut seen = HashSet::new();
    let targets: Vec<OfflineValue> =
        targets.into_iter().filter(|v| seen.insert((v.subkey.clone(), v.name.clone()))).collect();
    let mut tried = Vec::new();
    for value in targets {
        match registry.delete_value(&value.subkey, &value.name) {
            Ok(()) => tried.push(value),
            Err(error) => {
                let why = format!("the deletion failed ({error})");
                report.failed.push(NotDeleted { value, why });
            }
        }
    }
    if tried.is_empty() {
        return Vec::new();
    }
    let after = match registry.adapters() {
        Ok(after) => after,
        Err(error) => {
            for value in tried {
                let why = format!(
                    "the driver keys could not be read back afterwards ({error}), so it is not \
                     known whether it is gone"
                );
                report.failed.push(NotDeleted { value, why });
            }
            return Vec::new();
        }
    };
    let still = |value: &OfflineValue| {
        after.iter().filter(|adapter| adapter.subkey == value.subkey).any(|adapter| {
            adapter.override_values.iter().any(|held| held.name.eq_ignore_ascii_case(&value.name))
        })
    };
    let mut gone = Vec::new();
    for value in tried {
        if still(&value) {
            let why = "it was still there when the driver key was read back".to_owned();
            report.failed.push(NotDeleted { value, why });
        } else {
            report.deleted.push(value.clone());
            gone.push(value);
        }
    }
    gone
}

/// Settles every journal that recorded the deletion first: closed (or
/// `removal_pending`) when every value of it is gone, otherwise left open
/// with the deletion owed.
pub(super) fn settle(
    dir: &Path,
    trust: &Trust,
    registry: &dyn OfflineRegistry,
    open: Vec<Open>,
    gone: &[OfflineValue],
    removal: Removal,
    report: &mut OfflineReport,
) {
    let now = registry.boot_session();
    for entry in open.into_iter().filter(|entry| entry.recorded) {
        let Open { file, journal: mut entry_journal, ours, .. } = entry;
        let is_gone = |value: &OfflineValue| {
            gone.iter().any(|g| g.subkey == value.subkey && g.name == value.name)
        };
        let later = !same_session(entry_journal.boot_session, now);
        if !ours.iter().all(is_gone) {
            // What was deleted may still be held by the driver.
            let closes = matches!(removal.mode, OfflineMode::SafeMode | OfflineMode::ReloadFailed);
            if later && !closes && ours.iter().any(is_gone) {
                report.restart_needed = true;
            }
            let what = "not every value of it could be deleted, so it stays open and records \
                        that they are to be deleted; the service deletes what is left at its next \
                        start, or the removal can be run again"
                .to_owned();
            report.journals.push(outcome(&file, Some(&entry_journal), what));
            continue;
        }
        let names: Vec<&str> = ours.iter().map(|value| value.name.as_str()).collect();
        let deleted = if names.is_empty() { "nothing".to_owned() } else { names.join(", ") };
        entry_journal.owed = None;
        let (status, what) = match (removal.mode, later) {
            (OfflineMode::SafeMode | OfflineMode::ReloadFailed, _) => (
                JournalStatus::Closed {
                    closed_at_unix_s: unix_now(),
                    how: removal.how,
                    detail: format!("{}: {} deleted {deleted}", removal.reason, removal.who),
                },
                format!("closed as {}", removal.how.words()),
            ),
            (_, false) => (
                JournalStatus::Closed {
                    closed_at_unix_s: unix_now(),
                    how: removal.how,
                    detail: format!(
                        "{} removed the override in the run of Windows it was written in: deleted \
                         {deleted}",
                        removal.who
                    ),
                },
                "closed: the values were deleted in the run of Windows they were written in, so \
                 the graphics driver never loaded them"
                    .to_owned(),
            ),
            (_, true) => {
                report.restart_needed = true;
                (
                    JournalStatus::RemovalPending {
                        removed_at_unix_s: unix_now(),
                        removed_in_session: now,
                        removed_by: removal.who.to_owned(),
                    },
                    "removal pending: the graphics driver may hold the values until Windows \
                     starts again"
                        .to_owned(),
                )
            }
        };
        entry_journal.status = status;
        let what = match journal::save(dir, trust, &entry_journal) {
            Ok(()) => what,
            Err(error) => {
                report.journal_failed = true;
                format!("its values were deleted ({deleted}), but it could not be updated: {error}")
            }
        };
        report.journals.push(outcome(&file, Some(&entry_journal), what));
    }
}
