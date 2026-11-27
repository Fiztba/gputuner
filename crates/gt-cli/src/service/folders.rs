//! Steps 2 and 3 of install: the program folder with its lock file, and the
//! data folder, including setting an untrusted one aside.
//!
//! Every folder and file is created, checked, read and written through
//! `gt_platform::secure_dir`. A folder that fails the trust check is never
//! changed in place: its permissions are not reset, because whatever
//! another account put in it would then pass the check. A program folder
//! that passes it has its own access list narrowed when an earlier build
//! wrote a wider one (`secure_dir::narrow_dir`, which judges the folder
//! again on the handle it changes and never widens anything).

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use gt_engine::baseline_store::{BASELINE_FILE, MAX_BASELINE_BYTES};
use gt_engine::settings_store::{MAX_SETTINGS_BYTES, SETTINGS_FILE};
use gt_platform::secure_dir::{self, Kind, SecureDirError};
use gt_platform::{CLI_EXE_NAME, SERVICE_EXE_NAME};

use super::env::{Env, LOCK_FILE_NAME};
use super::{programs, text, winfile, Progress};

/// The name of step 2 in messages.
pub const STEP_PROGRAM: &str = "Step 2 (program folder)";
/// The name of step 3 in messages.
pub const STEP_DATA: &str = "Step 3 (data folder)";

/// How often an untrusted data folder is set aside before install stops.
const SET_ASIDE_ATTEMPTS: u32 = 3;

/// What an entry of the program folder is, judged by its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// One of the two programs.
    Program,
    /// The lock file.
    Lock,
    /// A leftover of an earlier install: `<program>.new` or
    /// `<program>.old.<number>`.
    Leftover,
    /// Anything else.
    Unexpected,
}

/// Sorts a name in the program folder. Names compare without regard to
/// case, as the file system does. Pure.
pub fn classify(name: &str) -> Entry {
    let name = name.to_ascii_lowercase();
    if name == LOCK_FILE_NAME {
        return Entry::Lock;
    }
    for program in [SERVICE_EXE_NAME, CLI_EXE_NAME] {
        let Some(rest) = name.strip_prefix(program) else {
            continue;
        };
        let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        return match rest {
            "" => Entry::Program,
            ".new" => Entry::Leftover,
            _ if rest.strip_prefix(".old.").is_some_and(digits) => Entry::Leftover,
            _ => Entry::Unexpected,
        };
    }
    Entry::Unexpected
}

/// The names in `dir` with what each is. An entry with an expected name
/// that is not a plain file (a folder, a link) counts as unexpected.
fn entries(dir: &Path) -> std::io::Result<Vec<(String, Entry)>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let plain_file = entry.file_type().is_ok_and(|kind| kind.is_file());
        let kind = if plain_file { classify(&name) } else { Entry::Unexpected };
        found.push((name, kind));
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found)
}

/// What is in the program folder besides the two programs, the lock file
/// and install's own leftovers. A folder that another program holds open
/// without letting it be listed is said to be so.
pub fn unexpected_entries(dir: &Path) -> Result<Vec<String>, String> {
    let all = entries(dir).map_err(|e| {
        if winfile::is_sharing_violation(&e) {
            format!("The program folder could not be listed. {}", winfile::held_open(dir, "listed"))
        } else {
            format!("The program folder {} could not be listed: {e}.", dir.display())
        }
    })?;
    let unexpected = all.into_iter().filter(|(_, kind)| *kind == Entry::Unexpected);
    Ok(unexpected.map(|(name, _)| name).collect())
}

/// Removes leftover `.new` and `.old.*` files of earlier installs from the
/// program folder, by name. One that is still in use stays; its name is
/// returned in the second list.
pub fn remove_leftovers(dir: &Path) -> (Vec<String>, Vec<String>) {
    let (mut removed, mut kept) = (Vec::new(), Vec::new());
    for (name, kind) in entries(dir).unwrap_or_default() {
        if kind != Entry::Leftover {
            continue;
        }
        match std::fs::remove_file(dir.join(&name)) {
            Ok(()) => removed.push(name),
            Err(_) => kept.push(name),
        }
    }
    (removed, kept)
}

