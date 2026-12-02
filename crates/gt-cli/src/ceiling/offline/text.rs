//! What `gputuner override remove --offline` prints. Its first lines say
//! that it is the one command that changes something without the service;
//! without `--yes`, that nothing was changed and what `--yes` would delete;
//! with `--all`, plainly, that every `romOverride` value of every NVIDIA
//! adapter goes, another tool's included, after they are saved to a file.

use std::fmt::Write as _;
use std::path::Path;

use super::{AdapterSeen, JournalState, JournalSummary, Look, Removal, Value};

/// The heading.
pub(crate) const HEADING: &str = "GPUTuner power-ceiling override remove --offline";

/// The line under the heading: what kind of command this is.
pub(crate) const WITHOUT_SERVICE: &str = "This is the one GPUTuner command that changes \
                                          something without the service: it deletes override \
                                          values in the display adapters' registry keys itself. \
                                          The service is not asked, and it does not have to run.";

/// What `--all` deletes, said plainly.
pub(crate) const ALL_SAYS: &str = "With --all it deletes every romOverride value of every \
                                   NVIDIA adapter, another tool's included, not only GPUTuner's. \
                                   They are first saved to a file in the data folder, and nothing \
                                   is deleted unless that file was written.";

/// What it deletes without `--all`.
pub(crate) const OWN_SAYS: &str = "It deletes only the values GPUTuner wrote: those an open \
                                   override journal names, or one closed because somebody else \
                                   removed or changed part of the override, where they are still \
                                   byte for byte as it says they were written. A value with other \
                                   bytes is left alone.";

/// Said without `--yes`.
pub(crate) const NOTHING_CHANGED: &str = "Nothing was changed: without --yes this command only \
                                          reads, and shows what it would look at.";

/// Said after a report of a removal that did not finish.
pub(crate) const UNFINISHED: &str = "The removal did not finish: what was not done is said \
                                     above. A deletion that is owed is made by the service at \
                                     its next start, or by running this command again.";

/// The first lines of every form: heading, what kind of command it is, and
/// what it deletes.
fn opening(out: &mut String, all: bool) {
    let _ = writeln!(out, "{HEADING}");
    let _ = writeln!(out, "{WITHOUT_SERVICE}");
    let _ = writeln!(out, "{}", if all { ALL_SAYS } else { OWN_SAYS });
}

/// Whether the matching device id `matching` names this vendor and device
/// (`pci\ven_10de&dev_2860&...`, in any case). Pure.
pub(crate) fn names_device(matching: &str, (vendor, device): (u16, u16)) -> bool {
    matching.to_ascii_lowercase().contains(&format!("ven_{vendor:04x}&dev_{device:04x}"))
}

/// Whether the removal deletes what `journal` names, where it is in a key
/// byte for byte: it is open, or closed as removed externally.
fn names_own(journal: &JournalSummary) -> bool {
    matches!(journal.state, JournalState::Open | JournalState::PartlyRemoved)
}

/// The journal, open or closed as removed externally, that names `value`
/// on `adapter` byte for byte, if one does.
fn named_by<'a>(
    journals: &'a [JournalSummary],
    adapter: &AdapterSeen,
    value: &Value,
) -> Option<&'a JournalSummary> {
    journals.iter().find(|journal| {
        names_own(journal)
            && journal.pci.is_some_and(|ids| names_device(&adapter.matching_device_id, ids))
            && journal.values.iter().any(|named| {
                named.name.eq_ignore_ascii_case(&value.name)
                    && named.data_hex.eq_ignore_ascii_case(&value.data_hex)
            })
    })
}

/// What becomes of one journal, in words.
fn journal_words(journal: &JournalSummary) -> String {
    match &journal.state {
        JournalState::Open if journal.pci.is_none() => format!(
            "GPU {}: open, but it names no PCI ids, so no adapter can be matched to it",
            journal.gpu
        ),
        JournalState::Open => format!(
            "GPU {}: open (its values may be in a key); it names {}",
            journal.gpu,
            count(journal.values.len(), "value")
        ),
        JournalState::PartlyRemoved if journal.pci.is_none() => format!(
            "GPU {}: closed (removed externally), and it names no PCI ids, so no adapter can be \
             matched to it; nothing is deleted for it",
            journal.gpu
        ),
        JournalState::PartlyRemoved => format!(
            "GPU {}: closed (removed externally): somebody else removed or changed part of its \
             override before; what of it is still in a key byte for byte as written is still \
             GPUTuner's own, and --yes deletes it; it names {}",
            journal.gpu,
            count(journal.values.len(), "value")
        ),
        JournalState::RemovalPending => format!(
            "GPU {}: removal pending: its values were deleted already; nothing is deleted for it",
            journal.gpu
        ),
        JournalState::Closed(how) => {
            format!("GPU {}: closed ({how}); nothing is deleted for it", journal.gpu)
        }
    }
}

/// `n` things, in words: "1 value", "2 values", "no values".
fn count(n: usize, thing: &str) -> String {
    match n {
        0 => format!("no {thing}s"),
        1 => format!("1 {thing}"),
        n => format!("{n} {thing}s"),
    }
}

