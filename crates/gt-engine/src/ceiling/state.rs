//! What the override journal and the key come to together: the override's
//! status, what is the app's own, and what is somebody else's. Pure: the
//! caller reads the journal, the key and the run of Windows, and nothing
//! here reads or writes anything.
//!
//! The rules ("The state" in brief P8-E, "Removal" and "Baseline" in "The
//! power-ceiling override" of `docs/ARCHITECTURE.md`):
//!
//! - No journal, or one closed as not written, removed, removed externally
//!   or as the entry of a removal of values this app did not write: `none`.
//! - A journal closed as `ineffective`, `unexpected`, `removed_at_start`,
//!   `identity_changed`, `removed_in_safe_mode` or `reload_failed`: that
//!   status, with no `own`, until the next apply. `reload_failed` keeps its
//!   status also while the driver may hold the values.
//!   While values were deleted in this run of Windows and the driver may
//!   have loaded them (`deleted_after_load`), it is `removal_pending`
//!   instead, whatever the closing: that is how a client learns that a
//!   reload of the driver or a restart of Windows is needed, after any
//!   deletion.
//! - A journal closed as `removed_externally` while a value it names is
//!   still in the key byte for byte: `removed_externally`, and that value is
//!   still the app's own, so that `remove_override` deletes it.
//! - A journal that says `written`, and every value it names is in the key
//!   byte for byte: `written`, with `restart_needed` while the driver has
//!   not loaded the values yet (from what it reports when the caller knows
//!   it, otherwise while this is the run of Windows they were written in);
//!   `on_trial` once a check after the driver loaded has passed; `kept`
//!   once the user has kept it.
//! - A journal that says `written`, and a value is missing or different:
//!   `removed_externally`.
//! - A removal in a later run of Windows than the write: `removal_pending`,
//!   and `none` from the next run of Windows on.
//! - A journal that cannot be read: `unknown`. So is a journal that says
//!   `written` beside a key that cannot be read: nobody can say whether
//!   the values are there.
//!
//! A run of Windows that cannot be told is never taken for the one a value
//! was written or deleted in.
//!
//! A value is the app's own when an open journal (`written`), or one closed
//! as `removed_externally`, names it with exactly those bytes. An own value
//! is not somebody else's: it is not foreign to a plan, nor to a report or
//! a baseline. A report tells the values left of a partly removed override
//! as the app's own ([`without_own`], [`LEFT_OF_PARTLY_REMOVED`]), and a
//! baseline taken while they are in the key is judged as one taken under
//! the open journal's values ([`for_baseline`]). (Until brief P45-O reports
//! and baselines went by the open journal alone, and such a value counted
//! there as another tool's.)

use gt_core::{
    ExternalModification, ForeignAfterLoad, ForeignRemoved, GpuError, KeyValue, ModificationKind,
    OverrideStatus, OverrideValue, OwnOverride, Partial,
};

use super::journal::{JournalStatus, OverrideJournal};

/// Whether two markers name one run of Windows: both are known, and equal.
pub(crate) fn same_session(a: Option<u64>, b: Option<u64>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a == b)
}

/// Whether values deleted in the run of Windows `deleted_in` may still be
/// held by the driver in the run `now`: until a run that can be told to be
/// another one. A run that cannot be told is never taken for the next one.
/// Pure.
pub(crate) fn pending(deleted_in: Option<u64>, now: Option<u64>) -> bool {
    !(now.is_some() && deleted_in.is_some() && !same_session(deleted_in, now))
}

/// What the journal and the key come to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Judged {
    /// The status.
    pub status: OverrideStatus,
    /// What this app wrote, while the status is `written`.
    pub own: Option<OwnOverride>,
    /// Why the status is `unknown`, when it is.
    pub unknown: Option<String>,
}

/// Judges the override's status from the journal as it was read (`Err` is
/// why it could not be), the key as it was read (`Err` is why it could not
/// be), and the run of Windows this is (`None` when it cannot be told).
pub(crate) fn judge(
    journal: &Result<Option<OverrideJournal>, String>,
    key: &Result<Vec<OverrideValue>, String>,
    now: Option<u64>,
) -> Judged {
    judge_loaded(journal, key, now, None)
}

