//! What install carries over from a data folder it set aside (step 3), and
//! nothing else.
//!
//! The service keeps its state in files directly in the data folder; no
//! state is kept in a subfolder. Every name below is one the engine itself
//! reads, taken from the engine's own constants and name functions, and is
//! carried with the size cap the engine reads it with:
//!
//! | File | Name from | Cap |
//! |---|---|---|
//! | `baselines.json` | `baseline_store::BASELINE_FILE` | `MAX_BASELINE_BYTES` (1 MiB) |
//! | `settings.json` | `settings_store::SETTINGS_FILE` | `MAX_SETTINGS_BYTES` (64 KiB) |
//! | `tuning-journal.json` | `tuning::store::JOURNAL_FILE` | `MAX_TUNING_FILE_BYTES` (1 MiB) |
//! | `confirmed-writes.json` | `tuning::store::CONFIRMED_FILE` | the same |
//! | `profiles.json` | `profiles::store::PROFILES_FILE` | the same |
//! | `start-apply.json` | `profiles::store::START_APPLY_FILE` | the same |
//! | `applied-at-stop.json` | `profiles::store::APPLIED_AT_STOP_FILE` | the same |
//! | `budget.json` | `budget::file::BUDGET_FILE` | the same |
//! | `cpu-cap-journal.json` | `cpu_cap::journal::CPU_CAP_FILE` | the same |
//! | `proofs.json` | `ceiling::proofs::PROOFS_FILE` | the same |
//! | `override-<gpu>.json` | `ceiling::journal::journal_file_name` | the same |
//! | `firmware-<ids>.rom` | `ceiling::files::image_file_name` | `gt_core::FIRMWARE_IMAGE_MAX_BYTES` (2 MiB) |
//! | `firmware-<ids>.json` | `ceiling::files::record_file_name` | `MAX_IMAGE_RECORD_BYTES` (16 KiB) |
//!
//! The files that go through the engine's tuning store (`tuning::store::load`)
//! are all read with `MAX_TUNING_FILE_BYTES`, which is therefore their cap.
//!
//! A per-GPU name is carried only when it is exactly the name the engine's
//! own function gives for some GPU (or GPU model): it is decoded and made
//! again with that function, and the two must be equal, letter for letter.
//! Names are compared as the engine writes them, case included: a name that
//! differs only in case was not written by this app and stays behind.
//!
//! Not state, and so left behind: the service log (`service.log`,
//! `service.log.1`), temporary files of an interrupted write (`*.tmp`), a
//! settings file set aside as unreadable (`settings.json.corrupt`), the
//! files of values saved by the offline removal and by
//! `remove_foreign_override` (`saved-overrides-<ms>.json`, which the engine
//! writes and never reads), and anything else.

use std::io::Read;
use std::path::Path;

use gt_core::{GpuId, PciIds, FIRMWARE_IMAGE_MAX_BYTES};
use gt_engine::baseline_store::{BASELINE_FILE, MAX_BASELINE_BYTES};
use gt_engine::budget::file::BUDGET_FILE;
use gt_engine::ceiling::files::{
    image_file_name, record_file_name, IMAGE_FILE_PREFIX, MAX_IMAGE_RECORD_BYTES,
};
use gt_engine::ceiling::journal::{journal_file_name, OVERRIDE_FILE_PREFIX};
use gt_engine::ceiling::proofs::PROOFS_FILE;
use gt_engine::cpu_cap::journal::CPU_CAP_FILE;
use gt_engine::profiles::store::{APPLIED_AT_STOP_FILE, PROFILES_FILE, START_APPLY_FILE};
use gt_engine::settings_store::{MAX_SETTINGS_BYTES, SETTINGS_FILE};
use gt_engine::tuning::store::{CONFIRMED_FILE, JOURNAL_FILE, MAX_TUNING_FILE_BYTES};
use gt_platform::secure_dir::{self, Kind, SecureDirError};

use super::env::Env;
use super::{text, Progress};