/// Takes the lock file in the program folder: created new with its owner
/// and a protected DACL that gives Users nothing (so no ordinary user can
/// open it, and so none can hold it), opened with no sharing, deleted when
/// the returned handle closes. Fails when another `gputuner service`
/// command holds it.
///
/// The folder must have passed the trust check. A lock file that nobody
/// holds is what a power failure in the middle of an earlier command leaves
/// behind (Windows deletes the file when its handle closes, and then no
/// handle was ever closed). It is removed, the entry itself and by name,
/// and the lock is created anew. A lock that is held cannot be removed:
/// its holder shares it with nobody. (A lock left behind by an earlier
/// build let Users read it, so an ordinary user may hold that one open; the
/// message then names both possibilities.)
pub fn take_lock(env: &Env<'_>, dir: &Path) -> Result<File, String> {
    take_named_lock(env, dir, LOCK_FILE_NAME, Kind::Program)
}

/// [`take_lock`] for the lock file `name` in a folder of `kind`, which
/// gives the file its access list. The staging folder has a lock of its
/// own (`staging::STAGE_LOCK_NAME`).
pub fn take_named_lock(env: &Env<'_>, dir: &Path, name: &str, kind: Kind) -> Result<File, String> {
    let path = dir.join(name);
    let sddl = env.trust.file_sddl(kind);
    let exists =
        |code: u32| matches!(code, winfile::ERROR_FILE_EXISTS | winfile::ERROR_ALREADY_EXISTS);
    let mut taken = winfile::create_lock(&path, &sddl);
    // Whether the removal of a lock file that is there failed with a
    // sharing violation: something holds it open.
    let mut removal_shared = false;
    if taken.as_ref().is_err_and(|code| exists(*code)) {
        match std::fs::remove_file(&path) {
            Ok(()) => taken = winfile::create_lock(&path, &sddl),
            Err(e) => removal_shared = winfile::is_sharing_violation(&e),
        }
    }
    match taken {
        Ok(lock) => Ok(lock),
        Err(code) => {
            let held = exists(code)
                || code == winfile::ERROR_SHARING_VIOLATION
                || (code == winfile::ERROR_ACCESS_DENIED
                    && std::fs::symlink_metadata(&path).is_ok());
            Err(if held && (removal_shared || code == winfile::ERROR_SHARING_VIOLATION) {
                format!(
                    "Another 'gputuner service' command is running, or another program has the \
                     lock file {} open: it is held in a way that keeps it from being removed. \
                     Wait for the command to finish (a program that holds it lets go when it \
                     closes it or its user signs out), then run the command again.",
                    path.display()
                )
            } else if held {
                format!(
                    "Another 'gputuner service' command is running: it holds the lock file {}. \
                     Wait for it to finish, then run the command again.",
                    path.display()
                )
            } else {
                format!(
                    "The lock file {} could not be created: {}.",
                    path.display(),
                    winfile::describe(code)
                )
            })
        }
    }
}

/// Takes the lock for an action that does not create the program folder
/// (`uninstall`, `start`, `stop`): only when the folder is there and passes
/// the trust check. `None` when there is no trusted folder to lock in.
pub fn lock_if_present(env: &Env<'_>, dir: &Path) -> Result<Option<File>, String> {
    match secure_dir::check_dir(dir, &env.trust) {
        Ok(()) => take_lock(env, dir).map(Some),
        Err(_) => Ok(None),
    }
}

/// How a folder that is missing and cannot be made, or that fails the
/// trust check, is described. Never suggests changing it in place.
fn folder_refused(what: &str, dir: &Path, error: &SecureDirError) -> String {
    if matches!(error, SecureDirError::Api { call: "CreateDirectoryW", .. }) {
        format!("The {what} folder {} could not be created: {error}.", dir.display())
    } else {
        format!(
            "The {what} folder {} is not trusted: it {error}. An administrator has to remove \
             that folder; install does not use it and does not change it.",
            dir.display()
        )
    }
}

