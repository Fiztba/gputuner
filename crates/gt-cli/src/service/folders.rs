//! Steps 2 and 3 of install: the program folder with its lock file, and the
//! data folder, including setting an untrusted one aside (which `stage`
//! does for the staging folder too). What is carried over from a data
//! folder that was set aside is in `carry`.
//!
//! Every folder and file is created, checked, read and written through
//! `gt_platform::secure_dir`. A folder that fails the trust check is never
//! changed in place: its permissions are not reset, because whatever
//! another account put in it would then pass the check. A program folder
//! that passes it has its own access list narrowed when an earlier build
//! wrote a wider one (`secure_dir::narrow_dir`, which judges the folder
//! again on the handle it changes and never widens anything).

use std::fs::File;
use std::path::{Path, PathBuf};

use gt_platform::secure_dir::{self, Kind, SecureDirError};

pub use super::carry::carry_over;
use super::env::{Env, LOCK_FILE_NAME};
use super::{programs, text, winfile, Progress};

/// The name of step 2 in messages.
pub const STEP_PROGRAM: &str = "Step 2 (program folder)";
/// The name of step 3 in messages.
pub const STEP_DATA: &str = "Step 3 (data folder)";
/// The second half of step 3, made after step 4 when a service is
/// registered: the files of a data folder that was set aside are carried
/// over only once the old service has stopped.
pub const STEP_DATA_LATE: &str = "Step 3 (data folder: carrying the service's files over)";

/// How often an untrusted data or staging folder is set aside before the
/// action stops.
pub const SET_ASIDE_ATTEMPTS: u32 = 3;

/// What an entry of the program folder is, judged by its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// One of the programs: the three of every build and the window.
    Program,
    /// One of the window's libraries.
    Library,
    /// The lock file.
    Lock,
    /// A leftover of an earlier install: `<file>.new` or
    /// `<file>.old.<number>`, of a program or a library.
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
    for file in programs::installed_names() {
        let Some(rest) = name.strip_prefix(file) else {
            continue;
        };
        let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        return match rest {
            "" if programs::is_library(file) => Entry::Library,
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

/// What is in the program folder besides the programs, the window's
/// libraries, the lock file and install's own leftovers. A folder that another program holds open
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
/// existing one passes the trust check and holds nothing but the programs,
/// the window's libraries and install's own leftovers. Then takes the lock
/// file, which the caller holds until the action ends. When install is
/// going to copy (it runs from another folder), `replacing` names the
/// installed files it will replace or take away, in order
/// (`programs::Build::touched`), and it looks whether each can be replaced at all
/// (`programs::check_replaceable`), so that an upgrade another program
/// blocks stops here, before the service is stopped. Then it narrows the
/// folder's own access list, when an earlier build wrote a wider one (on
/// the folder only: what is inside keeps its list), and removes the
/// leftovers.
pub fn prepare_program_folder(
    env: &Env<'_>,
    dir: &Path,
    replacing: &[&str],
    progress: &mut Progress<'_>,
) -> Result<File, String> {
    let created = secure_dir::ensure_dir(dir, &env.trust, Kind::Program)
        .map_err(|e| folder_refused("program", dir, &e))?;
    let unexpected = unexpected_entries(dir)?;
    if !unexpected.is_empty() {
        return Err(format!(
            "The program folder {} holds what install did not put there: {}. Install uses the \
             folder only when it holds nothing but its programs ({}) and the window's \
             libraries. Remove these entries (or the folder), then run install again.",
            dir.display(),
            unexpected.join(", "),
            programs::names_in_words(&programs::ALL_PROGRAM_NAMES)
        ));
    }
    let lock = take_lock(env, dir)?;
    programs::check_replaceable(env, dir, replacing)?;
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

/// The name an untrusted data or staging folder is renamed to: its own name,
/// the time in seconds, and a part that cannot be predicted, so that the
/// name cannot be taken in advance.
fn aside_name(env: &Env<'_>, dir: &Path) -> String {
    let name = dir.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let seconds = env.hooks.unix_ms() / 1000;
    format!("{name}.untrusted-{seconds}-{}", secure_dir::random_suffix())
}

/// The two folders of this app that ordinary users may not enter, and so
/// the two that File Explorer offers an administrator to "Continue" into:
/// what a folder that fails the trust check is set aside for, and what
/// puts it right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guarded {
    /// The data folder, which `install` sets aside (step 3).
    Data,
    /// The staging folder, which `stage` sets aside.
    Staging,
}

impl Guarded {
    /// The folder's name in messages.
    pub fn what(self) -> &'static str {
        match self {
            Self::Data => "data",
            Self::Staging => "staging",
        }
    }

    /// The action that sets the folder aside, as typed.
    pub fn action(self) -> &'static str {
        match self {
            Self::Data => "install",
            Self::Staging => "stage",
        }
    }

    /// The kind of folder it is, for its access list.
    fn kind(self) -> Kind {
        match self {
            Self::Data => Kind::Data,
            Self::Staging => super::staging::STAGING_KIND,
        }
    }

    /// What is said after the cause, when the cause is File Explorer's
    /// entry, for a refusal or `status`: the command that puts it right.
    pub fn remedy(self) -> &'static str {
        match self {
            Self::Data => {
                "'gputuner service install' from an administrator terminal puts it right: it sets \
                 the folder aside, makes a new one and carries the service's files over"
            }
            Self::Staging => {
                "'gputuner service stage' from an administrator terminal puts it right: it sets \
                 the folder aside and makes a new one"
            }
        }
    }
}