/// [`judge`], with what the driver reports of the values: `Some(true)`
/// when it reports every maximum the journal touches at its planned value
/// (it has loaded them), `Some(false)` when at its factory value (it has
/// not), `None` when that is not known. While the status is `written`,
/// `own.restart_needed` says that the driver has not loaded the values yet:
/// from the driver when it is known, otherwise from the run of Windows (it
/// cannot have loaded them in the run they were written in). A journal
/// closed as `reload_failed` keeps that status: its sentence already says
/// that a restart of Windows may be needed. Pure.
pub(crate) fn judge_loaded(
    journal: &Result<Option<OverrideJournal>, String>,
    key: &Result<Vec<OverrideValue>, String>,
    now: Option<u64>,
    loaded: Option<bool>,
) -> Judged {
    let plain = |status| Judged { status, own: None, unknown: None };
    let journal = match journal {
        Err(why) => {
            let why = format!("the override journal cannot be used: {why}");
            return Judged { status: OverrideStatus::Unknown, own: None, unknown: Some(why) };
        }
        Ok(None) => return plain(OverrideStatus::None),
        Ok(Some(journal)) => journal,
    };
    match &journal.status {
        // Closed as removed externally, and values of it are still in the
        // key byte for byte: those are still this app's own, and
        // `remove_override` deletes them. A key that cannot be read shows
        // nothing of the kind.
        JournalStatus::Closed { .. }
            if key.as_ref().is_ok_and(|key| journal.own_left_in(key)) =>
        {
            plain(OverrideStatus::RemovedExternally)
        }
        JournalStatus::Closed { how, .. } => match how.shown_status() {
            Some(OverrideStatus::ReloadFailed) => plain(OverrideStatus::ReloadFailed),
            // Deleted after the driver may have loaded them: it holds them
            // until it next loads, as after a removal in a later run. So
            // for every closing: a removal of somebody else's values, the
            // rest of a partly removed override, a deletion owed and made
            // at start.
            _ if journal.deleted_after_load.is_some_and(|d| pending(d.in_session, now)) => {
                plain(OverrideStatus::RemovalPending)
            }
            None => plain(OverrideStatus::None),
            Some(status) => plain(status),
        },
        JournalStatus::RemovalPending { removed_in_session, .. } => {
            if pending(*removed_in_session, now) {
                plain(OverrideStatus::RemovalPending)
            } else {
                plain(OverrideStatus::None)
            }
        }
        JournalStatus::Written => {
            let key = match key {
                Ok(key) => key,
                Err(why) => {
                    let why = format!(
                        "the override journal says that this app wrote values to the GPU's \
                         driver key, and the key cannot be read to see whether they are there: \
                         {why}"
                    );
                    let unknown = Some(why);
                    return Judged { status: OverrideStatus::Unknown, own: None, unknown };
                }
            };
            let present = |name: &str, data: &str| {
                let same = |value: &OverrideValue| {
                    value.name == name && super::journal::same_bytes(&value.data_hex, data)
                };
                key.iter().any(same)
            };
            if journal.written.iter().all(|value| present(&value.name, &value.data_hex)) {
                let own = OwnOverride {
                    proof: journal.proof,
                    values: journal.written.clone(),
                    written_at_unix_s: journal.written_at_unix_s,
                    restart_needed: match loaded {
                        _ if journal.on_trial() => false,
                        Some(loaded) => !loaded,
                        None => same_session(journal.boot_session, now),
                    },
                };
                let status = if journal.is_kept() {
                    OverrideStatus::Kept
                } else if journal.on_trial() {
                    OverrideStatus::OnTrial
                } else {
                    OverrideStatus::Written
                };
                Judged { status, own: Some(own), unknown: None }
            } else {
                plain(OverrideStatus::RemovedExternally)
            }
        }
    }
}

