//! Step 10 of install, the entry under Windows' "Installed apps": after the
//! Start menu's shortcut, install writes the key
//! `HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\GPUTuner2`
//! (64-bit view) with the values of the contract's table, every value
//! written and none kept, anew on every install. An entry that cannot be
//! written is said in one line and does not fail the install. Uninstall
//! deletes the key where it removes the shortcut; a key that is not there
//! is success. `status` says whether the entry is there and names every
//! value that differs from what install writes.
//!
//! The registry is behind [`InstalledApps`](super::env::InstalledApps)
//! (the real one is in `real.rs`, through `gt_platform::installed_apps`);
//! what is here works out the values and the words.

use std::path::Path;

use gt_platform::installed_apps::{RegData, UninstallEntry};
use gt_platform::{PRODUCT_NAME, PUBLISHER, REMOVE_EXE_NAME, WINDOW_EXE_NAME};

use super::env::Env;
use super::shortcut::{self, Found};
use super::{programs, Progress};

/// The name of this step where a failed earlier step names what it did not
/// reach.
pub const STEP_TEXT: &str = "writing the entry under Installed apps (step 10)";

/// The installed files' sizes together, in KiB rounded up: every program
/// and library of the program folder that is a plain file there. Only
/// reads.
pub fn estimated_size_kib(program_dir: &Path) -> u32 {
    let bytes: u64 = programs::installed_names()
        .filter_map(|name| std::fs::symlink_metadata(program_dir.join(name)).ok())
        .filter(std::fs::Metadata::is_file)
        .map(|metadata| metadata.len())
        .sum();
    u32::try_from(bytes.div_ceil(1024)).unwrap_or(u32::MAX)
}

/// What install writes for the program folder `program_dir` as it is now:
/// the remove program in quotes as the command, the installed window as the
/// icon (the remove program when no window is installed), the files' sizes.
/// Only reads.
pub fn wanted(program_dir: &Path) -> UninstallEntry {
    let remove = program_dir.join(REMOVE_EXE_NAME);
    let window = program_dir.join(WINDOW_EXE_NAME);
    let icon = if shortcut::look(&window) == Found::PlainFile { &window } else { &remove };
    UninstallEntry {
        display_name: PRODUCT_NAME.to_owned(),
        display_version: env!("CARGO_PKG_VERSION").to_owned(),
        publisher: PUBLISHER.to_owned(),
        uninstall_string: format!("\"{}\"", remove.display()),
        install_location: program_dir.display().to_string(),
        display_icon: icon.display().to_string(),
        estimated_size_kib: estimated_size_kib(program_dir),
    }
}

/// Step 10: writes the entry, and says in one line what was done. Nothing
/// here fails the install. When the remove program is not a plain file in
/// the program folder (an install run from a program folder an earlier
/// build filled) nothing is written: the entry would name a program that is
/// not there.
pub fn write(env: &Env<'_>, program_dir: &Path, progress: &mut Progress<'_>) {
    const WITHOUT: &str = "The install is complete without it; 'gputuner service uninstall' from \
                           an administrator terminal removes GPUTuner.";
    let key = env.installed_apps.key_name();
    let remove = program_dir.join(REMOVE_EXE_NAME);
    if shortcut::look(&remove) != Found::PlainFile {
        progress.warn(format!(
            "The entry under Installed apps ({key}) was not written: the remove program {}, which \
             Windows would start to remove GPUTuner, is not there. {WITHOUT}",
            remove.display()
        ));
        return;
    }
    let entry = wanted(program_dir);
    match env.installed_apps.write(&entry) {
        Ok(()) => progress.say(format!(
            "Wrote the entry under Installed apps ({key}): {} {} by {}, removed by {}.",
            entry.display_name, entry.display_version, entry.publisher, entry.uninstall_string
        )),
        Err(reason) => progress.warn(format!(
            "The entry under Installed apps ({key}) could not be written: {reason}. {WITHOUT}"
        )),
    }
}

/// Uninstall's deletion of the entry. One that is not there is not
/// mentioned. Returns whether the entry is still there.
pub fn remove(env: &Env<'_>, progress: &mut Progress<'_>) -> bool {
    let key = env.installed_apps.key_name();
    match env.installed_apps.remove() {
        Ok(true) => {
            progress.say(format!("Removed the entry under Installed apps ({key})."));
            false
        }
        Ok(false) => false,
        Err(reason) => {
            progress.warn(format!(
                "The entry under Installed apps ({key}) could not be removed ({reason}); it was \
                 left in place."
            ));
            true
        }
    }
}

