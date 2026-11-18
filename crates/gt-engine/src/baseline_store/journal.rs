//! The old app's override journal, which is a note on a baseline and
//! nothing more.
//!
//! A journal says that the old app once changed power limits on this
//! machine. That proves nothing about the machine as it is now: the values
//! it wrote may be long gone, and when they are still in the key the GPU's
//! backend finds them there itself. So the journal never makes a baseline
//! untrusted (owner, 2026-11-14), and nothing in it is used.
//!
//! The old app kept `romoverride-journal.json` in its own folders under
//! `\ProgramData`. Any user can create a folder there, so a folder of that
//! name proves something only when it passes the trust check
//! ([`secure_dir::check_dir`]): then only SYSTEM and Administrators could
//! have put the journal in it. The file is read through
//! [`secure_dir::read_file`] (no link followed, identification level, a
//! plain disk file with a trusted owner, capped at
//! [`LEGACY_JOURNAL_MAX_BYTES`]) on a helper thread that is given
//! [`LEGACY_JOURNAL_TIMEOUT`], so that nothing the name leads to can stall
//! the engine's start.
//!
//! - A folder that fails the check is not opened: no note, and the reason is
//!   returned for the log.
//! - A journal in a trusted folder that cannot be read is a note as well,
//!   because it is there.
//!
//! The journal is never created, changed or locked for writing, and nothing
//! in it is taken as a factory value.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use gt_core::baseline::ModificationKind;
use gt_core::ExternalModification;
use gt_platform::secure_dir::{self, SecureDirError, Trust};

/// The old app's journal file name, looked up in its own folders.
pub const LEGACY_JOURNAL_FILE: &str = "romoverride-journal.json";
/// A journal larger than this is not read.
pub const LEGACY_JOURNAL_MAX_BYTES: u64 = 1024 * 1024;
/// How long reading the journal may take.
pub const LEGACY_JOURNAL_TIMEOUT: Duration = Duration::from_secs(2);

/// What looking for the old app's journal came to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JournalFinding {
    /// What becomes a note on every baseline built from now on: a journal
    /// is present in a folder that passes the trust check. `None` when
    /// there is none. A note never makes a baseline untrusted.
    pub hint: Option<ExternalModification>,
    /// One plain line per folder that was not opened, with the reason, for
    /// the log. Such a folder proves nothing: it is neither a note on a
    /// baseline nor a modification.
    pub notes: Vec<String>,
}

/// What the old app's journal says about this machine, and what it does
/// not.
const JOURNAL_SAYS: &str = "The previous app left an override journal on this machine, so it \
    once changed power limits here. That proves nothing about the machine as it is now";

/// Describes the old app's journal as a note for a baseline. Pure: `bytes`
/// is what was read from `path`. Only the shape of the contents is named;
/// nothing in them is used, least of all as a factory value.
pub fn summarise_legacy_journal(path: &Path, bytes: &[u8]) -> ExternalModification {
    let shape = match serde_json::from_slice::<serde_json::Value>(bytes) {
        Ok(serde_json::Value::Object(map)) => {
            let mut keys: Vec<&str> = map.keys().map(String::as_str).take(8).collect();
            if map.len() > keys.len() {
                keys.push("...");
            }
            format!("JSON object with {} top-level keys [{}]", map.len(), keys.join(", "))
        }
        Ok(serde_json::Value::Array(items)) => format!("JSON array with {} entries", items.len()),
        Ok(_) => "a single JSON value".to_string(),
        Err(_) => "not readable as JSON".to_string(),
    };
    ExternalModification {
        kind: ModificationKind::OtherToolState,
        description: format!("{JOURNAL_SAYS}, and the journal's contents are not used."),
        evidence: format!("{} ({} bytes, {shape})", path.display(), bytes.len()),
    }
}

/// The note for a journal that is present in a trusted folder and could not
/// be read. Only its presence and the reason are reported. Pure.
fn unreadable_journal(path: &Path, reason: &str) -> ExternalModification {
    ExternalModification {
        kind: ModificationKind::OtherToolState,
        description: format!("{JOURNAL_SAYS}. The journal is present but could not be read."),
        evidence: format!("{} (present, not readable: {reason})", path.display()),
    }
}

/// How the journal in a folder is read; a parameter so that a test can
/// stand in a reader that never finishes.
type ReadJournal = fn(&Path, &Trust) -> Result<Option<Vec<u8>>, SecureDirError>;

fn read_journal(dir: &Path, trust: &Trust) -> Result<Option<Vec<u8>>, SecureDirError> {
    secure_dir::read_file(dir, LEGACY_JOURNAL_FILE, trust, LEGACY_JOURNAL_MAX_BYTES)
}

/// Runs `work` on a helper thread and waits for it at most `limit`. `None`
/// when it did not finish in time (the thread is then left to end on its
/// own; it holds nothing but what `work` owns), panicked, or could not be
/// started.
fn within<T: Send + 'static>(
    limit: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (done, result) = mpsc::channel();
    let helper = thread::Builder::new().name("gt-journal".into());
    helper
        .spawn(move || {
            // The receiver is gone when the wait was given up: nothing to do.
            let _ = done.send(work());
        })
        .ok()?;
    result.recv_timeout(limit).ok()
}

