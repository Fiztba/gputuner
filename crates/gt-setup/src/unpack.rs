//! The setup's step 3 and the folder side of step 5: the unpack folder
//! beside the program folder, the files written into it from the payload
//! and read back, their removal afterwards, and the removal of folders an
//! interrupted setup left.
//!
//! The unpack folder is named `GPUTuner2-setup.` and sixteen random hex
//! digits, beside the program folder (derived from its path as the staging
//! folder's is: the same parent, its name with a part added). It is created
//! new, in one step, with the owner and the access list the staging folder
//! is created with: [`UNPACK_KIND`] under the environment's trust, through
//! the same `secure_dir` calls `service stage` uses. A folder of that name
//! already there stops the setup. Each file is created new with the same
//! kind ([`secure_dir::create_new_file`]: owner and protected access list
//! set in the creating call, no sharing), written piece by piece from the
//! payload, flushed, then opened again through the file check
//! ([`secure_dir::open_trusted_file`]), read back and compared by length
//! and SHA-256 with the payload's values. No file is whole in memory.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use gt_platform::secure_dir::{self, Kind, SecureDirError, Trust};
use gt_platform::CLI_EXE_NAME;

use crate::codec::Decompress;
use crate::payload::{payload_name, Entry, Payload, MAX_PIECE};
use crate::sha256::Sha256;

/// The kind the unpack folder and its files are created with: the staging
/// folder's (`gt-cli`'s `STAGING_KIND`). The trusted accounts have full
/// control; the local Users group may read the folder's own attributes and
/// security and nothing in it.
pub const UNPACK_KIND: Kind = Kind::Data;

/// What is added to the program folder's name, before the random digits,
/// to name an unpack folder.
pub const UNPACK_INFIX: &str = "-setup.";

/// How many random hexadecimal digits end an unpack folder's name.
pub const RANDOM_DIGITS: usize = 16;

/// How much of a file is read at a time when it is read back.
const READ_BACK_CHUNK: usize = 1024 * 1024;

/// The start of every unpack folder's name for `program_dir`
/// (`GPUTuner2-setup.`). `None` for a path without a last part. Pure.
pub fn unpack_prefix(program_dir: &Path) -> Option<String> {
    let name = program_dir.file_name()?.to_str()?;
    Some(format!("{name}{UNPACK_INFIX}"))
}

/// The unpack folder for `program_dir` with the random part `digits`, which
/// must be [`RANDOM_DIGITS`] hexadecimal digits. Pure.
pub fn unpack_dir(program_dir: &Path, digits: &str) -> Option<PathBuf> {
    let well_formed =
        digits.len() == RANDOM_DIGITS && digits.bytes().all(|b| b.is_ascii_hexdigit());
    if !well_formed {
        return None;
    }
    Some(program_dir.with_file_name(format!("{}{digits}", unpack_prefix(program_dir)?)))
}

/// What became of the folders an interrupted setup left.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Leftovers {
    /// The folders that were removed.
    pub removed: Vec<PathBuf>,
    /// One sentence for each folder that was left, naming it and saying
    /// why.
    pub left: Vec<String>,
}

/// Removes every folder an interrupted setup left beside the program
/// folder (a name that starts with [`unpack_prefix`]) when it passes the
/// trust check and holds nothing but plain files with payload names (the
/// three programs, the window and its libraries): those files by name,
/// `gputuner.exe` first, then the folder. When
/// `gputuner.exe` cannot be removed (an install is running from the folder:
/// another setup's, which the setup's mutex should already have kept out),
/// nothing in the folder is touched. Any other is left as it is and named.
pub fn clear_leftovers(program_dir: &Path, trust: &Trust) -> Leftovers {
    let mut leftovers = Leftovers::default();
    let (Some(parent), Some(prefix)) = (program_dir.parent(), unpack_prefix(program_dir)) else {
        return leftovers;
    };
    let prefix = prefix.to_ascii_lowercase();
    let Ok(listing) = std::fs::read_dir(parent) else {
        // Nothing can have been left in a folder that cannot be listed;
        // creating the unpack folder in it will say what is wrong.
        return leftovers;
    };
    let mut found: Vec<PathBuf> = listing
        .filter_map(Result::ok)
        .filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| name.to_ascii_lowercase().starts_with(&prefix))
        })
        .map(|entry| entry.path())
        .collect();
    found.sort();
    for dir in found {
        match remove_leftover(&dir, trust) {
            Ok(()) => leftovers.removed.push(dir),
            Err(why) => leftovers.left.push(format!(
                "A folder an earlier setup may have left, {}, was left as it is: {why}",
                dir.display()
            )),
        }
    }
    leftovers
}