/// Uninstall's removal of the overlay from the programs that start when the
/// user who uninstalls signs in. One that is not there is not mentioned. In
/// another user's list it stays and does nothing: Windows passes over a
/// program that is not there.
pub fn remove_overlay_start(env: &Env<'_>, progress: &mut Progress<'_>) {
    match env.installed_apps.remove_overlay_start() {
        Ok(true) => progress.say("Removed the overlay from the programs that start at sign-in."),
        Ok(false) => {}
        Err(reason) => progress.warn(format!(
            "The overlay could not be taken out of the programs that start at sign-in ({reason}). \
             It starts no more, but Windows still lists it."
        )),
    }
}

/// A value's data in words, for a difference. Pure.
fn describe(data: &RegData) -> String {
    match data {
        RegData::Text(text) => format!("\"{text}\""),
        RegData::Number(number) => number.to_string(),
        RegData::Other(kind) => format!("a value of registry type {kind}"),
    }
}

/// Every difference between the values install writes (`wanted`) and those
/// `found`, one sentence each: a value that is missing or holds something
/// else, then every value install does not write. Names compare without
/// regard to case, as the registry's do. Pure.
pub fn differences(wanted: &[(&str, RegData)], found: &[(String, RegData)]) -> Vec<String> {
    let mut all = Vec::new();
    for (name, data) in wanted {
        match found.iter().find(|(there, _)| there.eq_ignore_ascii_case(name)) {
            None => all.push(format!("{name} is missing; install writes {}.", describe(data))),
            Some((_, there)) if there != data => all.push(format!(
                "{name} is {}; install writes {}.",
                describe(there),
                describe(data)
            )),
            Some(_) => {}
        }
    }
    for (name, data) in found {
        if !wanted.iter().any(|(wanted, _)| wanted.eq_ignore_ascii_case(name)) {
            all.push(format!("{name} is there ({}); install writes no such value.", describe(data)));
        }
    }
    all
}

/// What `status` says about the entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    /// Where the entry is, as Windows writes a key's path.
    pub key: String,
    /// Its values, `None` when there is no entry, or why it could not be
    /// read.
    pub found: Result<Option<Vec<(String, RegData)>>, String>,
    /// Every difference from what install writes, one sentence each; empty
    /// when there is no entry.
    pub differences: Vec<String>,
}

/// The entry for `status`. Only reads.
pub fn view(env: &Env<'_>) -> View {
    let found = env.installed_apps.read();
    let differences = match (&found, &env.program_dir) {
        (Ok(Some(values)), Ok(dir)) => differences(&wanted(dir).values(), values),
        (Ok(Some(_)), Err(reason)) => vec![format!(
            "The entry could not be compared with what install writes: the program folder cannot \
             be located ({reason})."
        )],
        _ => Vec::new(),
    };
    View { key: env.installed_apps.key_name(), found, differences }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_difference_is_named_once_and_names_compare_without_case() {
        let wanted = [
            ("DisplayName", RegData::Text("GPUTuner".to_owned())),
            ("DisplayVersion", RegData::Text("1.0.0".to_owned())),
            ("NoModify", RegData::Number(1)),
            ("NoRepair", RegData::Number(1)),
        ];
        let found = vec![
            ("displayname".to_owned(), RegData::Text("GPUTuner".to_owned())),
            ("DisplayVersion".to_owned(), RegData::Text("0.9.0".to_owned())),
            ("NoModify".to_owned(), RegData::Other(2)),
            ("Comments".to_owned(), RegData::Text("added by hand".to_owned())),
        ];
        assert_eq!(
            differences(&wanted, &found),
            [
                "DisplayVersion is \"0.9.0\"; install writes \"1.0.0\".",
                "NoModify is a value of registry type 2; install writes 1.",
                "NoRepair is missing; install writes 1.",
                "Comments is there (\"added by hand\"); install writes no such value.",
            ]
        );
        let same: Vec<(String, RegData)> =
            wanted.iter().map(|(name, data)| ((*name).to_owned(), data.clone())).collect();
        assert!(differences(&wanted, &same).is_empty());
    }
}
