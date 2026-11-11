//! Records a baseline per GPU at start and keeps it on disk.
//!
//! Read-only toward hardware. The only files written are the new app's own
//! baseline files; the old app's journal is opened for reading only and is
//! reported as an unverified hint, never as a source of factory values.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use gt_core::baseline::{BaselineValue, BaselineValueId, ModificationKind, Provenance};
use gt_core::{
    Baseline, BaselineKey, ExternalModification, GpuBackend, GpuIdentity, GpuLimits, ItemError,
    Partial,
};

/// The old app's journal file name, looked up in its own directories.
pub const LEGACY_JOURNAL_FILE: &str = "romoverride-journal.json";
/// The file this app keeps its baselines in.
pub const BASELINE_FILE: &str = "baselines.json";
/// Upper bound on how much of the old journal is read.
const LEGACY_JOURNAL_MAX_BYTES: u64 = 1024 * 1024;

fn put<T: Into<i64>>(
    values: &mut BTreeMap<BaselineValueId, BaselineValue>,
    id: String,
    value: Option<T>,
    provenance: Provenance,
) {
    if let Some(value) = value {
        let value = BaselineValue { value: Some(value.into()), provenance };
        values.insert(BaselineValueId::new(id), value);
    }
}

/// Flattens the limits the hardware reported into baseline values. Defaults
/// and ranges are `hardware_default`; live values are `observed_current`.
pub fn values_from_limits(limits: &GpuLimits) -> BTreeMap<BaselineValueId, BaselineValue> {
    use Provenance::{HardwareDefault as Hw, ObservedCurrent as Cur};
    let mut m = BTreeMap::new();
    if let Some(p) = &limits.power {
        put(&mut m, "power_limit_min_mw".into(), p.min_power_mw, Hw);
        put(&mut m, "power_limit_default_mw".into(), p.default_power_mw, Hw);
        put(&mut m, "power_limit_max_mw".into(), p.max_power_mw, Hw);
        put(&mut m, "power_limit_current_mw".into(), p.current_power_mw, Cur);
    }
    if let Some(t) = &limits.thermal {
        put(&mut m, "temp_limit_min_mc".into(), t.min_temp_mc, Hw);
        put(&mut m, "temp_limit_default_mc".into(), t.default_temp_mc, Hw);
        put(&mut m, "temp_limit_max_mc".into(), t.max_temp_mc, Hw);
        put(&mut m, "temp_limit_current_mc".into(), t.current_temp_mc, Cur);
    }
    for c in &limits.clock_offsets {
        let domain = format!("{:?}", c.domain).to_lowercase();
        put(&mut m, format!("clock_{domain}_offset_min_khz"), c.min_offset_khz, Hw);
        put(&mut m, format!("clock_{domain}_offset_max_khz"), c.max_offset_khz, Hw);
        put(&mut m, format!("clock_{domain}_offset_current_khz"), c.current_offset_khz, Cur);
    }
    for f in &limits.fans {
        let i = f.index;
        put(&mut m, format!("fan_{i}_min_percent"), f.min_percent, Hw);
        put(&mut m, format!("fan_{i}_max_percent"), f.max_percent, Hw);
        put(&mut m, format!("fan_{i}_min_rpm"), f.min_rpm, Hw);
        put(&mut m, format!("fan_{i}_max_rpm"), f.max_rpm, Hw);
    }
    for r in &limits.voltage_rails {
        let i = r.index;
        put(&mut m, format!("rail_{i}_min_voltage_uv"), r.min_voltage_uv, Hw);
        put(&mut m, format!("rail_{i}_max_voltage_uv"), r.max_voltage_uv, Hw);
        put(&mut m, format!("rail_{i}_current_voltage_uv"), r.current_voltage_uv, Cur);
        put(&mut m, format!("rail_{i}_min_offset_uv"), r.min_offset_uv, Hw);
        put(&mut m, format!("rail_{i}_max_offset_uv"), r.max_offset_uv, Hw);
        put(&mut m, format!("rail_{i}_current_offset_uv"), r.current_offset_uv, Cur);
    }
    m
}