/// Removes one leftover folder under the conditions of [`clear_leftovers`],
/// or says why it was not removed.
fn remove_leftover(dir: &Path, trust: &Trust) -> Result<(), String> {
    secure_dir::check_dir(dir, trust).map_err(|e| format!("it {e}."))?;
    let mut names = Vec::new();
    let listing = std::fs::read_dir(dir).map_err(|e| format!("it could not be listed ({e})."))?;
    for entry in listing {
        let entry = entry.map_err(|e| format!("it could not be listed ({e})."))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // The type of the entry itself: a link is not followed.
        let plain_file = entry.file_type().is_ok_and(|kind| kind.is_file());
        if !plain_file {
            return Err(format!("it holds {name}, which is not a plain file."));
        }
        let Some(known) = payload_name(&name) else {
            return Err(format!("it holds {name}, which a setup does not write there."));
        };
        names.push((known, name));
    }
    // The command line program first: a setup whose install is still
    // running from this folder holds it (it is the running program's
    // image), and then nothing in the folder is touched.
    names.sort_by_key(|(known, _)| *known != CLI_EXE_NAME);
    if let Some((_, cli)) = names.first().filter(|(known, _)| *known == CLI_EXE_NAME) {
        std::fs::remove_file(dir.join(cli)).map_err(|e| {
            format!(
                "it is in use: {cli} could not be removed ({e}), so nothing in it was touched. \
                 An install may still be running from it."
            )
        })?;
    }
    let mut kept = Vec::new();
    for (known, name) in &names {
        if *known == CLI_EXE_NAME {
            continue;
        }
        if let Err(e) = std::fs::remove_file(dir.join(name)) {
            kept.push(format!("{name} ({e})"));
        }
    }
    if !kept.is_empty() {
        return Err(format!("these could not be removed: {}.", kept.join(", ")));
    }
    std::fs::remove_dir(dir).map_err(|e| format!("it was emptied but not removed ({e})."))
}

/// Creates the unpack folder `dir` new, with [`UNPACK_KIND`] under `trust`,
/// and checks it. A folder of that name already there stops it, and
/// nothing in that folder is touched.
pub fn create_unpack_dir(dir: &Path, trust: &Trust) -> Result<(), String> {
    let shown = dir.display();
    match secure_dir::create_protected_dir(dir, trust, UNPACK_KIND) {
        Ok(true) => {}
        Ok(false) => {
            return Err(format!(
                "Something named {shown} is already there. The setup uses only a folder it has \
                 just created, so it stopped and changed nothing in it."
            ))
        }
        Err(e) => return Err(format!("The folder {shown} could not be created: {e}.")),
    }
    if let Err(e) = secure_dir::check_dir(dir, trust) {
        let _ = std::fs::remove_dir(dir);
        return Err(format!("The folder {shown}, just created, {e}; it was removed."));
    }
    Ok(())
}

/// Writes every file of `payload` into the unpack folder `dir` and reads
/// each back. Each path is added to `written` as soon as the file exists,
/// so that the caller can remove what is there whatever happens.
pub fn unpack_files(
    dir: &Path,
    payload: &Payload<'_>,
    codec: &dyn Decompress,
    trust: &Trust,
    written: &mut Vec<PathBuf>,
) -> Result<(), String> {
    let mut buffer = Vec::with_capacity(MAX_PIECE.min(8 * 1024 * 1024));
    for entry in &payload.files {
        let path = dir.join(entry.name);
        let shown = path.display().to_string();
        let mut file = match secure_dir::create_new_file(&path, trust, UNPACK_KIND) {
            Ok(file) => file,
            Err(SecureDirError::AlreadyExists) => {
                return Err(format!("{shown} is already there, in a folder the setup just made."))
            }
            Err(e) => return Err(format!("{shown} could not be created: it {e}.")),
        };
        written.push(path.clone());
        entry
            .read(codec, &mut buffer, &mut |piece| {
                file.write_all(piece).map_err(|e| format!("{shown} could not be written: {e}."))
            })
            .map_err(|e| format!("{shown} was not written whole: {e}."))?;
        file.sync_all().map_err(|e| format!("{shown} could not be flushed to disk: {e}."))?;
        drop(file);
        read_back(&path, entry, trust)?;
    }
    Ok(())
}

/// Opens the written file at `path` through the file check, reads it in
/// pieces and compares its length and SHA-256 with the payload's values.
pub fn read_back(path: &Path, entry: &Entry<'_>, trust: &Trust) -> Result<(), String> {
    let shown = path.display();
    let (mut file, size): (File, u64) = match secure_dir::open_trusted_file(path, trust) {
        Ok(Ok(opened)) => opened,
        Ok(Err(refused)) => return Err(format!("The unpacked file {shown} {refused}.")),
        Err(e) => return Err(format!("The unpacked file {shown} could not be opened: {e}.")),
    };
    if size != entry.length {
        return Err(format!(
            "The unpacked file {shown} is {size} bytes long, not the {} the payload states.",
            entry.length
        ));
    }
    let mut hash = Sha256::new();
    let mut chunk = vec![0u8; READ_BACK_CHUNK];
    let mut total = 0u64;
    loop {
        let read = file
            .read(&mut chunk)
            .map_err(|e| format!("The unpacked file {shown} could not be read back: {e}."))?;
        if read == 0 {
            break;
        }
        total += read as u64;
        hash.update(&chunk[..read]);
    }
    if total != entry.length || hash.finish() != entry.sha256 {
        return Err(format!(
            "The unpacked file {shown} does not hold what the payload holds (its SHA-256 or its \
             length differs)."
        ));
    }
    Ok(())
}

/// The setup's step 5 for its own folder: removes the files it wrote, by
/// name, then the folder. Says what could not be removed.
pub fn clear_up(dir: &Path, written: &[PathBuf]) -> Result<(), String> {
    let mut kept = Vec::new();
    for path in written {
        if let Err(e) = std::fs::remove_file(path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                kept.push(format!("{} ({e})", path.display()));
            }
        }
    }
    if !kept.is_empty() {
        return Err(format!(
            "These unpacked files could not be removed: {}. A later setup removes the folder {}.",
            kept.join(", "),
            dir.display()
        ));
    }
    std::fs::remove_dir(dir).map_err(|e| {
        format!(
            "The folder {} was emptied but could not be removed ({e}); a later setup removes it.",
            dir.display()
        )
    })
}
