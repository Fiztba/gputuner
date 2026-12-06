//! `gputuner service stage`: copies `gputuner.exe` and `gputuner-service.exe`
//! (and `gputuner-window.exe`, when the build holds one) from the folder it
//! runs from into the staging folder beside the program folder (see
//! `staging`), which only administrators can change, and prints the size
//! and SHA-256 of each copy. Install takes its programs only from such a
//! folder. A build without a window is staged without one and says so in
//! one line; the window of an earlier stage is then removed, as stage
//! replaces the folder's contents.
//!
//! The window's libraries (`gt_platform::WINDOW_LIBRARY_NAMES`) follow the
//! window, as `programs::Build` describes: staged with it when the build
//! holds all of them, refused before anything is changed when the build
//! holds some without the window or only a part of them. Libraries an
//! earlier stage put there that this build does not bring are taken away
//! (renamed aside to `<name>.old.<unix ms>` when in use), so that the
//! folder holds one build.
//!
//! Staging checks nothing about where the files came from: that is the
//! administrator's to compare, between this command and install, which it
//! does not run itself. Nothing but the staging folder is touched: no
//! service, no registry, no program or data folder.
//!
//! A staging folder that fails the trust check is set aside, as install
//! does with the data folder (`folders::fresh_folder`): the entry itself is
//! renamed, a new protected folder is made and checked, and nothing in the
//! one set aside is read or used. One that passes and holds something
//! unexpected is still refused.
//!
//! Each source file must be a real file (not a junction or link) on a disk.
//! It is opened once, with nobody allowed to write it while it is open, and
//! read whole up to [`MAX_PROGRAM_BYTES`]; what is written is exactly what
//! was read and hashed. Each copy is written to `<name>.new`, created new
//! with the staging folder's owner and access list, and flushed; only when
//! all are written is each moved over the earlier copy. Then each staged
//! file is opened through the file check, read back and its SHA-256
//! compared.
//!
//! References (Microsoft Learn):
//! - `CreateFileW`: `FILE_FLAG_OPEN_REPARSE_POINT` opens a link itself
//!   instead of what it points at; `FILE_FLAG_BACKUP_SEMANTICS` lets a
//!   folder be opened, so that one standing under a program's name is
//!   named as such; a share mode without `FILE_SHARE_WRITE` keeps every
//!   writer out while the handle is open.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew>
//! - `GetFileType`: `FILE_TYPE_DISK` is a file on a disk.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getfiletype>
//! - File attribute constants (`FILE_ATTRIBUTE_REPARSE_POINT`).
//!   <https://learn.microsoft.com/en-us/windows/win32/fileio/file-attribute-constants>

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use gt_platform::hash::sha256_hex;
use gt_platform::secure_dir::{self, SecureDirError};
use gt_platform::{dirs, CLI_EXE_NAME, SERVICE_EXE_NAME, WINDOW_EXE_NAME, WINDOW_LIBRARY_NAMES};
use serde_json::{json, Value};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    GetFileType, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_TYPE_DISK, SECURITY_IDENTIFICATION,
};

use super::env::Env;
use super::programs::{
    build_of, count_in_words, installed_names, is_library, is_there, move_with_retries,
    names_in_words, new_name, no_window_line, take_away, Build, TakenAway, MAX_PROGRAM_BYTES,
};
use super::staging::{self, Entry, STAGE_LOCK_NAME, STAGING_KIND};
use super::folders::Guarded;
use super::{checks, folders, text, winfile, ActionError, Progress, Report};

/// The name of this action in messages.
pub const STEP: &str = "Stage";

/// One staged program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedFile {
    /// The program's file name.
    pub name: &'static str,
    /// Its full path in the staging folder.
    pub path: PathBuf,
    /// Its size in bytes.
    pub size: u64,
    /// Its SHA-256, 64 lowercase hexadecimal digits.
    pub sha256: String,
}