/// What [`fresh_folder`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fresh {
    /// Whether the folder in place now was created by this run.
    pub created: bool,
    /// Every entry that was set aside, under its new name, in order.
    pub set_aside: Vec<PathBuf>,
}

/// The sentence about File Explorer for a folder that fails the trust check
/// only through the caller's own account, read again on the entry itself
/// (no link followed), `None` in every other case. `remedy` follows it.
fn explorer_cause(env: &Env<'_>, dir: &Path, remedy: &str) -> Option<String> {
    let caller = env.token.as_ref().map(|token| token.user_sid.as_str());
    let security = secure_dir::dir_security(dir).ok()?;
    text::explorer_cause(&security, &env.trust, caller, remedy)
}

/// Makes sure that `dir`, the data or staging folder, is there and passes
/// the trust check: created protected when it is missing. An entry of any
/// kind that fails the check, or cannot be inspected, is renamed aside (the
/// entry itself, never through a link, never replacing anything) to its
/// name with `.untrusted-<unix seconds>-<random>`; a new protected folder
/// is made and checked again. Nothing in what was set aside is read here.
/// After [`SET_ASIDE_ATTEMPTS`] failed attempts the action stops and names
/// the entry's owner. Each folder set aside is said as it happens.
pub fn fresh_folder(
    env: &Env<'_>,
    dir: &Path,
    folder: Guarded,
    progress: &mut Progress<'_>,
) -> Result<Fresh, String> {
    let (what, action) = (folder.what(), folder.action());
    let mut set_aside: Vec<PathBuf> = Vec::new();
    let mut attempts = 0;
    let mut last_rename_error: Option<SecureDirError> = None;
    loop {
        let created = secure_dir::create_protected_dir(dir, &env.trust, folder.kind())
            .map_err(|e| match folder {
                Guarded::Data => folder_refused("data", dir, &e),
                Guarded::Staging => {
                    format!("The staging folder {} could not be created: it {e}.", dir.display())
                }
            })?;
        let reason = match secure_dir::check_dir(dir, &env.trust) {
            Ok(()) => return Ok(Fresh { created, set_aside }),
            Err(reason) => reason,
        };
        let setting_aside = format!("setting the folder aside, as {action} does, puts that right");
        let cause = explorer_cause(env, dir, &setting_aside);
        let cause = cause.map_or_else(String::new, |sentence| format!(" {sentence}"));
        // Who owns what is in the way; `None` when it cannot be inspected.
        let owner = secure_dir::dir_security(dir).ok().map(|security| security.owner_sid);
        if attempts == SET_ASIDE_ATTEMPTS {
            let owner = owner.map_or_else(
                || "Its owner could not be read".to_owned(),
                |sid| format!("It is owned by {}", text::account(&sid)),
            );
            let rename = last_rename_error
                .map_or_else(String::new, |e| format!(" (the last rename failed: it {e})"));
            let done: Vec<String> =
                set_aside.iter().map(|path| path.display().to_string()).collect();
            let aside = match (done.is_empty(), folder) {
                (true, _) => String::new(),
                (false, Guarded::Data) => format!(
                    " Set aside before that, with what it held: {}; nothing was carried over \
                     from it yet.",
                    done.join(", ")
                ),
                (false, Guarded::Staging) => format!(
                    " Set aside before that, and safe for an administrator to delete: {}.",
                    done.join(", ")
                ),
            };
            return Err(format!(
                "The {what} folder {} is still not trusted (it {reason}) after \
                 {SET_ASIDE_ATTEMPTS} attempts to set it aside{rename}.{cause} {owner}; a process \
                 of that account may be holding it open or putting it back. End that process or \
                 remove the folder, then run {action} again.{aside}",
                dir.display()
            ));
        }
        attempts += 1;
        let new_name = aside_name(env, dir);
        match secure_dir::rename_entry_aside(dir, &new_name) {
            Ok(()) => {
                let aside = dir.with_file_name(&new_name);
                let mut line = format!(
                    "Set aside {} as {}: it {reason}.{cause}",
                    dir.display(),
                    aside.display()
                );
                if folder == Guarded::Staging {
                    line.push_str(
                        " Stage reads and uses nothing in it, and an administrator may delete it.",
                    );
                }
                progress.say(line);
                set_aside.push(aside);
            }
            Err(error) => {
                last_rename_error = Some(error);
                env.clock.sleep(env.limits.poll);
            }
        }
    }
}

/// Step 3, first half. Creates the data folder protected when it is
/// missing, and sets an untrusted one aside ([`fresh_folder`]). Returns
/// the folders that were set aside, in order, for [`carry_into_data_folder`].
pub fn prepare_data_folder(
    env: &Env<'_>,
    dir: &Path,
    progress: &mut Progress<'_>,
) -> Result<Vec<PathBuf>, String> {
    let fresh = fresh_folder(env, dir, Guarded::Data, progress)?;
    progress.say(if fresh.created {
        format!("Created the data folder {}.", dir.display())
    } else {
        format!("The data folder {} passes the trust check.", dir.display())
    });
    Ok(fresh.set_aside)
}

/// Step 3, second half. From every folder that was set aside, every state
/// file the service keeps is carried over into the data folder `dir`
/// under the contract's conditions ([`carry_over`]). With a service
/// registered, install makes this half only after that service has
/// stopped (step 4): a running service writes the same files.
pub fn carry_into_data_folder(
    env: &Env<'_>,
    set_aside: &[PathBuf],
    dir: &Path,
    progress: &mut Progress<'_>,
) -> Result<(), String> {
    let mut carried: Vec<String> = Vec::new();
    for aside in set_aside {
        carry_over(env, aside, dir, &mut carried, progress)?;
    }
    Ok(())
}