/// What the state says of `entry`, the entry of a removal of values this
/// app did not write, judged as `status`: when they were deleted, their
/// names, whether the driver may still hold what it loaded from them (the
/// status is `removal_pending`), and what was found after it loaded again
/// (kept in the entry's `check`). Pure.
pub(crate) fn foreign_removed(entry: &OverrideJournal, status: OverrideStatus) -> ForeignRemoved {
    let removed_at_unix_s = match &entry.status {
        JournalStatus::Closed { closed_at_unix_s, .. } => *closed_at_unix_s,
        _ => entry.written_at_unix_s,
    };
    ForeignRemoved {
        removed_at_unix_s,
        names: entry.key_before.iter().map(|value| value.name.clone()).collect(),
        load_needed: status == OverrideStatus::RemovalPending,
        after_load: entry.check.as_ref().map(|check| ForeignAfterLoad {
            at_factory: check.passed,
            text: check.text.clone(),
        }),
    }
}

/// Marks the values in `key` that `journal` says this app wrote, byte for
/// byte, while the journal is open, or closed as `removed_externally` (what
/// somebody else left of the override is still this app's own until
/// `remove_override` deletes it). With no such journal nothing is the app's
/// own.
pub(crate) fn mark_own(key: &mut [KeyValue], journal: Option<&OverrideJournal>) {
    let own = |journal: &&OverrideJournal| journal.is_written() || journal.closed_removed_externally();
    let Some(journal) = journal.filter(own) else { return };
    for value in key {
        value.own = journal.wrote(&value.name, &value.data_hex);
    }
}

/// `journal` when values it names are the app's own: it is open, or closed
/// as `removed_externally` (what is left of a partly removed override).
fn owning(journal: Option<&OverrideJournal>) -> Option<&OverrideJournal> {
    journal.filter(|journal| journal.is_written() || journal.closed_removed_externally())
}

/// The values in `key` that are not the app's own: an open `journal`, or
/// one closed as `removed_externally`, does not name them with exactly
/// those bytes (as [`mark_own`] marks them).
pub(crate) fn foreign<'k>(
    key: &'k [OverrideValue],
    journal: Option<&OverrideJournal>,
) -> Vec<&'k OverrideValue> {
    let owner = owning(journal);
    let own = |value: &OverrideValue| owner.is_some_and(|j| j.wrote(&value.name, &value.data_hex));
    key.iter().filter(|value| !own(value)).collect()
}

/// The evidence of a finding of override values: their count and names,
/// never their bytes, as the backends write it.
fn evidence(names: &[&str]) -> String {
    format!("{} value(s): {}", names.len(), names.join(", "))
}

/// `found` without the app's own values, for a report: a finding of
/// override values in the key is dropped when every value in the key is the
/// app's own, and otherwise names only the others. Values left of a partly
/// removed override (a journal closed as `removed_externally`) are the
/// app's own too, and the report says so in a finding of their own
/// ([`LEFT_OF_PARTLY_REMOVED`]), so that nobody reads them as another
/// tool's. With no open journal or one closed so, or a key that cannot be
/// read now, `found` stays as it is (fail closed).
pub(crate) fn without_own(
    found: Partial<Vec<ExternalModification>>,
    journal: Option<&OverrideJournal>,
    key: impl FnOnce() -> Result<Vec<OverrideValue>, GpuError>,
) -> Partial<Vec<ExternalModification>> {
    let (mut found, left) = take_out_own(found, journal, key);
    if !left.is_empty() {
        let names: Vec<&str> = left.iter().map(String::as_str).collect();
        found.value.push(ExternalModification {
            kind: ModificationKind::Other,
            description: LEFT_OF_PARTLY_REMOVED.to_owned(),
            evidence: evidence(&names),
        });
    }
    found
}