/// What `stage` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    /// The staging folder.
    pub dir: PathBuf,
    /// The folder the programs were read from.
    pub source_dir: PathBuf,
    /// Whether the staging folder was created by this run.
    pub created: bool,
    /// Whether earlier copies were there and were replaced.
    pub replaced: bool,
    /// Every staging folder that failed the trust check and was set aside,
    /// under its new name. Nothing in them was read or used; an
    /// administrator may delete them.
    pub set_aside: Vec<PathBuf>,
    /// Whether the build holds the window (`gputuner-window.exe`) and it
    /// was staged. Without one, a window of an earlier stage was removed.
    pub window: bool,
    /// Whether the build holds the window's libraries and they were
    /// staged. Without them, libraries of an earlier stage were taken away.
    pub libraries: bool,
    /// The files, the service first, then the command line program, then
    /// the window and its libraries when the build holds them.
    pub files: Vec<StagedFile>,
    /// The command that installs from the staging folder: one line, or one
    /// line per kind of terminal when the path needs quotes.
    pub install_command: Vec<String>,
    /// Every line that was said.
    pub report: Report,
}

fn failed(message: impl Into<String>) -> ActionError {
    ActionError::failed(STEP, message)
}

/// Reads the program at `path` once and whole: a real file on a disk (not
/// a folder, junction or link), not empty and at most [`MAX_PROGRAM_BYTES`]
/// long. Nobody may write it while it is open. Read-only.
pub fn read_program(path: &Path) -> Result<Vec<u8>, String> {
    read_program_if_there(path)?.ok_or_else(|| {
        format!(
            "{} is missing. Stage needs gputuner.exe and gputuner-service.exe side by side in \
             the folder it runs from.",
            path.display()
        )
    })
}

/// [`read_program`] for a program a build may come without (the window):
/// `None` when nothing of that name is there. Anything that is there under
/// the name, a link or a folder included, is judged as [`read_program`]
/// judges it. Read-only.
pub fn read_program_if_there(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let shown = path.display();
    let opened = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_DELETE.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
        .security_qos_flags(SECURITY_IDENTIFICATION.0)
        .open(path);
    let file = match opened {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{shown} could not be opened: {e}.")),
    };
    // SAFETY: the handle belongs to `file`, which is borrowed for the call.
    if unsafe { GetFileType(HANDLE(file.as_raw_handle())) } != FILE_TYPE_DISK {
        return Err(format!("{shown} is not a file on a disk."));
    }
    let metadata = file.metadata().map_err(|e| format!("{shown} could not be inspected: {e}."))?;
    let attributes = metadata.file_attributes();
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(format!(
            "{shown} is a junction or link, not a real file. Stage reads only the program \
             itself: put the file there, not a link to it."
        ));
    }
    if attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
        return Err(format!("{shown} is a folder, not a program."));
    }
    let too_large = |size: u64| {
        format!("{shown} is {size} bytes long, more than the {MAX_PROGRAM_BYTES} bytes accepted.")
    };
    let size = metadata.len();
    if size > MAX_PROGRAM_BYTES {
        return Err(too_large(size));
    }
    let mut bytes = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
    (&file)
        .take(MAX_PROGRAM_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{shown} could not be read: {e}."))?;
    if bytes.len() as u64 > MAX_PROGRAM_BYTES {
        return Err(too_large(bytes.len() as u64));
    }
    if bytes.is_empty() {
        return Err(format!("{shown} is empty, which no program is."));
    }
    Ok(Some(bytes))
}

/// The SHA-256 of `bytes` for a message about `path`.
fn hash(bytes: &[u8], path: &Path) -> Result<String, String> {
    sha256_hex(bytes)
        .map_err(|e| format!("The SHA-256 of {} could not be worked out: {e}.", path.display()))
}

/// Writes `bytes` to the new file `<name>.new` in the staging folder and
/// flushes it to disk.
fn write_new(env: &Env<'_>, dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    let path = dir.join(new_name(name));
    let mut file = match secure_dir::create_new_file(&path, &env.trust, STAGING_KIND) {
        Ok(file) => file,
        Err(SecureDirError::AlreadyExists) => {
            return Err(format!(
                "{} is already there and could not be removed; another program has it open.",
                path.display()
            ))
        }
        Err(e) => return Err(format!("{} could not be created: it {e}.", path.display())),
    };
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| format!("{} could not be written: {e}.", path.display()))
}