fn not_opened(dir: &Path, refused: &SecureDirError) -> String {
    format!(
        "{} was not opened as the previous app's folder: it {refused}. It proves nothing and \
         is no note on any baseline",
        dir.display()
    )
}

fn lookup(dirs: &[PathBuf], trust: &Trust, limit: Duration, read: ReadJournal) -> JournalFinding {
    let mut finding = JournalFinding::default();
    for dir in dirs {
        // Judged before anything in the folder is opened.
        match secure_dir::check_dir(dir, trust) {
            Ok(()) => {}
            Err(missing) if missing.is_not_found() => continue,
            Err(refused) => {
                finding.notes.push(not_opened(dir, &refused));
                continue;
            }
        }
        let path = dir.join(LEGACY_JOURNAL_FILE);
        let (helper_dir, helper_trust) = (dir.clone(), trust.clone());
        let hint = match within(limit, move || read(&helper_dir, &helper_trust)) {
            Some(Ok(Some(bytes))) => summarise_legacy_journal(&path, &bytes),
            Some(Ok(None)) => continue,
            Some(Err(error)) => {
                // The read judges the folder once more before it opens the
                // file. If the folder no longer passes, nothing in it was
                // opened and it proves nothing after all.
                match secure_dir::check_dir(dir, trust) {
                    Ok(()) => unreadable_journal(&path, &format!("it {error}")),
                    Err(gone) if gone.is_not_found() => continue,
                    Err(refused) => {
                        finding.notes.push(not_opened(dir, &refused));
                        continue;
                    }
                }
            }
            None => {
                let reason = format!("reading it did not finish within {} ms", limit.as_millis());
                unreadable_journal(&path, &reason)
            }
        };
        finding.hint = Some(hint);
        break;
    }
    finding
}

/// Looks for the old app's journal in `dirs`, in order, and describes the
/// first one found. Each folder must pass the trust check under `trust`
/// (the service and the command line use [`Trust::machine`]); one that does
/// not is never opened and is listed in [`JournalFinding::notes`]. The file
/// is opened read-only through the file check and never created, changed
/// or locked for writing. A journal that is present in a trusted folder but
/// fails the file check, is too large, or is not read within
/// [`LEGACY_JOURNAL_TIMEOUT`] gives a "present, not readable" note.
pub fn legacy_journal_hint(dirs: &[PathBuf], trust: &Trust) -> JournalFinding {
    lookup(dirs, trust, LEGACY_JOURNAL_TIMEOUT, read_journal)
}