/// Step 2. Creates the program folder protected, or confirms that an
/// existing one passes the trust check and holds nothing but the two
/// programs and install's own leftovers. Then takes the lock file, which
/// the caller holds until the action ends. When install is going to copy
/// (`copying`: it runs from another folder), it looks whether the installed
/// programs can be replaced at all (`programs::check_replaceable`), so that
/// an upgrade another program blocks stops here, before the service is
/// stopped. Then it narrows the folder's own access list, when an earlier
/// build wrote a wider one (on the folder only: what is inside keeps its
/// list), and removes the leftovers.
pub fn prepare_program_folder(
    env: &Env<'_>,
    dir: &Path,
    copying: bool,
    progress: &mut Progress<'_>,
) -> Result<File, String> {
    let created = secure_dir::ensure_dir(dir, &env.trust, Kind::Program)
        .map_err(|e| folder_refused("program", dir, &e))?;
    let unexpected = unexpected_entries(dir)?;
    if !unexpected.is_empty() {
        return Err(format!(
            "The program folder {} holds what install did not put there: {}. Install uses the \
             folder only when it holds nothing but its two programs. Remove these entries (or \
             the folder), then run install again.",
            dir.display(),
            unexpected.join(", ")
        ));
    }
    let lock = take_lock(env, dir)?;
    if copying {
        programs::check_replaceable(env, dir)?;
    }
    let narrowed = secure_dir::narrow_dir(dir, &env.trust, Kind::Program).map_err(|e| {
        format!(
            "The access list of the program folder {} could not be narrowed: it {e}. Its list \
             was not changed.",
            dir.display()
        )
    })?;
    let (removed, kept) = remove_leftovers(dir);
    let mut line = if created {
        format!("Created the program folder {}.", dir.display())
    } else {
        format!("The program folder {} passes the trust check.", dir.display())
    };
    if !removed.is_empty() {
        let names = removed.join(", ");
        line.push_str(&format!(" Removed leftovers of an earlier install: {names}."));
    }
    if !kept.is_empty() {
        line.push_str(&format!(" Still in use and left in place: {}.", kept.join(", ")));
    }
    progress.say(line);
    if narrowed {
        progress.say(format!(
            "Narrowed the access list of the program folder {}: ordinary users may list and \
             enter it, and nothing in it inherits that.",
            dir.display()
        ));
    }
    Ok(lock)
}

/// The name an untrusted data folder is renamed to: the folder's own name,
/// the time in seconds, and a part that cannot be predicted, so that the
/// name cannot be taken in advance.
fn aside_name(env: &Env<'_>, dir: &Path) -> String {
    let name = dir.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let seconds = env.hooks.unix_ms() / 1000;
    format!("{name}.untrusted-{seconds}-{}", secure_dir::random_suffix())
}

/// Step 3. Creates the data folder protected when it is missing. An entry
/// of any kind that fails the trust check, or cannot be inspected, is
/// renamed aside (the entry itself, never through a link, never replacing
/// anything); a new protected folder is made and checked again. After
/// three failed attempts install stops and names the entry's owner. From a
/// folder that was set aside, the baseline and settings files are carried
/// over under the contract's conditions.
pub fn prepare_data_folder(
    env: &Env<'_>,
    dir: &Path,
    progress: &mut Progress<'_>,
) -> Result<(), String> {
    let mut set_aside: Vec<PathBuf> = Vec::new();
    let mut attempts = 0;
    let mut last_rename_error: Option<SecureDirError> = None;
    loop {
        let created = secure_dir::create_protected_dir(dir, &env.trust, Kind::Data)
            .map_err(|e| folder_refused("data", dir, &e))?;
        let reason = match secure_dir::check_dir(dir, &env.trust) {
            Ok(()) => {
                progress.say(if created {
                    format!("Created the data folder {}.", dir.display())
                } else {
                    format!("The data folder {} passes the trust check.", dir.display())
                });
                break;
            }
            Err(reason) => reason,
        };
        // Who owns what is in the way; `None` when it cannot be inspected.
        let owner = secure_dir::dir_security(dir).ok().map(|security| security.owner_sid);
        if attempts == SET_ASIDE_ATTEMPTS {
            let owner = owner.map_or_else(
                || "Its owner could not be read".to_owned(),
                |sid| format!("It is owned by {}", text::account(&sid)),
            );
            let rename = last_rename_error
                .map_or_else(String::new, |e| format!(" (the last rename failed: it {e})"));
            return Err(format!(
                "The data folder {} is still not trusted (it {reason}) after \
                 {SET_ASIDE_ATTEMPTS} attempts to set it aside{rename}. {owner}; a process of \
                 that account may be holding it open or putting it back. End that process or \
                 remove the folder, then run install again.",
                dir.display()
            ));
        }
        attempts += 1;
        let new_name = aside_name(env, dir);
        match secure_dir::rename_entry_aside(dir, &new_name) {
            Ok(()) => {
                let aside = dir.with_file_name(&new_name);
                progress.say(format!(
                    "Set aside {} as {}: it {reason}.",
                    dir.display(),
                    aside.display()
                ));
                set_aside.push(aside);
            }
            Err(error) => {
                last_rename_error = Some(error);
                env.clock.sleep(env.limits.poll);
            }
        }
    }
    let mut carried: Vec<&'static str> = Vec::new();
    for aside in &set_aside {
        carry_over(env, aside, dir, &mut carried, progress)?;
    }
    Ok(())
}