/// Opens the staged file at `path` through the file check, reads it whole
/// and gives its SHA-256 and size.
fn read_back(env: &Env<'_>, path: &Path) -> Result<(String, u64), String> {
    let shown = path.display();
    let (file, _) = match secure_dir::open_trusted_file(path, &env.trust) {
        Ok(Ok(opened)) => opened,
        Ok(Err(refused)) => return Err(format!("The staged file {shown} {refused}.")),
        Err(e) => return Err(format!("The staged file {shown} could not be opened: {e}.")),
    };
    let mut bytes = Vec::new();
    file.take(MAX_PROGRAM_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("The staged file {shown} could not be read back: {e}."))?;
    Ok((hash(&bytes, path)?, bytes.len() as u64))
}

/// Takes the lock of the staging folder `dir`, which has just passed the
/// trust check ([`folders::fresh_folder`]), and makes sure it holds nothing
/// but earlier copies. Returns whether earlier copies are there, and the
/// lock.
fn prepare(env: &Env<'_>, dir: &Path) -> Result<(bool, File), String> {
    let shown = dir.display();
    let lock = folders::take_named_lock(env, dir, STAGE_LOCK_NAME, STAGING_KIND)?;
    let found = staging::entries(dir)
        .map_err(|e| format!("The staging folder {shown} could not be listed: {e}."))?;
    let strangers = staging::unexpected(&found);
    if !strangers.is_empty() {
        return Err(format!(
            "The staging folder {shown} holds what stage did not put there: {}. Stage uses the \
             folder only when it holds nothing but earlier copies of its programs, and it \
             changed nothing in it. An administrator has to remove these entries (or the \
             folder); then run stage again.",
            strangers.join(", ")
        ));
    }
    // What an interrupted stage left is removed by name; a library renamed
    // aside that is still in use stays, and install never reads it.
    for (name, kind) in &found {
        if *kind == Entry::New {
            std::fs::remove_file(dir.join(name))
                .map_err(|e| format!("{} could not be removed: {e}.", dir.join(name).display()))?;
        }
        if *kind == Entry::Aside {
            let _ = std::fs::remove_file(dir.join(name));
        }
    }
    let replaced = found.iter().any(|(_, kind)| matches!(kind, Entry::Program | Entry::Library));
    Ok((replaced, lock))
}

/// What [`put_in_place`] took away of an earlier stage.
struct TakenFromEarlier {
    /// Whether the window of an earlier stage was removed.
    window: bool,
    /// The libraries of an earlier stage that were taken away.
    libraries: Vec<&'static str>,
    /// Those of them that were in use and renamed aside, under their new
    /// names.
    set_aside: Vec<String>,
}

/// Puts the files, already read, into the staging folder: every `.new`
/// file first; then the libraries of an earlier stage that this build does
/// not bring are taken away; then each file is moved over the earlier
/// copy, in the order install moves them ([`Build::move_order`]: the
/// window's libraries first, then the window, when the build holds them);
/// last, a window of an earlier stage is removed when this build has none.
/// So the folder holds one build; returns what was taken away.
fn put_in_place(
    env: &Env<'_>,
    dir: &Path,
    contents: &[(&str, Vec<u8>)],
    build: Build,
) -> Result<TakenFromEarlier, String> {
    let remove_new_files = || {
        for name in installed_names() {
            let _ = std::fs::remove_file(dir.join(new_name(name)));
        }
    };
    for (name, bytes) in contents {
        if let Err(message) = write_new(env, dir, name, bytes) {
            remove_new_files();
            return Err(format!("{message} The staging folder holds what it held before."));
        }
    }
    let window = build.window();
    // The libraries of an earlier stage that this build does not bring go
    // before anything is moved, as the libraries move first: a failure
    // part way leaves the earlier copies with part of their libraries,
    // which install refuses, never a new window beside earlier libraries.
    let mut taken =
        TakenFromEarlier { window: false, libraries: Vec::new(), set_aside: Vec::new() };
    if !build.libraries() {
        for name in WINDOW_LIBRARY_NAMES {
            let gone = match take_away(env, dir, name, "stage") {
                Ok(gone) => gone,
                Err(message) => {
                    remove_new_files();
                    let state = if taken.libraries.is_empty() {
                        "The staging folder holds what it held before.".to_owned()
                    } else {
                        format!(
                            "Already taken away: {}. The staging folder holds the earlier copies \
                             with part of their libraries, which install refuses; run stage \
                             again.",
                            taken.libraries.join(", ")
                        )
                    };
                    return Err(format!("{message} {state}"));
                }
            };
            match gone {
                None => {}
                Some(TakenAway::Removed) => taken.libraries.push(name),
                Some(TakenAway::SetAside(aside)) => {
                    taken.libraries.push(name);
                    taken.set_aside.push(aside);
                }
            }
        }
    }
    let mut moved: Vec<&str> = Vec::new();
    for name in build.move_order() {
        let (new, target) = (dir.join(new_name(name)), dir.join(name));
        if let Err(code) = move_with_retries(env, &new, &target) {
            remove_new_files();
            let state = if moved.is_empty() {
                "The staging folder holds what it held before.".to_owned()
            } else {
                format!(
                    "Already replaced: {}. The folder now holds copies of two different builds: \
                     do not install from it before stage has run again.",
                    moved.join(", ")
                )
            };
            return Err(format!(
                "{} could not be moved into place: {}. {state}",
                new.display(),
                winfile::describe(code)
            ));
        }
        moved.push(name);
    }
    let new_files = names_in_words(&build.files());
    let earlier_window = dir.join(WINDOW_EXE_NAME);
    taken.window = !window && is_there(&earlier_window);
    if taken.window {
        std::fs::remove_file(&earlier_window).map_err(|e| {
            format!(
                "The window an earlier stage put there, {}, could not be removed: {e}. The \
                 staging folder now holds the new {new_files} and that older window: do not \
                 install from it before stage has run again.",
                earlier_window.display(),
            )
        })?;
    }
    Ok(taken)
}

