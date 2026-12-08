//! The staging folder: where `gputuner service stage` puts the programs
//! (and the window's libraries, when the build holds them) so that install
//! can take them from a folder only administrators can change. It sits
//! beside the program folder and is named after it, with `-staged` added (`C:\Program Files\GPUTuner2-staged` on a real machine).
//!
//! It is created with the owner and the protected access list that the
//! environment's trust gives a folder of [`Kind::Data`]: the trusted
//! accounts have full control, inherited by what is inside, and the local
//! Users group may read the folder's own attributes and security and
//! nothing else, which is what `status` needs to see that it is there and
//! to judge it. The staged files carry the trusted accounts only.
//!
//! This file holds what `stage`, `uninstall` and `status` share: the
//! folder's path, what may be in it, and its removal by uninstall.

use std::path::{Path, PathBuf};

use gt_platform::secure_dir::{self, Kind};
use gt_platform::dirs;

use super::env::Env;
use super::programs::{installed_names, is_library};
use super::{folders, Progress};

/// What is added to the program folder's name to name the staging folder.
pub const STAGING_SUFFIX: &str = "-staged";

/// The lock file `stage` holds in the staging folder while it runs, so
/// that two stages (or a stage and an uninstall) cannot interleave.
pub const STAGE_LOCK_NAME: &str = "stage.lock";

/// The kind of folder the staging folder is, for its access list.
pub const STAGING_KIND: Kind = Kind::Data;

/// The staging folder for `program_dir`: beside it, with its name and
/// [`STAGING_SUFFIX`]. `None` for a path without a last part. Pure.
pub fn staging_dir(program_dir: &Path) -> Option<PathBuf> {
    let mut name = program_dir.file_name()?.to_os_string();
    name.push(STAGING_SUFFIX);
    Some(program_dir.with_file_name(name))
}

/// What an entry of the staging folder is, judged by its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// An earlier copy of one of the programs: the three of every build
    /// and the window, which a build may come without.
    Program,
    /// An earlier copy of one of the window's libraries.
    Library,
    /// `<file>.new`, which an interrupted stage leaves.
    New,
    /// `<library>.old.<number>`: an earlier copy of one of the window's
    /// libraries that was in use when a stage took it away, renamed aside.
    Aside,
    /// The lock file, which a power failure during a stage leaves.
    Lock,
    /// Anything else.
    Unexpected,
}

/// Sorts a name in the staging folder. Names compare without regard to
/// case, as the file system does. Stage renames only a library aside, so
/// `.old.<number>` belongs here only after a library's name. Pure.
pub fn classify(name: &str) -> Entry {
    let name = name.to_ascii_lowercase();
    if name == STAGE_LOCK_NAME {
        return Entry::Lock;
    }
    for file in installed_names() {
        let Some(rest) = name.strip_prefix(file) else {
            continue;
        };
        let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        let library = is_library(file);
        return match rest {
            "" if library => Entry::Library,
            "" => Entry::Program,
            ".new" => Entry::New,
            _ if library && rest.strip_prefix(".old.").is_some_and(digits) => Entry::Aside,
            _ => Entry::Unexpected,
        };
    }
    Entry::Unexpected
}

/// The names in `dir` with what each is, sorted. An entry with an expected
/// name that is not a plain file (a folder, a link) counts as unexpected.
pub fn entries(dir: &Path) -> std::io::Result<Vec<(String, Entry)>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let plain_file = entry.file_type().is_ok_and(|kind| kind.is_file());
        found.push((name.clone(), if plain_file { classify(&name) } else { Entry::Unexpected }));
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found)
}

/// The names in `entries` that the staging folder may not hold.
pub fn unexpected(entries: &[(String, Entry)]) -> Vec<String> {
    let names = entries.iter().filter(|(_, kind)| *kind == Entry::Unexpected);
    names.map(|(name, _)| name.clone()).collect()
}