/// Writes a carried-over file into the new data folder. The old service is
/// still running at this point and stores its own files in the same folder
/// through the same temporary name, so a write that collides with one of
/// its is tried again, a few times, after a pause.
fn write_carried(
    env: &Env<'_>,
    data_dir: &Path,
    name: &str,
    bytes: &[u8],
) -> Result<(), SecureDirError> {
    const ATTEMPTS: u32 = 3;
    let mut attempt = 1;
    loop {
        match secure_dir::write_file(data_dir, name, &env.trust, Kind::Data, bytes) {
            Ok(()) => return Ok(()),
            // Only a collision on the temporary file or a failed write can be
            // passing; a folder that fails the check will fail it again.
            Err(
                SecureDirError::Io { .. }
                | SecureDirError::Api { .. }
                | SecureDirError::AlreadyExists,
            ) if attempt < ATTEMPTS => {
                attempt += 1;
                env.clock.sleep(env.limits.poll);
            }
            Err(error) => return Err(error),
        }
    }
}

/// Carries `baselines.json` and `settings.json` over from the folder
/// `aside` (one that was set aside) into the new data folder: only when
/// that folder is a real directory owned by SYSTEM or Administrators, and
/// only a file that passes the file check within its size cap. Says what
/// was and was not carried over.
pub fn carry_over(
    env: &Env<'_>,
    aside: &Path,
    data_dir: &Path,
    carried: &mut Vec<&'static str>,
    progress: &mut Progress<'_>,
) -> Result<(), String> {
    // Read on the entry itself: a link is never followed to look inside.
    let refusal = match secure_dir::dir_security(aside) {
        Ok(security) if env.trust.is_trusted(&security.owner_sid) => None,
        Ok(security) => Some(format!("it is owned by {}", text::account(&security.owner_sid))),
        Err(error) => Some(format!("it {error}")),
    };
    if let Some(refusal) = refusal {
        progress.say(format!(
            "Nothing was carried over from {}: {refusal}, and files are carried over only from \
             a folder owned by SYSTEM or Administrators.",
            aside.display()
        ));
        return Ok(());
    }
    for (name, max) in [(BASELINE_FILE, MAX_BASELINE_BYTES), (SETTINGS_FILE, MAX_SETTINGS_BYTES)] {
        if carried.contains(&name) {
            continue;
        }
        let path = aside.join(name);
        let not_carried = |why: String| format!("Not carried over: {} ({why}).", path.display());
        let (file, size) = match secure_dir::open_trusted_file(&path, &env.trust) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                progress.say(not_carried(format!("it cannot be opened: {e}")));
                continue;
            }
            Ok(Err(refused)) => {
                progress.say(not_carried(format!("it {refused}")));
                continue;
            }
            Ok(Ok(opened)) => opened,
        };
        // Judged by the size Windows reports before a byte is read, and
        // again by what was read, in case the file grew in between.
        let too_large = || not_carried(format!("it is larger than the {max} bytes accepted"));
        if size > max {
            progress.say(too_large());
            continue;
        }
        let mut bytes = Vec::new();
        let read = file.take(max.saturating_add(1)).read_to_end(&mut bytes);
        if bytes.len() as u64 > max {
            progress.say(too_large());
            continue;
        }
        if let Err(e) = read {
            progress.say(not_carried(format!("it could not be read: {e}")));
            continue;
        }
        write_carried(env, data_dir, name, &bytes).map_err(|e| {
            format!(
                "{name} from {} could not be written to the new data folder {}: it {e}. The \
                 file is still in the folder that was set aside. A later install does not \
                 carry it over by itself: to keep it, copy it into the data folder from an \
                 administrator terminal before the service is started again.",
                aside.display(),
                data_dir.display()
            )
        })?;
        carried.push(name);
        progress.say(format!("Carried over {name} from {}.", aside.display()));
    }
    Ok(())
}