/// Stages the build from the folder this program is in. Needs
/// administrator rights, as install does; without them nothing is touched.
/// The tests' short form of [`stage_from`] without a folder.
#[cfg(test)]
pub fn stage(env: &Env<'_>) -> Result<Staged, ActionError> {
    stage_from(env, None)
}

/// Stages the build (the two programs, and the window with its libraries
/// where the build holds them) from `from`, or from the folder this program is
/// in when there is none.
///
/// With `from`, a program that is already trusted (the GPUTuner that is
/// installed) stages a build it only reads: nothing from the build's
/// folder runs. Without it, this program was itself started from the
/// build's folder, with administrator rights, and cannot vouch for that
/// folder; when the folder fails the trust check, the report ends by
/// saying so and naming the other way.
pub fn stage_from(env: &Env<'_>, from: Option<&Path>) -> Result<Staged, ActionError> {
    checks::require_rights(env, "stage")?;
    let program_dir = env.program_dir.as_ref().map_err(|reason| {
        failed(format!("The program folder cannot be located: {reason}. Nothing was changed."))
    })?;
    let dir = staging::staging_dir(program_dir).ok_or_else(|| {
        failed(format!(
            "The program folder {} has no name of its own, so no staging folder can be named \
             after it. Nothing was changed.",
            program_dir.display()
        ))
    })?;
    let given;
    let (source_dir, what, instead): (&Path, &str, &str) = match from {
        Some(folder) => {
            given = std::path::absolute(folder).map_err(|error| {
                failed(format!(
                    "The folder given with --from, {}, could not be made a full path: {error}. \
                     Nothing was changed.",
                    folder.display()
                ))
            })?;
            if !given.is_dir() {
                return Err(failed(format!(
                    "The folder given with --from, {}, is not a folder that is there. Nothing \
                     was changed.",
                    given.display()
                )));
            }
            (given.as_path(), "The folder given with --from is", "Give")
        }
        None => {
            let own = env.source_dir().map_err(|reason| {
                failed(format!(
                    "The folder stage runs from cannot be found out: {reason}. Nothing was changed."
                ))
            })?;
            (own, "Stage runs from", "Run stage from")
        }
    };
    if dirs::same_file(source_dir, &dir).unwrap_or(false) {
        return Err(failed(format!(
            "{what} the staging folder {} itself, so there is nothing to copy: the \
             programs in it are already staged. {instead} the folder a build was unpacked \
             to. Nothing was changed.",
            dir.display()
        )));
    }
    if dirs::same_file(source_dir, program_dir).unwrap_or(false) {
        return Err(failed(format!(
            "{what} the program folder {}, which holds the installed programs. {instead} \
             the folder a new build was unpacked to. Nothing was changed.",
            program_dir.display()
        )));
    }

    // Each file is read once and whole; that is what is written.
    let mut contents: Vec<(&'static str, Vec<u8>)> = Vec::new();
    let mut hashes = Vec::new();
    // The window and its libraries are optional in a build; where they are
    // there, they are read and judged as the other two are.
    for name in installed_names() {
        let path = source_dir.join(name);
        let read = if name == WINDOW_EXE_NAME || is_library(name) {
            read_program_if_there(&path)
        } else {
            read_program(&path).map(Some)
        };
        let Some(bytes) = read.map_err(|m| failed(format!("{m} Nothing was changed.")))? else {
            continue;
        };
        hashes.push(hash(&bytes, &path).map_err(|m| failed(format!("{m} Nothing was changed.")))?);
        contents.push((name, bytes));
    }
    let window = contents.iter().any(|(name, _)| *name == WINDOW_EXE_NAME);
    let libraries: Vec<&str> =
        contents.iter().map(|(name, _)| *name).filter(|name| is_library(name)).collect();
    let build = build_of(source_dir, window, &libraries, "staged")
        .map_err(|problem| failed(format!("{problem} Nothing was changed.")))?;

    // A staging folder that fails the trust check is set aside, never used
    // or changed; each one set aside is said at once, so that it is named
    // even when stage stops later.
    let mut progress = Progress::new(env.hooks);
    let fresh = folders::fresh_folder(env, &dir, Guarded::Staging, &mut progress).map_err(
        |message| failed(format!("{message} Nothing else was changed.")),
    )?;
    let unchanged = if fresh.set_aside.is_empty() {
        "Nothing was changed."
    } else {
        "Apart from setting the folder aside, nothing was changed."
    };
    let (replaced, lock) =
        prepare(env, &dir).map_err(|message| failed(format!("{message} {unchanged}")))?;
    let created = fresh.created;
    let taken = put_in_place(env, &dir, &contents, build).map_err(failed)?;

    // Read back through the file check: the staged file must be what was read.
    let mut files = Vec::new();
    for ((name, bytes), expected) in contents.iter().zip(&hashes) {
        let path = dir.join(name);
        let (sha256, size) = read_back(env, &path).map_err(|m| {
            failed(format!("{m} Do not install from the staging folder; run stage again."))
        })?;
        if sha256 != *expected || size != bytes.len() as u64 {
            return Err(failed(format!(
                "The staged file {} does not hold what was read from {} (SHA-256 {sha256} \
                 instead of {expected}). Do not install from the staging folder; run stage again.",
                path.display(),
                source_dir.join(name).display()
            )));
        }
        files.push(StagedFile { name, path, size, sha256 });
    }
    drop(lock);

    let install_command = text::command_lines(&dir.join(CLI_EXE_NAME), "install");
    progress.say(if created {
        format!("Created the staging folder {}.", dir.display())
    } else if replaced {
        format!(
            "The staging folder {} passes the trust check; the earlier copies in it were replaced.",
            dir.display()
        )
    } else {
        format!("The staging folder {} passes the trust check.", dir.display())
    });
    progress.say(format!("Copied from {}:", source_dir.display()));
    for file in &files {
        progress.say(format!("  {}: {} bytes, SHA-256 {}", file.name, file.size, file.sha256));
    }
    if !window {
        let earlier = dir.join(WINDOW_EXE_NAME);
        let earlier = taken.window.then_some((earlier.as_path(), false));
        progress.say(no_window_line(source_dir, earlier));
    }
    if !taken.libraries.is_empty() {
        let mut line = format!(
            "This build holds none of the window's libraries, so those an earlier stage put in {} \
             were taken away: {}.",
            dir.display(),
            names_in_words(&taken.libraries)
        );
        if !taken.set_aside.is_empty() {
            line.push_str(&format!(
                " In use, and so renamed aside until a later stage or uninstall removes them: {}.",
                taken.set_aside.join(", ")
            ));
        }
        progress.say(line);
    }
    progress.say(trust_note(build));
    progress
        .say("When they match, install from the staging folder in this administrator terminal:");
    for line in &install_command {
        progress.say(format!("  {line}"));
    }
    progress.say(
        "Nothing else was changed: no service, no registry, no program folder and no data folder.",
    );
    // Started from the build's own folder, and that folder is not one only
    // administrators can change: this program cannot vouch for it.
    if from.is_none() && secure_dir::check_dir(source_dir, &env.trust).is_err() {
        progress.say(format!(
            "Note: this program was itself started from {}, which is not a folder that only \
             administrators can change. It ran with your administrator rights, and so did \
             anything Windows loaded from that folder with it; it cannot check that for you. \
             For a first install there is no other way, which is why the files' SHA-256 are \
             to be compared with the published values before anything in that folder is run. \
             Once GPUTuner is installed, let the installed program stage a new build, which \
             it only reads:",
            source_dir.display()
        ));
        for line in text::stage_from_lines(&program_dir.join(CLI_EXE_NAME), source_dir) {
            progress.say(format!("  {line}"));
        }
    }
    Ok(Staged {
        dir,
        source_dir: source_dir.to_path_buf(),
        created,
        replaced,
        set_aside: fresh.set_aside,
        window,
        libraries: build.libraries(),
        files,
        install_command,
        report: progress.into_report(),
    })
}

/// What the staged files are and what to compare, for the text: the two
/// programs install registers to run as SYSTEM and, when the build holds
/// one, the window, which can be started with administrator rights, with
/// its libraries, which it loads. Pure.
fn trust_note(build: Build) -> String {
    let count = count_in_words(build.files().len());
    if build.libraries() {
        format!(
            "These {count} files are what install will put in the program folder: \
             {SERVICE_EXE_NAME}, which it registers to run as SYSTEM, {CLI_EXE_NAME} and \
             {WINDOW_EXE_NAME}, which administrators run with their rights, and the window's \
             {} libraries, which the window loads. Staging checks nothing about where they came \
             from, so this is the moment to compare the {count} SHA-256 values with the ones \
             published for the release, or with a build you trust.",
            count_in_words(WINDOW_LIBRARY_NAMES.len())
        )
    } else if build.window() {
        format!(
            "These three files are what install will put in the program folder: \
             {SERVICE_EXE_NAME}, which it registers to run as SYSTEM, and {CLI_EXE_NAME} and \
             {WINDOW_EXE_NAME}, which administrators run with their rights. Staging checks \
             nothing about where they came from, so \
             this is the moment to compare the three SHA-256 values with the ones published for \
             the release, or with a build you trust."
        )
    } else {
        format!(
            "These two files are what install will register to run as SYSTEM ({SERVICE_EXE_NAME} \
             as the service). Staging checks nothing about where they came from, so this is the \
             moment to compare the two SHA-256 values with the ones published for the release, \
             or with a build you trust."
        )
    }
}

/// What `stage` did as one JSON object with `snake_case` names: the same
/// facts as the text.
pub fn to_json(staged: &Staged) -> Value {
    let files: Vec<Value> = staged
        .files
        .iter()
        .map(|file| {
            json!({
                "name": file.name,
                "path": file.path.display().to_string(),
                "size_bytes": file.size,
                "sha256": file.sha256,
            })
        })
        .collect();
    json!({
        "staging_folder": staged.dir.display().to_string(),
        "source_folder": staged.source_dir.display().to_string(),
        "created": staged.created,
        "replaced_earlier_copies": staged.replaced,
        "set_aside": staged
            .set_aside
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>(),
        "window_in_build": staged.window,
        "window_libraries_in_build": staged.libraries,
        "files": files,
        "install_command": staged.install_command,
        "checked_origin": false,
        "note": if staged.libraries {
            "These files are what install will put in the program folder: the service program, \
             which it registers to run as SYSTEM, the command line program and the window, which \
             administrators run with their rights, and the window's libraries, which the window \
             loads. Staging checks nothing about where they came from: compare the SHA-256 \
             values with the ones published for the release, or with a build you trust, before \
             install."
        } else if staged.window {
            "These three files are what install will put in the program folder: the service \
             program, which it registers to run as SYSTEM, and the command line program and the \
             window, which administrators run with their rights. Staging checks nothing about \
             where they came from: compare the SHA-256 values with the ones published for the \
             release, or with a build you trust, before install."
        } else {
            "These two files are what install will register to run as SYSTEM. Staging checks \
             nothing about where they came from: compare the SHA-256 values with the ones \
             published for the release, or with a build you trust, before install."
        },
    })
}
