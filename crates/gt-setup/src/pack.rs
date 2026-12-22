//! `gputuner-pack`: makes the payload from a folder that holds a build, on
//! the developer's machine. The folder must hold nothing but the programs
//! and the window's libraries: the service, the command line and the remove
//! program every build holds, the window it may hold, and with the window
//! all five of its libraries, without which it does not start (its publish
//! leaves them out when nothing changed since the last one). Anything else
//! in the folder, a sub-folder included, is refused, so that what is packed
//! is exactly what was put there.
//!
//! It does not need to resist a hostile folder: it runs on the developer's
//! machine, with the developer's rights.

use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use crate::codec::Compress;
use crate::payload::{judge_names, payload_name, write_payload, PackedFile, PIECE_SIZE};

/// What was packed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packed {
    /// Each file, in the order it was packed.
    pub files: Vec<PackedFile>,
    /// The payload's length in bytes.
    pub payload_len: u64,
    /// The payload file, as a full path.
    pub out: PathBuf,
}

/// The files of the build in `folder`, by their payload names, in a fixed
/// order: the programs, then the libraries. Refuses a name that is not a
/// program or a library of the window, a build without the four programs
/// every build holds, libraries without a window, and a window without all
/// of them.
pub fn build_files(folder: &Path) -> Result<Vec<(&'static str, PathBuf)>, String> {
    let listing = std::fs::read_dir(folder)
        .map_err(|e| format!("The folder {} could not be listed: {e}.", folder.display()))?;
    let mut found: Vec<(&'static str, PathBuf)> = Vec::new();
    let mut strangers = Vec::new();
    for entry in listing {
        let entry = entry.map_err(|e| format!("The folder {} could not be listed: {e}.", folder.display()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let plain_file = entry.file_type().is_ok_and(|kind| kind.is_file());
        match payload_name(&name) {
            Some(known) if plain_file => found.push((known, entry.path())),
            _ => strangers.push(name),
        }
    }
    if !strangers.is_empty() {
        strangers.sort();
        return Err(format!(
            "The folder {} holds what is not a program or a library of the window: {}. Put \
             only the build's files there.",
            folder.display(),
            strangers.join(", ")
        ));
    }
    let names: Vec<&str> = found.iter().map(|(name, _)| *name).collect();
    judge_names(&names).map_err(|why| format!("The folder {} is refused: {why}", folder.display()))?;
    let library = |name: &str| gt_platform::WINDOW_LIBRARY_NAMES.contains(&name);
    if names.contains(&gt_platform::WINDOW_EXE_NAME) && !names.iter().any(|name| library(name)) {
        return Err(format!(
            "The folder {} is refused: it holds the window without its libraries. Publish the \
             window afresh (delete app/GpuTuner.App/bin and obj first) and copy them too.",
            folder.display()
        ));
    }
    // The programs in their constant order, then the libraries.
    let order = |name: &str| {
        crate::payload::PROGRAM_NAMES
            .iter()
            .chain(gt_platform::WINDOW_LIBRARY_NAMES.iter())
            .position(|known| *known == name)
            .unwrap_or(usize::MAX)
    };
    found.sort_by_key(|(name, _)| order(name));
    Ok(found)
}

/// Packs the build in `folder` into the payload file `out` (created new;
/// one that exists is refused), in pieces of `piece_size` bytes.
pub fn pack(folder: &Path, out: &Path, codec: &dyn Compress, piece_size: usize) -> Result<Packed, String> {
    let out = std::path::absolute(out)
        .map_err(|e| format!("{} could not be made a full path: {e}.", out.display()))?;
    let files = build_files(folder)?;
    let mut opened: Vec<(&'static str, File)> = Vec::new();
    for (name, path) in &files {
        let file = File::open(path).map_err(|e| format!("{} could not be opened: {e}.", path.display()))?;
        opened.push((name, file));
    }
    let mut readers: Vec<(&'static str, &mut dyn Read)> =
        opened.iter_mut().map(|(name, file)| (*name, file as &mut dyn Read)).collect();
    let target = File::options()
        .write(true)
        .create_new(true)
        .open(&out)
        .map_err(|e| format!("{} could not be created (it must not exist yet): {e}.", out.display()))?;
    let mut writer = BufWriter::new(target);
    let written = write_payload(&mut readers, codec, piece_size, &mut writer)
        .and_then(|done| writer.flush().map(|()| done).map_err(|e| e.to_string()));
    match written {
        Ok((files, payload_len)) => Ok(Packed { files, payload_len, out }),
        Err(why) => {
            drop(writer);
            let _ = std::fs::remove_file(&out);
            Err(format!("The payload was not written: {why}."))
        }
    }
}

/// [`pack`] with the payload's own piece size.
pub fn pack_build(folder: &Path, out: &Path, codec: &dyn Compress) -> Result<Packed, String> {
    pack(folder, out, codec, PIECE_SIZE)
}

/// The lines the pack tool prints: each file's size and SHA-256, the
/// payload's size, and the commands that build the setup with it. Pure.
pub fn report(packed: &Packed) -> Vec<String> {
    let mut lines = Vec::new();
    for file in &packed.files {
        lines.push(format!(
            "  {}: {} bytes, SHA-256 {} ({} bytes compressed)",
            file.name, file.length, file.sha256, file.packed
        ));
    }
    lines.push(format!("Payload: {} ({} bytes)", packed.out.display(), packed.payload_len));
    lines.push("Build the setup with it, from the repository's root:".to_owned());
    let path = packed.out.display().to_string();
    lines.push(format!(
        "  PowerShell: $env:GPUTUNER_SETUP_PAYLOAD = \"{path}\"; cargo build --release -p gt-setup \
         --bin gputuner-setup --features payload"
    ));
    lines.push(format!(
        "  Git Bash:   GPUTUNER_SETUP_PAYLOAD='{path}' cargo build --release -p gt-setup --bin \
         gputuner-setup --features payload"
    ));
    lines.push(
        "Check that file's import table, delay imports and manifest, from the repository's root:"
            .to_owned(),
    );
    lines.push(
        "  PowerShell: $env:GT_SETUP_VERIFY_IMAGE = \"$PWD\\target\\release\\gputuner-setup.exe\"; \
         cargo test -p gt-setup --test image -- --nocapture"
            .to_owned(),
    );
    lines.push(
        "  Git Bash:   GT_SETUP_VERIFY_IMAGE=\"$(pwd -W)/target/release/gputuner-setup.exe\" cargo \
         test -p gt-setup --test image -- --nocapture"
            .to_owned(),
    );
    lines.push(
        "Then ship target\\release\\gputuner-setup.exe under the name GPUTuner-Setup.exe.".to_owned(),
    );
    lines
}
