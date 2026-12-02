//! The steps of a removal that touch the journals and the key: the journal
//! first, the deletions with the key read back, and the journals settled.

use std::collections::HashSet;
use std::path::Path;

use gt_platform::secure_dir::Trust;

use super::{outcome, Open, OfflineMode, OfflineRegistry, OfflineReport, OfflineValue, Removal};
use super::report::NotDeleted;
use crate::ceiling::journal::{self, Closing, DeletedAfterLoad, JournalStatus, Owed};
use crate::ceiling::state::same_session;
use crate::tuning::unix_now;

/// The deletion `entry` records as owed before the key is touched. For a
/// journal closed as `removed_externally`, or an open one this removal
/// found partly gone, what `remove_override` records in that state: it
/// stays (or is) closed so, and the reason keeps what was found, so that
/// the service's next start, which makes a deletion that is owed, closes
/// it the same way. Pure.
fn owed_of(entry: &Open, removal: Removal) -> Owed {
    if entry.partly {
        let reason = format!(
            "{} removed the override after somebody else had removed or changed part of it: {}",
            removal.who,
            entry.found()
        );
        return Owed { how: Closing::RemovedExternally, reason };
    }
    Owed { how: removal.how, reason: removal.reason.to_owned() }
}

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
        owed.owed = Some(owed_of(entry, removal));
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
/// with the deletion owed. A journal closed as `removed_externally` stays
/// closed so ([`settle_partly`]), or keeps the deletion owed.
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
        let is_gone = |value: &OfflineValue| {
            gone.iter().any(|g| g.subkey == value.subkey && g.name == value.name)
        };
        let later = !same_session(entry.journal.boot_session, now);
        if !entry.ours.iter().all(is_gone) {
            // What was deleted may still be held by the driver.
            let closes = matches!(removal.mode, OfflineMode::SafeMode | OfflineMode::ReloadFailed);
            if later && !closes && entry.ours.iter().any(is_gone) {
                report.restart_needed = true;
            }
            let what = if entry.found_now.is_some() {
                format!(
                    "{FOUND_PARTLY}; not every value of it that was still as GPUTuner wrote it \
                     could be deleted, so it stays open and records that they are to be \
                     deleted and that it is then closed as removed externally; the service \
                     deletes what is left at its next start, or the removal can be run again"
                )
            } else if entry.partly {
                format!(
                    "{PARTLY}; not every value of it that was still as GPUTuner wrote it could be \
                     deleted, so it stays closed as removed externally and records that they are \
                     to be deleted; the service deletes what is left at its next start, or the \
                     removal can be run again"
                )
            } else {
                "not every value of it could be deleted, so it stays open and records that they \
                 are to be deleted; the service deletes what is left at its next start, or the \
                 removal can be run again"
                    .to_owned()
            };
            report.journals.push(outcome(&entry.file, Some(&entry.journal), what));
            continue;
        }
        if entry.partly {
            settle_partly(dir, trust, entry, later, now, removal, report);
            continue;
        }
        let Open { file, journal: mut entry_journal, ours, .. } = entry;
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

/// How the report's line about a journal closed as `removed_externally`
/// begins.
const PARTLY: &str = "the override had been partly removed by somebody else before, so its \
                      journal was closed as removed externally";

/// How it begins about an open journal that this removal found partly
/// gone.
const FOUND_PARTLY: &str = "somebody else had removed or changed part of the override before \
                            this removal";

/// The names of `values`, each once, in order. Pure.
fn names_once(values: &[OfflineValue]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for value in values {
        if !names.iter().any(|name| name.eq_ignore_ascii_case(&value.name)) {
            names.push(value.name.clone());
        }
    }
    names
}