/// [`legacy_journal_hint`] for the old app's two folders on this machine,
/// under [`Trust::machine`]. When their location cannot be worked out,
/// nothing is looked at and the reason is in the notes.
pub fn find_legacy_journal() -> JournalFinding {
    match gt_platform::dirs::legacy_data_dirs() {
        Ok(dirs) => legacy_journal_hint(&dirs, &Trust::machine()),
        Err(error) => JournalFinding {
            hint: None,
            notes: vec![format!("the previous app's folders were not looked at: {error}")],
        },
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use gt_platform::secure_dir::Kind;

    use super::*;

    fn trust() -> Trust {
        Trust::with_current_user().unwrap()
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("gt-engine-journal-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    /// A folder as the old app's installer would leave it: protected.
    fn trusted_dir(name: &str) -> PathBuf {
        let dir = temp_dir(name);
        secure_dir::create_protected_dir(&dir, &trust(), Kind::Data).unwrap();
        dir
    }

    #[test]
    fn a_journal_in_a_trusted_folder_is_summarised_and_left_unchanged() {
        let dir = trusted_dir("found");
        // Nothing there yet, and a folder that does not exist: no note, and
        // nothing worth a log line either.
        assert_eq!(legacy_journal_hint(&[temp_dir("absent"), dir.clone()], &trust()), JournalFinding::default());
        fs::write(dir.join(LEGACY_JOURNAL_FILE), b"[1,2,3]").unwrap();
        let finding = legacy_journal_hint(&[temp_dir("absent"), dir.clone()], &trust());
        let hint = finding.hint.expect("the journal is found");
        assert_eq!(hint.kind, ModificationKind::OtherToolState);
        // It says what it is, and what it does not prove.
        let expected = "The previous app left an override journal on this machine, so it once \
                        changed power limits here. That proves nothing about the machine as it \
                        is now, and the journal's contents are not used.";
        assert_eq!(hint.description, expected);
        assert!(hint.evidence.contains("7 bytes, JSON array with 3 entries"), "{}", hint.evidence);
        assert!(finding.notes.is_empty());
        assert_eq!(fs::read(dir.join(LEGACY_JOURNAL_FILE)).unwrap(), b"[1,2,3]");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_journal_in_an_untrusted_folder_gives_no_note_and_a_reason() {
        // An ordinary folder, as any user could make under ProgramData on a
        // machine that never had the old app, judged by the machine rule.
        let dir = temp_dir("planted");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(LEGACY_JOURNAL_FILE), br#"{"planted":true}"#).unwrap();
        let finding = legacy_journal_hint(std::slice::from_ref(&dir), &Trust::machine());
        assert!(finding.hint.is_none(), "{finding:?}");
        let [note] = &finding.notes[..] else { panic!("one note expected: {finding:?}") };
        assert!(note.starts_with(&dir.display().to_string()), "{note}");
        assert!(note.contains("was not opened") && note.contains("proves nothing"), "{note}");
        assert!(note.ends_with("is no note on any baseline"), "{note}");
        // Neither its size nor its contents leak into the log line.
        assert!(!note.contains("planted\":") && !note.contains("bytes"), "{note}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_junction_to_a_trusted_folder_is_not_followed() {
        let root = temp_dir("junction");
        fs::create_dir_all(&root).unwrap();
        let target = root.join("target");
        secure_dir::create_protected_dir(&target, &trust(), Kind::Data).unwrap();
        fs::write(target.join(LEGACY_JOURNAL_FILE), b"[1]").unwrap();
        let link = root.join("link");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .output()
            .unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        let finding = legacy_journal_hint(std::slice::from_ref(&link), &trust());
        assert!(finding.hint.is_none());
        assert!(finding.notes[0].contains("junction or link"), "{:?}", finding.notes);
        // The real folder, asked for directly, still gives the hint.
        assert!(legacy_journal_hint(&[target.clone()], &trust()).hint.is_some());
        fs::remove_dir(&link).unwrap();
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_journal_that_cannot_be_read_is_still_a_note_without_its_contents() {
        let dir = trusted_dir("unreadable");
        let path = dir.join(LEGACY_JOURNAL_FILE);
        // Too large: judged from its length, never read.
        let big = fs::File::create(&path).unwrap();
        big.set_len(LEGACY_JOURNAL_MAX_BYTES + 1).unwrap();
        drop(big);
        let started = std::time::Instant::now();
        let hint = legacy_journal_hint(std::slice::from_ref(&dir), &trust()).hint.expect("present");
        assert!(started.elapsed() < LEGACY_JOURNAL_TIMEOUT);
        let expected = "The previous app left an override journal on this machine, so it once \
                        changed power limits here. That proves nothing about the machine as it \
                        is now. The journal is present but could not be read.";
        assert_eq!(hint.description, expected);
        assert!(hint.evidence.contains("present, not readable"), "{}", hint.evidence);
        assert!(hint.evidence.contains("more than the 1048576 bytes accepted"), "{}", hint.evidence);
        // A file that fails the file check: it has a second name elsewhere.
        fs::remove_file(&path).unwrap();
        let outside = temp_dir("unreadable-outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("other.json"), br#"{"secret":1}"#).unwrap();
        fs::hard_link(outside.join("other.json"), &path).unwrap();
        let hint = legacy_journal_hint(std::slice::from_ref(&dir), &trust()).hint.expect("present");
        assert!(hint.evidence.contains("present, not readable"), "{}", hint.evidence);
        assert!(hint.evidence.contains("hard links"), "{}", hint.evidence);
        assert!(!hint.evidence.contains("secret"), "{}", hint.evidence);
        fs::remove_dir_all(&dir).unwrap();
        fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn a_read_that_does_not_finish_in_time_is_given_up_and_still_a_note() {
        fn stuck(_: &Path, _: &Trust) -> Result<Option<Vec<u8>>, SecureDirError> {
            thread::sleep(Duration::from_millis(1_500));
            Ok(Some(b"[1,2,3]".to_vec()))
        }
        let dir = trusted_dir("slow");
        let started = std::time::Instant::now();
        let finding =
            lookup(std::slice::from_ref(&dir), &trust(), Duration::from_millis(50), stuck);
        assert!(started.elapsed() < Duration::from_millis(1_000), "the wait was not bounded");
        let hint = finding.hint.expect("the journal counts as present");
        assert!(hint.evidence.contains("did not finish within 50 ms"), "{}", hint.evidence);
        assert!(!hint.evidence.contains("entries"), "{}", hint.evidence);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_helper_returns_the_result_or_gives_up() {
        assert_eq!(within(Duration::from_secs(5), || 7), Some(7));
        let slow = || thread::sleep(Duration::from_millis(400));
        assert_eq!(within(Duration::from_millis(20), slow), None);
        // A helper that panics is "not finished", not a crash of the caller.
        let panics = || -> u8 { panic!("journal helper exploded") };
        assert_eq!(within(Duration::from_secs(5), panics), None);
    }

    #[test]
    fn summaries_describe_the_shape_only() {
        let hint = summarise_legacy_journal(Path::new("old.json"), br#"{"a":1,"b":[2]}"#);
        assert!(hint.evidence.contains("2 top-level keys [a, b]"), "{}", hint.evidence);
        let garbage = summarise_legacy_journal(Path::new("old.json"), b"\x00nope");
        assert!(garbage.evidence.contains("not readable as JSON"));
    }
}