/// The files with one fixed name, each with the cap the engine reads it
/// with, in the order they are carried.
pub const FIXED_STATE_FILES: [(&str, u64); 10] = [
    (BASELINE_FILE, MAX_BASELINE_BYTES),
    (SETTINGS_FILE, MAX_SETTINGS_BYTES),
    (JOURNAL_FILE, MAX_TUNING_FILE_BYTES),
    (CONFIRMED_FILE, MAX_TUNING_FILE_BYTES),
    (PROFILES_FILE, MAX_TUNING_FILE_BYTES),
    (START_APPLY_FILE, MAX_TUNING_FILE_BYTES),
    (APPLIED_AT_STOP_FILE, MAX_TUNING_FILE_BYTES),
    (BUDGET_FILE, MAX_TUNING_FILE_BYTES),
    (CPU_CAP_FILE, MAX_TUNING_FILE_BYTES),
    (PROOFS_FILE, MAX_TUNING_FILE_BYTES),
];

/// The GPU id an override journal's file name stands for, when the name is
/// exactly what [`journal_file_name`] makes of it. Pure.
fn override_gpu(name: &str) -> Option<GpuId> {
    let middle = name.strip_prefix(OVERRIDE_FILE_PREFIX)?.strip_suffix(".json")?;
    let mut bytes = Vec::with_capacity(middle.len());
    let mut rest = middle.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        if first == b'_' {
            let digits = std::str::from_utf8(after.get(..2)?).ok()?;
            bytes.push(u8::from_str_radix(digits, 16).ok()?);
            rest = &after[2..];
        } else {
            bytes.push(first);
            rest = after;
        }
    }
    let gpu = GpuId::new(String::from_utf8(bytes).ok()?);
    (journal_file_name(&gpu) == name).then_some(gpu)
}

/// The GPU model a firmware file's name stands for, with whether it is the
/// image (`.rom`) or its record (`.json`), when the name is exactly what
/// [`image_file_name`] or [`record_file_name`] makes of it. Pure.
fn firmware_model(name: &str) -> Option<(PciIds, bool)> {
    let rest = name.strip_prefix(IMAGE_FILE_PREFIX)?;
    let (stem, image) = match (rest.strip_suffix(".rom"), rest.strip_suffix(".json")) {
        (Some(stem), _) => (stem, true),
        (_, Some(stem)) => (stem, false),
        _ => return None,
    };
    let parts: Vec<&str> = stem.split('-').collect();
    let [vendor, device, sub_vendor, sub_device, revision] = parts[..] else {
        return None;
    };
    let four = |part: &str| u16::from_str_radix(part, 16).ok();
    let optional_four = |part: &str| if part == "xxxx" { Some(None) } else { four(part).map(Some) };
    let model = PciIds {
        vendor_id: four(vendor)?,
        device_id: four(device)?,
        subsystem_vendor_id: optional_four(sub_vendor)?,
        subsystem_device_id: optional_four(sub_device)?,
        revision_id: if revision == "xx" {
            None
        } else {
            Some(u8::from_str_radix(revision, 16).ok()?)
        },
    };
    let made = if image { image_file_name(&model) } else { record_file_name(&model) };
    (made == name).then_some((model, image))
}

/// The cap a state file of the data folder is read with, `None` for a name
/// that is not one the engine reads. Pure.
pub fn state_file_cap(name: &str) -> Option<u64> {
    if let Some((_, cap)) = FIXED_STATE_FILES.iter().find(|(fixed, _)| *fixed == name) {
        return Some(*cap);
    }
    if override_gpu(name).is_some() {
        return Some(MAX_TUNING_FILE_BYTES);
    }
    match firmware_model(name) {
        Some((_, true)) => Some(FIRMWARE_IMAGE_MAX_BYTES as u64),
        Some((_, false)) => Some(MAX_IMAGE_RECORD_BYTES),
        None => None,
    }
}

/// Writes a carried-over file into the new data folder. With a service
/// registered this is done after it has stopped (until 2026-12-02 it was
/// still running here, storing its own files in the same folder through
/// the same temporary name); a write that fails in passing is still
/// tried again, a few times, after a pause.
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