/// Uninstall's removal of the staging folder: only when it passes the trust
/// check and holds nothing but the programs and the window's libraries
/// (and what an interrupted stage leaves, and libraries renamed aside); the
/// files are removed by name, then the folder. Anything
/// else is left as it is and said. A folder that is not there is not
/// mentioned. Returns whether a staging folder is still there.
pub fn remove(env: &Env<'_>, program_dir: &Path, progress: &mut Progress<'_>) -> bool {
    let Some(dir) = staging_dir(program_dir) else {
        return false;
    };
    let shown = dir.display();
    match secure_dir::check_dir(&dir, &env.trust) {
        Ok(()) => {}
        Err(error) if error.is_not_found() => return false,
        Err(error) => {
            progress.warn(format!(
                "The staging folder {shown} is not trusted (it {error}), so nothing in it was \
                 deleted. An administrator has to remove that folder."
            ));
            return true;
        }
    }
    let lock = match folders::take_named_lock(env, &dir, STAGE_LOCK_NAME, STAGING_KIND) {
        Ok(lock) => lock,
        Err(reason) => {
            progress.warn(format!("The staging folder {shown} was left in place: {reason}"));
            return true;
        }
    };
    let found = match entries(&dir) {
        Ok(found) => found,
        Err(e) => {
            progress.warn(format!(
                "The staging folder {shown} could not be listed ({e}), so it was left in place."
            ));
            return true;
        }
    };
    let strangers = unexpected(&found);
    if !strangers.is_empty() {
        progress.warn(format!(
            "The staging folder {shown} holds what stage did not put there ({}), so it was left \
             as it is. An administrator has to remove it.",
            strangers.join(", ")
        ));
        return true;
    }
    let own_exe = env.own_exe.as_ref().ok();
    let mut left = Vec::new();
    for (name, kind) in &found {
        if *kind == Entry::Lock {
            continue;
        }
        let path = dir.join(name);
        // This program cannot delete the file it is running from.
        let is_self = own_exe.is_some_and(|exe| dirs::same_file(exe, &path).unwrap_or(false));
        if is_self || std::fs::remove_file(&path).is_err() {
            left.push(name.clone());
        }
    }
    // Closing the lock deletes it; only then can the folder be empty.
    drop(lock);
    if left.is_empty() && std::fs::remove_dir(&dir).is_ok() {
        progress.say(format!("Removed the staging folder {shown} and the copies in it."));
        return false;
    }
    if left.is_empty() {
        progress.warn(format!(
            "Emptied the staging folder {shown}; the folder itself could not be removed (a \
             terminal may have it as its current folder). From an administrator terminal: rmdir \
             \"{shown}\""
        ));
    } else {
        progress.warn(format!(
            "From the staging folder {shown}, these are still in use and were left in place: {}. \
             Close the programs that use them, then from an administrator terminal: rmdir /s \
             \"{shown}\"",
            left.join(", ")
        ));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_staging_folder_is_named_after_the_program_folder_and_sits_beside_it() {
        assert_eq!(
            staging_dir(Path::new(r"C:\Program Files\GPUTuner2")).unwrap(),
            PathBuf::from(r"C:\Program Files\GPUTuner2-staged")
        );
        assert_eq!(staging_dir(Path::new(r"C:\")), None);
    }

    #[test]
    fn only_the_programs_their_new_files_and_the_lock_belong_in_it() {
        assert_eq!(classify("gputuner.exe"), Entry::Program);
        assert_eq!(classify("GPUTuner-Service.EXE"), Entry::Program);
        assert_eq!(classify("gputuner-service.exe.new"), Entry::New);
        assert_eq!(classify("gputuner-window.exe"), Entry::Program);
        assert_eq!(classify("GPUTuner-Window.exe.new"), Entry::New);
        // Install's leftover names are not ones stage leaves.
        assert_eq!(classify("GPUTuner-window.exe.old.1"), Entry::Unexpected);
        assert_eq!(classify("stage.lock"), Entry::Lock);
        for stranger in ["install.lock", "gputuner.exe.old.123", "gputuner.exe.new2", "a.dll", ""] {
            assert_eq!(classify(stranger), Entry::Unexpected, "{stranger}");
        }
    }
}