/// Settles `entry`, a journal closed as `removed_externally`, or an open
/// one this removal found partly gone, every value of
/// which that was still as this app wrote it is now deleted, as
/// `remove_override` does in that state: it stays closed as
/// `removed_externally`, its record keeps what was found and says what
/// `removal.who` then deleted and what was left alone because somebody
/// else changed it (`theirs`; with `all` those went too, and are in the
/// report). Offline, deleted in a later run of Windows than the write, or
/// one that cannot be told, it records `deleted_after_load`, so that the
/// state is `removal_pending` until the driver next loads; in Safe Mode the
/// driver is not loaded, and it records nothing of the kind. When nothing
/// of it was left to delete (an open journal all of whose values were
/// gone or changed), the record is what was found, as when the service
/// finds the same at its start; in a later run of Windows the driver may
/// still hold what somebody else deleted, and the report says so.
fn settle_partly(
    dir: &Path,
    trust: &Trust,
    entry: Open,
    later: bool,
    now: Option<u64>,
    removal: Removal,
    report: &mut OfflineReport,
) {
    let found = entry.found();
    let found_now = entry.found_now.is_some();
    let start = if found_now { FOUND_PARTLY } else { PARTLY };
    let Open { file, journal: mut entry_journal, ours, theirs, gone: gone_before, .. } = entry;
    let deleted = names_once(&ours).join(", ");
    let all = removal.mode == OfflineMode::All;
    let left = match theirs.is_empty() || all {
        true => String::new(),
        false => format!("; left alone, because somebody else changed them: {}", theirs.join(", ")),
    };
    let later_run = later && removal.mode != OfflineMode::SafeMode;
    let may_hold = later_run && !ours.is_empty();
    entry_journal.owed = None;
    entry_journal.reload = None;
    if may_hold {
        entry_journal.deleted_after_load = Some(DeletedAfterLoad { in_session: now });
    }
    if later_run {
        report.restart_needed = true;
    }
    let detail = match ours.is_empty() {
        true => found,
        false => format!(
            "{found}; then {} removed the override: deleted {deleted}, what was still as GPUTuner \
             wrote it{left}",
            removal.who
        ),
    };
    let (closed_at_unix_s, how) = (unix_now(), Closing::RemovedExternally);
    entry_journal.status = JournalStatus::Closed { closed_at_unix_s, how, detail };
    let what = partly_words(start, &deleted, &gone_before, &theirs, all, may_hold);
    let what = match journal::save(dir, trust, &entry_journal) {
        Ok(()) => what,
        Err(error) => {
            report.journal_failed = true;
            let deleted = if deleted.is_empty() { "none" } else { deleted.as_str() };
            format!(
                "{start}; the values of it that were still as GPUTuner wrote them were deleted \
                 ({deleted}), but it could not be updated: {error}"
            )
        }
    };
    report.journals.push(outcome(&file, Some(&entry_journal), what));
}

/// What the report says of a partly removed override whose values that
/// were still this app's own were deleted (`deleted`): what had been
/// removed or changed before, what was deleted now and why it was this
/// app's, what was left alone and why, and that the journal stays closed
/// so (or, for an open journal found partly gone, which `start` then
/// says, is closed so). Pure.
fn partly_words(
    start: &str,
    deleted: &str,
    gone_before: &[String],
    theirs: &[String],
    all: bool,
    may_hold: bool,
) -> String {
    let mut what = match deleted.is_empty() {
        true => format!(
            "{start}; nothing of it was still as GPUTuner wrote it, so nothing was deleted for it"
        ),
        false => format!(
            "{start}; still GPUTuner's own, because they were byte for byte as it wrote them, \
             and deleted now: {deleted}"
        ),
    };
    if !gone_before.is_empty() {
        what.push_str(&format!("; gone already: {}", gone_before.join(", ")));
    }
    if !theirs.is_empty() {
        let theirs = theirs.join(", ");
        if all {
            what.push_str(&format!(
                "; changed by somebody else, and deleted as well because of --all: {theirs}"
            ));
        } else {
            what.push_str(&format!(
                "; left alone, because somebody else changed them since GPUTuner wrote them: \
                 {theirs}"
            ));
        }
    }
    what.push_str(match start == PARTLY {
        true => "; it stays closed as removed externally, and now records what was deleted",
        false => {
            "; its journal is closed as removed externally, and records what was found and what \
             was deleted"
        }
    });
    if may_hold {
        what.push_str(
            ", and that the graphics driver may hold the deleted values until it loads again",
        );
    }
    what
}