/// Builds the baseline for one GPU from what its backend reports now.
///
/// `legacy_hint` is the old-journal finding, if any. When the modification
/// check itself fails the baseline is marked untrusted (fail closed).
pub fn build_baseline(
    backend: &dyn GpuBackend,
    identity: &GpuIdentity,
    legacy_hint: Option<&ExternalModification>,
    now_unix_s: u64,
) -> Partial<Baseline> {
    let limits = backend.read_limits(&identity.id);
    let found = backend.detect_modifications(&identity.id);
    let mut modifications = found.value;
    if !found.errors.is_empty() {
        let evidence: Vec<String> = found.errors.iter().map(ItemError::to_string).collect();
        modifications.push(ExternalModification {
            kind: ModificationKind::Other,
            description: "The check for changes made by other tools did not complete, so \
                          factory state cannot be confirmed."
                .into(),
            evidence: evidence.join("; "),
        });
    }
    modifications.extend(legacy_hint.cloned());
    let key = BaselineKey::from_identity(identity);
    let baseline = Baseline::new(key, values_from_limits(&limits.value), modifications, now_unix_s);
    let mut errors = limits.errors;
    errors.extend(found.errors);
    Partial::with_errors(baseline, errors)
}

/// Describes the old app's journal as an unverified hint. Pure: `bytes` is
/// what was read from `path`. Nothing in it is taken as a factory value.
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
        description: "UNVERIFIED hint: the previous app left an override journal on this \
                      machine, so it may have changed power limits before. Its contents are \
                      not verified and are not used as factory values."
            .into(),
        evidence: format!("{} ({} bytes, {shape})", path.display(), bytes.len()),
    }
}

/// Looks for the old journal in `dirs` and summarises the first one found.
/// The file is opened read-only and never created, changed or locked for write.
pub fn legacy_journal_hint(dirs: &[PathBuf]) -> Option<ExternalModification> {
    dirs.iter().find_map(|dir| {
        let path = dir.join(LEGACY_JOURNAL_FILE);
        let file = fs::OpenOptions::new().read(true).open(&path).ok()?;
        let mut bytes = Vec::new();
        match file.take(LEGACY_JOURNAL_MAX_BYTES).read_to_end(&mut bytes) {
            Ok(_) => Some(summarise_legacy_journal(&path, &bytes)),
            // It exists but cannot be read: still evidence of the old app.
            Err(_) => Some(summarise_legacy_journal(&path, &[])),
        }
    })
}

/// Why baselines could not be loaded or saved.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    #[error("{path} is not a valid baseline file ({source}); it was left untouched")]
    Corrupt { path: PathBuf, source: serde_json::Error },
    #[error("no data directory is available")]
    NoDirectory,
}

/// The result of [`persist`].
#[derive(Debug)]
pub struct Persisted {
    /// Every baseline now known: the stored ones first, then the new ones.
    pub baselines: Vec<Baseline>,
    /// Where new baselines were written; `None` when nothing new had to be written.
    pub written_to: Option<PathBuf>,
    /// Directories that were tried and failed, in order.
    pub failures: Vec<StoreError>,
}

/// Keeps only the candidates whose key is not stored yet (first one wins).
pub fn merge_new(existing: &[Baseline], candidates: Vec<Baseline>) -> Vec<Baseline> {
    let mut added: Vec<Baseline> = Vec::new();
    for candidate in candidates {
        let known = existing.iter().chain(&added).any(|b| b.key == candidate.key);
        if !known {
            added.push(candidate);
        }
    }
    added
}

/// Loads the baselines stored in `dir`. A missing file is an empty list.
pub fn load(dir: &Path) -> Result<Vec<Baseline>, StoreError> {
    let path = dir.join(BASELINE_FILE);
    match fs::read(&path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map_err(|source| StoreError::Corrupt { path, source })
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(source) => Err(StoreError::Io { path, source }),
    }
}

/// Creates a data directory that is missing. The machine data directory is
/// created protected (SYSTEM and Administrators write, Users read) or not at
/// all, so a process that may not do that never leaves behind a folder that
/// any user can write; the caller then falls back to the next directory.
fn create_dir(dir: &Path) -> std::io::Result<()> {
    if dir.exists() || dir != gt_platform::dirs::machine_data_dir() {
        return fs::create_dir_all(dir);
    }
    let trust = gt_platform::secure_dir::Trust::machine();
    gt_platform::secure_dir::create_protected_dir(dir, &trust)
        .map(|_| ())
        .map_err(std::io::Error::other)
}

