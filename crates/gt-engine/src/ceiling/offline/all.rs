//! The offline removal with `all`: every `romOverride` value of every
//! NVIDIA adapter, saved to a file in the data folder first, then deleted;
//! and every open override journal settled as without `all`.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use gt_platform::class_key::{is_nvidia, ClassKeyAdapter};
use gt_platform::secure_dir::Trust;
use serde::{Deserialize, Serialize};

use super::{
    delete_all, find_ours, hex, open_journals, record_first, settle, value_of, OfflineRegistry,
    OfflineReport, OfflineValue, Removal, SAVED_OVERRIDES_PREFIX,
};
use crate::trusted;
use crate::tuning::store::{self as tuning_store, Versioned, TUNING_FILE_VERSION};
use crate::tuning::{unix_now, TuningStoreError};

/// One value saved by `--all` before it was deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedValue {
    /// The driver key under the display class key.
    pub subkey: String,
    /// The adapter's matching device id as stored.
    pub matching_device_id: String,
    /// The adapter's description as stored.
    pub driver_desc: String,
    /// The value's name as stored.
    pub name: String,
    /// The value's bytes, as lowercase hexadecimal text.
    pub data_hex: String,
}

/// The file `--all` saves every value to before it deletes any.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SavedOverrides {
    /// The file version, [`TUNING_FILE_VERSION`].
    pub version: u32,
    /// When the values were saved, in seconds since the Unix epoch.
    pub saved_at_unix_s: u64,
    /// The run of Windows they were saved in, when it could be told.
    pub boot_session: Option<u64>,
    /// Every value, as it was in the key.
    pub values: Vec<SavedValue>,
}

impl Versioned for SavedOverrides {
    fn version(&self) -> u32 {
        self.version
    }
}

/// The value `name` with `data` in `adapter`, as the file of saved values
/// holds it. Pure.
pub(super) fn saved_value(adapter: &ClassKeyAdapter, name: &str, data: &[u8]) -> SavedValue {
    SavedValue {
        subkey: adapter.subkey.clone(),
        matching_device_id: adapter.matching_device_id.clone(),
        driver_desc: adapter.driver_desc.clone(),
        name: name.to_owned(),
        data_hex: hex(data),
    }
}

/// The file of saved values, with nothing in it yet, as of now. Reads the
/// run of Windows from `registry`.
pub(super) fn saved_now(registry: &dyn OfflineRegistry) -> SavedOverrides {
    SavedOverrides {
        version: TUNING_FILE_VERSION,
        saved_at_unix_s: unix_now(),
        boot_session: registry.boot_session(),
        values: Vec::new(),
    }
}

/// Writes `saved` to a new file in `dir`, named with the time, and flushes
/// it. Returns its path. A file of the same name that is there already is
/// never replaced. Also the file of `remove_foreign_override`
/// ([`super::foreign`]).
pub(super) fn write_saved(dir: &Path, trust: &Trust, saved: &SavedOverrides) -> Result<PathBuf, String> {
    let millis = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let name = format!("{SAVED_OVERRIDES_PREFIX}{millis}.json");
    let path = trusted::file_in(dir, &name);
    if path.exists() {
        return Err(format!("{} is there already", path.display()));
    }
    tuning_store::save(dir, &name, trust, saved).map_err(|error: TuningStoreError| {
        format!("the values could not be saved to {} ({error})", path.display())
    })?;
    Ok(path)
}

/// The offline removal with `all`.
pub(super) fn remove_all(
    dir: &Path,
    trust: &Trust,
    registry: &dyn OfflineRegistry,
) -> OfflineReport {
    let removal = Removal::all();
    let mut report = OfflineReport::new(removal.mode);
    if let Err(error) = tuning_store::ensure_dir(dir, trust) {
        report.refused = Some(format!(
            "the data folder {} cannot be used ({error}), so the values could not be saved first",
            dir.display()
        ));
        return report;
    }
    let mut open = match open_journals(dir, trust, removal.mode, &mut report) {
        Ok(open) => open,
        Err(why) => {
            report.refused = Some(why);
            return report;
        }
    };
    let adapters = match registry.adapters() {
        Ok(adapters) => adapters,
        Err(error) => {
            report.refused =
                Some(format!("the display adapters' driver keys could not be read ({error})"));
            return report;
        }
    };
    let nvidia: Vec<&ClassKeyAdapter> = adapters.iter().filter(|a| is_nvidia(a)).collect();
    let mut saved = saved_now(registry);
    let mut targets = Vec::new();
    for adapter in &nvidia {
        for value in &adapter.override_values {
            saved.values.push(saved_value(adapter, &value.name, &value.data));
            targets.push(value_of(adapter, &value.name, &value.data));
        }
    }
    find_ours(&mut open, &adapters, removal.who, &mut report);
    if targets.is_empty() {
        report.notes.push(
            "No NVIDIA display adapter has a romOverride value: nothing was saved or deleted."
                .to_owned(),
        );
    } else {
        match write_saved(dir, trust, &saved) {
            Ok(path) => report.backup = Some(path),
            Err(why) => {
                report.refused = Some(why);
                return report;
            }
        }
    }
    // Every journal first, before any value goes; one that cannot record it
    // stops the removal, since every value would go.
    if let Some(why) = record_first(dir, trust, &mut open, removal, &mut report) {
        report.refused = Some(why);
        return report;
    }
    let own = |value: &OfflineValue| {
        let same = |o: &OfflineValue| o.subkey == value.subkey && o.name == value.name;
        open.iter().flat_map(|entry| &entry.ours).any(same)
    };
    let gone = delete_all(registry, targets, &mut report);
    // A value of another tool's may have been loaded by the driver: nobody
    // can say in which run of Windows it was written.
    if gone.iter().any(|value| !own(value)) {
        report.restart_needed = true;
    }
    if open.is_empty() {
        report.notes.push("No open override journal of GPUTuner was there to update.".to_owned());
    }
    settle(dir, trust, registry, open, &gone, removal, &mut report);
    report
}