/// What the folder `aside` holds: the state files to try, in the order they
/// are carried (the fixed names first, then the per-GPU ones by name), and
/// the names that are not state, sorted. An entry that is not a plain file
/// (a folder, a link) is not state.
fn sort_entries(aside: &Path) -> std::io::Result<(Vec<(String, u64)>, Vec<String>)> {
    let mut per_gpu = Vec::new();
    let mut fixed = Vec::new();
    let mut not_state = Vec::new();
    for entry in std::fs::read_dir(aside)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let plain_file = entry.file_type().is_ok_and(|kind| kind.is_file());
        match state_file_cap(&name).filter(|_| plain_file) {
            Some(cap) => match FIXED_STATE_FILES.iter().position(|(n, _)| *n == name) {
                Some(index) => fixed.push((index, name, cap)),
                None => per_gpu.push((name, cap)),
            },
            None => not_state.push(name),
        }
    }
    fixed.sort();
    per_gpu.sort();
    not_state.sort();
    let mut files: Vec<(String, u64)> = fixed.into_iter().map(|(_, n, cap)| (n, cap)).collect();
    files.extend(per_gpu);
    Ok((files, not_state))
}

/// Carries every state file over from the folder `aside` (one that was set
/// aside) into the new data folder: only when that folder is a real
/// directory owned by SYSTEM or Administrators, and only a file that passes
/// the file check within its size cap. A file already carried from an
/// earlier folder (`carried`) is not carried again, and a file the new
/// folder already holds is not replaced: the service wrote it after the
/// folder was set aside (at its next look, or as it stopped), from what it
/// held in memory, which is newer than the copy set aside. Says, line by line,
/// what was and was not carried over and what stays behind as not state. A
/// state file that is not carried over for any reason but a newer copy in
/// the new folder is a warning: the service starts without what it kept
/// there. A file that passes and cannot be written to the new folder stops
/// install.
pub fn carry_over(
    env: &Env<'_>,
    aside: &Path,
    data_dir: &Path,
    carried: &mut Vec<String>,
    progress: &mut Progress<'_>,
) -> Result<(), String> {
    // Read on the entry itself: a link is never followed to look inside.
    let refusal = match secure_dir::dir_security(aside) {
        Ok(security) if env.trust.is_trusted(&security.owner_sid) => None,
        Ok(security) => Some(format!("it is owned by {}", text::account(&security.owner_sid))),
        Err(error) => Some(format!("it {error}")),
    };
    if let Some(refusal) = refusal {
        progress.warn(format!(
            "Nothing was carried over from {}: {refusal}, and files are carried over only from \
             a folder owned by SYSTEM or Administrators.",
            aside.display()
        ));
        return Ok(());
    }
    let (files, not_state) = match sort_entries(aside) {
        Ok(sorted) => sorted,
        Err(e) => {
            progress.warn(format!(
                "Nothing was carried over from {}: it could not be listed: {e}.",
                aside.display()
            ));
            return Ok(());
        }
    };
    for (name, max) in files {
        if carried.contains(&name) {
            continue;
        }
        let path = aside.join(&name);
        let not_carried = |why: String| format!("Not carried over: {} ({why}).", path.display());
        if std::fs::symlink_metadata(data_dir.join(&name)).is_ok() {
            progress.say(not_carried(format!(
                "the new data folder already holds {name}: the service wrote it after the \
                 folder was set aside, and what it wrote is newer"
            )));
            continue;
        }
        let (file, size) = match secure_dir::open_trusted_file(&path, &env.trust) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                progress.warn(not_carried(format!("it cannot be opened: {e}")));
                continue;
            }
            Ok(Err(refused)) => {
                progress.warn(not_carried(format!("it {refused}")));
                continue;
            }
            Ok(Ok(opened)) => opened,
        };
        // Judged by the size Windows reports before a byte is read, and
        // again by what was read, in case the file grew in between.
        let too_large = || not_carried(format!("it is larger than the {max} bytes accepted"));
        if size > max {
            progress.warn(too_large());
            continue;
        }
        let mut bytes = Vec::new();
        let read = file.take(max.saturating_add(1)).read_to_end(&mut bytes);
        if bytes.len() as u64 > max {
            progress.warn(too_large());
            continue;
        }
        if let Err(e) = read {
            progress.warn(not_carried(format!("it could not be read: {e}")));
            continue;
        }
        write_carried(env, data_dir, &name, &bytes).map_err(|e| {
            format!(
                "{name} from {} could not be written to the new data folder {}: it {e}. The \
                 file is still in the folder that was set aside. A later install does not \
                 carry it over by itself: to keep it, copy it into the data folder from an \
                 administrator terminal before the service is started again.",
                aside.display(),
                data_dir.display()
            )
        })?;
        progress.say(format!("Carried over {name} from {}.", aside.display()));
        carried.push(name);
    }
    if !not_state.is_empty() {
        progress.say(format!(
            "Left in {}, because the service does not keep its state in them: {}.",
            aside.display(),
            not_state.join(", ")
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_fixed_state_file_is_known_with_the_engines_cap() {
        assert_eq!(state_file_cap("baselines.json"), Some(1024 * 1024));
        assert_eq!(state_file_cap("settings.json"), Some(64 * 1024));
        for name in [
            "tuning-journal.json",
            "confirmed-writes.json",
            "profiles.json",
            "start-apply.json",
            "applied-at-stop.json",
            "budget.json",
            "cpu-cap-journal.json",
            "proofs.json",
        ] {
            assert_eq!(state_file_cap(name), Some(MAX_TUNING_FILE_BYTES), "{name}");
        }
    }

    #[test]
    fn an_override_journal_is_known_only_by_the_name_the_engine_gives_it() {
        for gpu in ["pci-10de-2860-0100", "gpu 1/ü", "a_b", "-"] {
            let name = journal_file_name(&GpuId::new(gpu));
            assert_eq!(override_gpu(&name), Some(GpuId::new(gpu)), "{name}");
            assert_eq!(state_file_cap(&name), Some(MAX_TUNING_FILE_BYTES), "{name}");
        }
        for name in [
            "override-a_2F.json",   // upper-case digits: the engine writes lower case
            "override-a_2.json",    // a cut-off escape
            "override-a b.json",    // a byte the engine escapes
            "override-a.json.tmp",
            "Override-a.json",
            "override-a.JSON",
            "override-_ff.json",    // not UTF-8
        ] {
            assert_eq!(state_file_cap(name), None, "{name}");
        }
    }

    #[test]
    fn a_firmware_file_is_known_only_by_the_names_the_engine_gives_it() {
        let full = PciIds {
            vendor_id: 0x10de,
            device_id: 0x2860,
            subsystem_vendor_id: Some(0x1043),
            subsystem_device_id: Some(0x1bd3),
            revision_id: Some(0xa1),
        };
        let bare = PciIds {
            subsystem_vendor_id: None,
            subsystem_device_id: None,
            revision_id: None,
            ..full
        };
        for model in [full, bare] {
            assert_eq!(state_file_cap(&image_file_name(&model)), Some(2 * 1024 * 1024));
            assert_eq!(state_file_cap(&record_file_name(&model)), Some(16 * 1024));
        }
        assert_eq!(image_file_name(&full), "firmware-10de-2860-1043-1bd3-a1.rom");
        for name in [
            "firmware-10DE-2860-1043-1bd3-a1.rom",
            "firmware-10de-2860-1043-1bd3.rom",
            "firmware-10de-2860-1043-1bd3-a1-00.rom",
            "firmware-10de-2860-1043-1bd3-a1.bin",
            "firmware-10de-2860-1043-1bd3-a1.rom.tmp",
            "firmware-0010de-2860-1043-1bd3-a1.rom",
            "firmware-+0de-2860-1043-1bd3-a1.rom",
        ] {
            assert_eq!(state_file_cap(name), None, "{name}");
        }
    }

    #[test]
    fn leftovers_and_logs_are_not_state() {
        for name in [
            "service.log",
            "service.log.1",
            "settings.json.tmp",
            "settings.json.corrupt",
            "tuning-journal.json.tmp",
            "saved-overrides-1794000000123.json",
            "romoverride-journal.json",
            "Baselines.json",
            "",
        ] {
            assert_eq!(state_file_cap(name), None, "{name}");
        }
    }
}