/// The journals' lines. Returns the journals that were read.
fn journal_lines(out: &mut String, look: &Look) -> Vec<JournalSummary> {
    let journals = match &look.journals {
        Err(why) => {
            let _ = writeln!(out, "Override journals: cannot be read ({why})");
            return Vec::new();
        }
        Ok(journals) => journals,
    };
    if journals.is_empty() {
        let _ = writeln!(out, "Override journals: none");
        return Vec::new();
    }
    let _ = writeln!(out, "Override journals:");
    let mut read = Vec::new();
    for seen in journals {
        match &seen.read {
            Err(why) => {
                let _ = writeln!(
                    out,
                    "  {}: cannot be read ({why}); nothing is deleted for it",
                    seen.file
                );
            }
            Ok(None) => {
                let _ = writeln!(out, "  {}: holds no journal", seen.file);
            }
            Ok(Some(journal)) => {
                let _ = writeln!(out, "  {}: {}", seen.file, journal_words(journal));
                if names_own(journal) {
                    for value in &journal.values {
                        let _ = writeln!(out, "    {}: bytes {}", value.name, value.data_hex);
                    }
                }
                read.push(journal.clone());
            }
        }
    }
    read
}

/// The adapters' lines. Returns how many values `--yes` would delete, and
/// how many there are in all.
fn adapter_lines(
    out: &mut String,
    look: &Look,
    journals: &[JournalSummary],
    all: bool,
) -> (usize, usize) {
    let adapters = match &look.adapters {
        Err(why) => {
            let _ =
                writeln!(out, "NVIDIA adapters in the display class key: cannot be read ({why})");
            return (0, 0);
        }
        Ok(adapters) => adapters,
    };
    if adapters.is_empty() {
        let _ = writeln!(out, "NVIDIA adapters in the display class key: none");
        return (0, 0);
    }
    let _ = writeln!(out, "NVIDIA adapters in the display class key:");
    let (mut deleted, mut found) = (0, 0);
    for adapter in adapters {
        let _ = writeln!(
            out,
            "  {} {} ({}): {}",
            adapter.subkey,
            adapter.driver_desc,
            adapter.matching_device_id,
            count(adapter.values.len(), "override value")
        );
        for value in &adapter.values {
            found += 1;
            let named = named_by(journals, adapter, value);
            let fate = match (all, named) {
                (true, Some(journal)) => {
                    format!("GPUTuner's (the journal of GPU {}); --yes deletes it", journal.gpu)
                }
                (true, None) => "not GPUTuner's; with --all, --yes deletes it too".to_owned(),
                (false, Some(journal)) if journal.state == JournalState::PartlyRemoved => {
                    format!(
                        "GPUTuner's, left of an override somebody else partly removed, as the \
                         journal of GPU {} says it was written; --yes deletes it",
                        journal.gpu
                    )
                }
                (false, Some(journal)) => format!(
                    "GPUTuner's, as the journal of GPU {} says it was written; --yes deletes it",
                    journal.gpu
                ),
                (false, None) => {
                    "no journal names it as GPUTuner's with these bytes; it stays".to_owned()
                }
            };
            if all || named.is_some() {
                deleted += 1;
            }
            let _ = writeln!(out, "    {}: bytes {}: {fate}", value.name, value.data_hex);
        }
    }
    (deleted, found)
}

/// `override remove --offline` without `--yes`: what it looked at in
/// `data_dir` and the class key, and what `--yes` would delete. Writes
/// nothing.
pub fn preview(data_dir: &Path, all: bool, look: &Look) -> String {
    let mut out = String::new();
    opening(&mut out, all);
    let _ = writeln!(out, "{NOTHING_CHANGED}");
    let _ = writeln!(out, "\nData folder: {}", data_dir.display());
    let journals = journal_lines(&mut out, look);
    let (deleted, found) = adapter_lines(&mut out, look, &journals, all);
    let _ = writeln!(out);
    if deleted == 0 {
        let _ = writeln!(
            out,
            "There is nothing for --yes to delete now ({} found).",
            count(found, "override value")
        );
        return out;
    }
    let what = count(deleted, "value");
    if all {
        let _ = writeln!(
            out,
            "--yes would save {what}, marked so above, to a file in the data folder, then delete \
             them, and update every open journal."
        );
    } else {
        let journals = if deleted == 1 { "its journal" } else { "their journals" };
        let _ = writeln!(out, "--yes would delete {what}, marked so above, and update {journals}.");
    }
    let flags = if all { " --all" } else { "" };
    let _ = writeln!(out, "To delete them, run from this terminal:");
    let _ = writeln!(out, "  gputuner override remove --offline{flags} --yes");
    out
}

/// `override remove --offline --yes`: the engine's report of what it did
/// with the data folder `data_dir`, as it came (it ends with whether
/// Windows has to be restarted), and, when it did not finish, that it did
/// not.
pub fn removed(data_dir: &Path, all: bool, removal: &Removal) -> String {
    let mut out = String::new();
    opening(&mut out, all);
    let _ = writeln!(out, "\nData folder: {}", data_dir.display());
    for line in &removal.lines {
        let _ = writeln!(out, "{line}");
    }
    if !removal.complete {
        let _ = writeln!(out, "\n{UNFINISHED}");
    }
    out
}