/// `found` without the app's own values (as [`without_own`] takes them
/// out), and the names of those of them that are left of a partly removed
/// override (a journal closed as `removed_externally`), in the order of the
/// key; empty for an open journal.
fn take_out_own(
    mut found: Partial<Vec<ExternalModification>>,
    journal: Option<&OverrideJournal>,
    key: impl FnOnce() -> Result<Vec<OverrideValue>, GpuError>,
) -> (Partial<Vec<ExternalModification>>, Vec<String>) {
    let is_values = |m: &ExternalModification| m.kind == ModificationKind::RomOverridePresent;
    let Some(owner) = owning(journal) else { return (found, Vec::new()) };
    if !found.value.iter().any(is_values) {
        return (found, Vec::new());
    }
    let Ok(key) = key() else { return (found, Vec::new()) };
    let left: Vec<String> = match owner.is_written() {
        true => Vec::new(),
        false => key
            .iter()
            .filter(|value| owner.wrote(&value.name, &value.data_hex))
            .map(|value| value.name.clone())
            .collect(),
    };
    let others = foreign(&key, Some(owner));
    if others.is_empty() {
        found.value.retain(|m| !is_values(m));
        return (found, left);
    }
    let names: Vec<&str> = others.iter().map(|value| value.name.as_str()).collect();
    for modification in found.value.iter_mut().filter(|m| is_values(m)) {
        modification.evidence = evidence(&names);
    }
    (found, left)
}

/// The description of the finding a report gets for the values left in the
/// key of an override of this app's that somebody else partly removed (a
/// journal closed as `removed_externally`): they are this app's own, not
/// another tool's.
pub const LEFT_OF_PARTLY_REMOVED: &str = "Power-ceiling override values left from an override of \
    GPUTuner's that was partly removed are in this GPU's driver key; they are GPUTuner's own, not \
    another tool's, and removing the override deletes them.";

/// The description of the finding a baseline gets while the app's own
/// values are in the key and the driver may have loaded them.
pub const OWN_MAY_BE_IN_EFFECT: &str = "This app's own power-ceiling override values are in this \
    GPU's driver key, and Windows may have started since they were written, so the limits the \
    driver reports may not be factory values.";

/// What a baseline built now must say about the app's own values: nothing
/// while they cannot have been loaded (this is the run of Windows they were
/// written in), and otherwise that the driver may hold them. Pure.
pub(crate) fn own_in_effect(
    journal: Option<&OverrideJournal>,
    now: Option<u64>,
) -> Option<ExternalModification> {
    let open = journal.filter(|journal| journal.is_written())?;
    let names: Vec<&str> = open.written.iter().map(|value| value.name.as_str()).collect();
    in_effect(open, now, &names)
}

/// [`OWN_MAY_BE_IN_EFFECT`] for the values `names` of `journal`, unless
/// they cannot have been loaded: this is the run of Windows they were
/// written in, and nothing of this app's loaded them since. Pure.
fn in_effect(
    journal: &OverrideJournal,
    now: Option<u64>,
    names: &[&str],
) -> Option<ExternalModification> {
    // A reload of the driver loads them within the run of the write: once
    // one was begun, a first run recorded or a check passed, they may be
    // in effect.
    let reloaded =
        journal.reload.is_some() || journal.first_run.is_some() || journal.check.is_some();
    if same_session(journal.boot_session, now) && !reloaded {
        return None;
    }
    Some(ExternalModification {
        kind: ModificationKind::Other,
        description: OWN_MAY_BE_IN_EFFECT.to_owned(),
        evidence: evidence(names),
    })
}

/// What a baseline built now makes of `found`, what the backend found: the
/// app's own values taken out (as [`without_own`] takes them out), and,
/// when the driver may have loaded them, the finding that says so
/// ([`own_in_effect`]), which keeps such a baseline untrusted. The values
/// left of a partly removed override (a journal closed as
/// `removed_externally`) are judged as the open journal's are, by the same
/// rule, with the names of those left in the key.
pub(crate) fn for_baseline(
    found: Partial<Vec<ExternalModification>>,
    journal: Option<&OverrideJournal>,
    now: Option<u64>,
    key: impl FnOnce() -> Result<Vec<OverrideValue>, GpuError>,
) -> Partial<Vec<ExternalModification>> {
    let (mut found, left) = take_out_own(found, journal, key);
    found.value.extend(own_in_effect(journal, now));
    if let Some(closed) = journal.filter(|_| !left.is_empty()) {
        let names: Vec<&str> = left.iter().map(String::as_str).collect();
        found.value.extend(in_effect(closed, now, &names));
    }
    found
}

#[cfg(test)]
#[path = "state_tests.rs"]
mod tests;