/// Writes `baselines` to `dir` through a temporary file, so a failed write
/// cannot damage a file that is already there.
fn save(dir: &Path, baselines: &[Baseline]) -> Result<PathBuf, StoreError> {
    let path = dir.join(BASELINE_FILE);
    let temp = dir.join(format!("{BASELINE_FILE}.tmp"));
    let io = |at: &Path, source| StoreError::Io { path: at.to_path_buf(), source };
    create_dir(dir).map_err(|e| io(dir, e))?;
    let json = serde_json::to_vec_pretty(baselines)
        .map_err(|source| StoreError::Corrupt { path: path.clone(), source })?;
    fs::write(&temp, json).map_err(|e| io(&temp, e))?;
    fs::rename(&temp, &path).map_err(|e| {
        let _ = fs::remove_file(&temp);
        io(&path, e)
    })?;
    Ok(path)
}

/// Stores the candidates whose key is new, in the first directory of `dirs`
/// that accepts the write. A baseline already stored in any directory is
/// never replaced; a directory whose file is corrupt is skipped, not rewritten.
pub fn persist(dirs: &[PathBuf], candidates: Vec<Baseline>) -> Persisted {
    let mut failures = Vec::new();
    let mut loaded: Vec<(&PathBuf, Vec<Baseline>)> = Vec::new();
    for dir in dirs {
        match load(dir) {
            Ok(list) => loaded.push((dir, list)),
            Err(error) => failures.push(error),
        }
    }
    let mut baselines: Vec<Baseline> = Vec::new();
    for (_, list) in &loaded {
        let fresh = merge_new(&baselines, list.clone());
        baselines.extend(fresh);
    }
    let added = merge_new(&baselines, candidates);
    let mut written_to = None;
    if !added.is_empty() {
        for (dir, list) in &loaded {
            let mut content = list.clone();
            content.extend(added.iter().cloned());
            match save(dir, &content) {
                Ok(path) => {
                    written_to = Some(path);
                    break;
                }
                Err(error) => failures.push(error),
            }
        }
        if written_to.is_none() && loaded.is_empty() {
            failures.push(StoreError::NoDirectory);
        }
    }
    baselines.extend(added);
    Persisted { baselines, written_to, failures }
}

/// The data directories in preference order: machine-wide, then per-user.
pub fn data_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![gt_platform::dirs::machine_data_dir()];
    dirs.extend(gt_platform::dirs::user_data_dir());
    dirs
}

/// What [`record_at_start`] produced.
#[derive(Debug)]
pub struct StartRecord {
    pub persisted: Persisted,
    /// Per-GPU read problems met while building the baselines.
    pub errors: Vec<ItemError>,
}

/// Builds a baseline for every discovered GPU and stores the new ones.
pub fn record_at_start(gpus: &[crate::discovery::DiscoveredGpu]) -> StartRecord {
    let hint = legacy_journal_hint(&gt_platform::dirs::legacy_data_dirs());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut errors = Vec::new();
    let mut candidates = Vec::new();
    for gpu in gpus {
        let built = build_baseline(&gpu.backend, &gpu.identity, hint.as_ref(), now);
        let id = &gpu.identity.id;
        errors.extend(built.errors.into_iter().map(|e| ItemError::new(format!("{id}/{}", e.item), e.error)));
        candidates.push(built.value);
    }
    StartRecord { persisted: persist(&data_dirs(), candidates), errors }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{identity, Fake};
    use gt_core::GpuError;

    fn baseline(driver: &str, fake: &Fake, hint: Option<&ExternalModification>) -> Baseline {
        build_baseline(fake, &identity("g0", 0x10de, driver), hint, 42).value
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gt-engine-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn clean_machine_gives_a_trusted_baseline_with_provenance() {
        let b = baseline("1", &Fake::default(), None);
        assert!(b.trusted);
        assert_eq!(b.recorded_at_unix_s, 42);
        let get = |id: &str| b.values[&BaselineValueId::new(id)];
        assert_eq!(get("power_limit_default_mw").value, Some(2_000));
        assert_eq!(get("power_limit_default_mw").provenance, Provenance::HardwareDefault);
        assert_eq!(get("power_limit_current_mw").provenance, Provenance::ObservedCurrent);
        assert!(!b.values.contains_key(&BaselineValueId::new("temp_limit_default_mc")));
    }

    #[test]
    fn modifications_failed_checks_and_the_journal_hint_all_untrust() {
        let hint = summarise_legacy_journal(Path::new("old.json"), br#"{"a":1,"b":[2]}"#);
        assert_eq!(hint.kind, ModificationKind::OtherToolState);
        assert!(hint.description.starts_with("UNVERIFIED"));
        assert!(hint.evidence.contains("2 top-level keys [a, b]"), "{}", hint.evidence);
        let b = baseline("1", &Fake::default(), Some(&hint));
        assert!(!b.trusted);
        assert_eq!(b.modifications, [hint]);

        let failing =
            Fake { modification_error: Some(GpuError::other("denied")), ..Fake::default() };
        let built = build_baseline(&failing, &identity("g0", 0x10de, "1"), None, 0);
        assert!(!built.value.trusted);
        assert_eq!(built.value.modifications[0].kind, ModificationKind::Other);
        assert_eq!(built.errors.len(), 1);
        let garbage = summarise_legacy_journal(Path::new("old.json"), b"\x00nope");
        assert!(garbage.evidence.contains("not readable as JSON"));
    }

    #[test]
    fn journal_lookup_reads_without_changing_the_file() {
        let dir = temp_dir("journal");
        assert!(legacy_journal_hint(&[dir.clone()]).is_none());
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(LEGACY_JOURNAL_FILE), b"[1,2,3]").unwrap();
        let hint = legacy_journal_hint(&[temp_dir("absent"), dir.clone()]).unwrap();
        assert!(hint.evidence.contains("JSON array with 3 entries"));
        assert_eq!(fs::read(dir.join(LEGACY_JOURNAL_FILE)).unwrap(), b"[1,2,3]");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_existing_baseline_for_the_same_key_is_never_overwritten() {
        let dir = temp_dir("keep");
        let first = baseline("1", &Fake::default(), None);
        let stored = persist(&[dir.clone()], vec![first.clone()]);
        assert_eq!(stored.written_to, Some(dir.join(BASELINE_FILE)));
        // Same key later, now looking modified: the stored one stays.
        let hint = summarise_legacy_journal(Path::new("old.json"), b"{}");
        let again = persist(&[dir.clone()], vec![baseline("1", &Fake::default(), Some(&hint))]);
        assert!(again.written_to.is_none());
        assert_eq!(again.baselines, [first.clone()]);
        // A new driver is a new key: added, old one kept.
        let newer = baseline("2", &Fake::default(), None);
        let both = persist(&[dir.clone()], vec![newer.clone()]);
        assert_eq!(load(&dir).unwrap(), [first, newer]);
        assert_eq!(both.baselines.len(), 2);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn falls_back_to_the_next_directory_and_leaves_a_corrupt_file_alone() {
        let root = temp_dir("fallback");
        fs::create_dir_all(&root).unwrap();
        // A file where the first directory should be makes it unwritable.
        let blocked = root.join("blocked");
        fs::write(&blocked, b"x").unwrap();
        let user = root.join("user");
        let b = baseline("1", &Fake::default(), None);
        let out = persist(&[blocked.clone(), user.clone()], vec![b.clone()]);
        assert_eq!(out.written_to, Some(user.join(BASELINE_FILE)));
        assert!(!out.failures.is_empty());
        assert_eq!(load(&user).unwrap(), [b.clone()]);

        let corrupt = root.join("corrupt");
        fs::create_dir_all(&corrupt).unwrap();
        fs::write(corrupt.join(BASELINE_FILE), b"not json").unwrap();
        let out = persist(&[corrupt.clone()], vec![b]);
        assert!(out.written_to.is_none());
        assert!(matches!(out.failures[0], StoreError::Corrupt { .. }));
        assert_eq!(fs::read(corrupt.join(BASELINE_FILE)).unwrap(), b"not json");
        fs::remove_dir_all(&root).unwrap();
    }
}
