//! Where an engine keeps its baselines and settings: the one folder it was
//! given, through the trust gate, or memory.

use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};

use gt_core::baseline::BaselineValueId;
use gt_core::Baseline;
use gt_platform::secure_dir::{self, Kind};

use super::tests::{discovery_of, gpu, temp_dir, test_trust};
use super::*;
use crate::baseline_store::{BaselineStore, BASELINE_FILE};
use crate::settings_store::SETTINGS_FILE;
use crate::testing::{identity, Fake, FakeSystem};

pub(super) fn start(
    gpus: Vec<DiscoveredGpu>,
    store: BaselineStore,
    journal: JournalFinding,
) -> Engine {
    let system = Arc::new(FakeSystem::default());
    Engine::start_with(discovery_of(gpus), store, journal, SamplerConfig::fast(5), system).unwrap()
}

fn read_only(gpus: Vec<DiscoveredGpu>, store: BaselineStore) -> Engine {
    let system = Arc::new(FakeSystem::default());
    let (journal, config) = (JournalFinding::default(), SamplerConfig::fast(5));
    Engine::read_only_with(discovery_of(gpus), store, journal, config, system).unwrap()
}

fn in_dir(dir: &Path) -> BaselineStore {
    BaselineStore::Dir { dir: dir.to_path_buf(), trust: test_trust() }
}

fn clean_gpu() -> Vec<DiscoveredGpu> {
    vec![gpu("g0", Fake { name: "fake", ..Fake::default() })]
}

/// Lets the next refresh run at once, as if the waiting times had passed.
pub(super) fn time_passes(engine: &Engine) {
    let mut live = engine.live();
    live.checked = None;
    live.rebuilt = None;
}

fn on_disk(dir: &Path) -> Vec<Baseline> {
    baseline_store::load_stored(dir, &test_trust()).unwrap()
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The line about the baseline of `g0`.
pub(super) fn baseline_line(engine: &Engine) -> String {
    let lines = engine.discovery_lines();
    lines.into_iter().find(|l| l.starts_with("baseline for g0: ")).expect("a baseline line")
}

fn default_power_mw(baseline: &Baseline) -> Option<i64> {
    baseline.values[&BaselineValueId::new("power_limit_default_mw")].value
}

/// A baseline file as another account could plant it: the trusted factory
/// record for the GPU's key, with a value of its choosing.
fn forged() -> Vec<u8> {
    let honest = &Fake::default();
    let id = identity("g0", 0x10de, "1.0");
    let mut forged = baseline_store::build_baseline(honest, &id, None, None, 1).baseline;
    let value = forged.values.get_mut(&BaselineValueId::new("power_limit_default_mw")).unwrap();
    value.value = Some(999_000);
    assert!(forged.is_trusted());
    serde_json::to_vec(&vec![forged]).unwrap()
}

#[test]
fn a_complete_baseline_is_stored_at_start_and_is_the_record_from_then_on() {
    let dir = temp_dir("store-first");
    let id = GpuId::new("g0");
    let engine = start(clean_gpu(), in_dir(&dir), JournalFinding::default());
    assert!(engine.store_failures().is_empty() && engine.errors().is_empty());
    assert_eq!(engine.store_dir(), Some(dir.as_path()));
    let first = engine.baseline(&id).expect("built at start");
    assert!(first.is_trusted());
    assert_eq!(on_disk(&dir), [first.clone()]);
    let expected =
        format!("baseline for g0: stored in {}, trusted", dir.join(BASELINE_FILE).display());
    assert_eq!(baseline_line(&engine), expected);
    // The folder the engine made is the protected one, and the machine
    // settings live in it too.
    secure_dir::check_dir(&dir, &test_trust()).unwrap();
    engine.set_adapter_rating(Some(330_000)).unwrap();
    assert_eq!(names(&dir), [BASELINE_FILE, SETTINGS_FILE]);
    drop(engine);

    // The next start finds the old app's journal. The stored record stays
    // what it was: a stored baseline is never replaced.
    let hint = baseline_store::summarise_legacy_journal(Path::new("old.json"), b"{}");
    let journal = JournalFinding { hint: Some(hint), notes: Vec::new() };
    let engine = start(clean_gpu(), in_dir(&dir), journal);
    assert_eq!(engine.baseline(&id), Some(first.clone()));
    assert_eq!(engine.settings().adapter_rating_mw, Some(330_000));
    time_passes(&engine);
    engine.refresh_baselines();
    assert_eq!(on_disk(&dir), [first]);
    assert!(engine.store_failures().is_empty() && engine.refresh_failures().is_empty());
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_incomplete_baseline_is_not_stored_and_is_stored_later_once_complete() {
    let dir = temp_dir("store-later");
    let id = GpuId::new("g0");
    // The vendor library is not up when the engine starts.
    let not_ready = Arc::new(AtomicBool::new(true));
    let fake = Fake { name: "fake", limits_not_ready: Some(not_ready.clone()), ..Fake::default() };
    let engine = start(vec![gpu("g0", fake)], in_dir(&dir), JournalFinding::default());
    // The baseline is served from memory, and nothing was stored: not even
    // the folder was made.
    assert!(engine.baseline(&id).is_some());
    assert!(!dir.exists());
    assert!(engine.store_failures().is_empty(), "holding back is not a store failure");
    let [error] = engine.errors() else { panic!("one build error: {:?}", engine.errors()) };
    assert_eq!(error.item, "g0/power_limit");
    let line = baseline_line(&engine);
    assert!(line.contains("kept in memory and not stored, because power_limit could not be read"), "{line}");
    assert!(line.contains("nvml.dll") && line.contains("it will be built again"), "{line}");
    let gpu_line = &engine.discovery_lines()[0];
    assert!(gpu_line.contains("errors: baseline power_limit: "), "{gpu_line}");

    // Built again when its time has come; while the read still fails the
    // newer build is held back as well.
    time_passes(&engine);
    engine.refresh_baselines();
    assert!(!dir.exists());
    // The library is up. Nothing happens before the waiting time is over...
    not_ready.store(false, Ordering::SeqCst);
    engine.refresh_baselines();
    assert!(!dir.exists());
    // ...and then the complete baseline is built and stored.
    time_passes(&engine);
    let complete = engine.baseline(&id).expect("built again");
    assert_eq!(on_disk(&dir), [complete.clone()]);
    assert!(baseline_line(&engine).contains("stored in"), "{}", baseline_line(&engine));
    assert!(engine.discovery_lines()[0].ends_with("; no errors"));
    assert!(engine.refresh_failures().is_empty());
    // From now on it is the record, whatever a later read does.
    not_ready.store(true, Ordering::SeqCst);
    time_passes(&engine);
    assert_eq!(engine.baseline(&id), Some(complete.clone()));
    assert_eq!(on_disk(&dir), [complete]);
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_fallback_gpus_baseline_is_untrusted_and_does_not_become_the_record() {
    let dir = temp_dir("fallback");
    let id = GpuId::new("g0");
    // An NVIDIA adapter read through Windows alone: every read succeeds and
    // no modification is found, because none can be looked for.
    let mut fallen = gpu("g0", Fake { name: "generic", ..Fake::default() });
    fallen.fallback_reason = Some(GpuError::LibraryUnavailable { library: "nvml.dll".into() });
    let engine = start(vec![fallen], in_dir(&dir), JournalFinding::default());
    let baseline = engine.baseline(&id).expect("built in memory");
    assert!(!baseline.is_trusted());
    let [entry] = &baseline.modifications[..] else { panic!("{:?}", baseline.modifications) };
    assert!(entry.description.contains("did not run"), "{}", entry.description);
    assert!(entry.description.contains("vendor backend was not available"), "{}", entry.description);
    assert_eq!(engine.report("t").gpus[0].baseline_trusted, Some(false));
    // It never reaches the file: the next discovery, with the vendor backend
    // up, records the real one.
    assert!(!dir.exists());
    time_passes(&engine);
    engine.refresh_baselines();
    assert!(!dir.exists());
    let line = baseline_line(&engine);
    assert!(line.contains("because the vendor backend was not available"), "{line}");
    assert!(line.ends_with("not trusted (1 finding)"), "{line}");
    let reason = engine.degraded().expect("a fallback asks for another discovery");
    let expected = "g0 runs on the generic backend because its vendor backend did not start \
                    (vendor library not available: nvml.dll)";
    assert_eq!(reason, expected);
}

#[test]
fn a_planted_baseline_file_in_an_untrusted_folder_is_not_read() {
    // An ordinary folder, as any user could make under ProgramData before
    // the service first runs, judged by the rule the service uses.
    let dir = temp_dir("planted");
    fs::create_dir_all(&dir).unwrap();
    let planted = forged();
    fs::write(dir.join(BASELINE_FILE), &planted).unwrap();
    let rating = br#"{"adapter_rating_mw":999000}"#;
    fs::write(dir.join(SETTINGS_FILE), rating).unwrap();
    let store = BaselineStore::Dir { dir: dir.clone(), trust: Trust::machine() };
    let id = GpuId::new("g0");

    let engine = start(clean_gpu(), store, JournalFinding::default());
    let [StoreError::Untrusted { path, .. }] = engine.store_failures() else {
        panic!("expected one untrusted folder: {:?}", engine.store_failures())
    };
    assert_eq!(path, &dir);
    // What is served is what the hardware reported, not the forged record.
    let served = engine.baseline(&id).expect("built in memory");
    assert_eq!(default_power_mw(&served), Some(2_000));
    // The settings are not taken from it either, and cannot be saved there.
    assert_eq!(engine.settings(), MachineSettings::default());
    assert!(matches!(engine.settings_failures(), [SettingsStoreError::Untrusted { .. }]));
    let refused = engine.set_adapter_rating(Some(330_000)).unwrap_err();
    assert!(matches!(refused, SetAdapterRatingError::NotSaved(SettingsStoreError::Untrusted { .. })));
    // A later attempt judges the folder again and is refused again.
    time_passes(&engine);
    engine.refresh_baselines();
    let [failure] = &engine.refresh_failures()[..] else { panic!("one failure expected") };
    assert!(failure.contains("is not trusted and is not used"), "{failure}");
    assert!(!failure.to_lowercase().contains("repair"), "{failure}");
    // The reason is told on the baseline's own line, and the same sentence
    // is not told a second time under "baselines:".
    let lines = engine.discovery_lines();
    let failure_text = engine.store_failures()[0].to_string();
    assert_eq!(lines.iter().filter(|l| l.contains(&failure_text)).count(), 1, "{lines:?}");
    let line = baseline_line(&engine);
    assert!(line.contains("kept in memory and not stored: ") && line.contains("is not trusted"), "{line}");
    // Nothing was read into use, moved, replaced or added.
    assert_eq!(fs::read(dir.join(BASELINE_FILE)).unwrap(), planted);
    assert_eq!(fs::read(dir.join(SETTINGS_FILE)).unwrap(), rating);
    assert_eq!(names(&dir), [BASELINE_FILE, SETTINGS_FILE]);
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_folder_that_is_a_junction_is_refused_and_nothing_goes_through_it() {
    let root = temp_dir("junction");
    fs::create_dir_all(&root).unwrap();
    // The target would pass on its own.
    let target = root.join("target");
    secure_dir::create_protected_dir(&target, &test_trust(), Kind::Data).unwrap();
    let link = root.join("link");
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(&target)
        .output()
        .unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));

    let engine = start(clean_gpu(), in_dir(&link), JournalFinding::default());
    let [failure @ StoreError::Untrusted { .. }] = engine.store_failures() else {
        panic!("expected one untrusted folder: {:?}", engine.store_failures())
    };
    assert!(failure.to_string().contains("junction or link"), "{failure}");
    assert!(engine.baseline(&GpuId::new("g0")).is_some(), "held in memory");
    assert!(engine.set_adapter_rating(Some(330_000)).is_err());
    time_passes(&engine);
    engine.refresh_baselines();
    assert!(names(&target).is_empty(), "nothing was written through the junction");
    drop(engine);
    fs::remove_dir(&link).unwrap();
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_store_that_failed_is_tried_again_with_the_folder_judged_afresh() {
    let root = temp_dir("blocked");
    fs::create_dir_all(&root).unwrap();
    // A file where the folder should be.
    let dir = root.join("data");
    fs::write(&dir, b"x").unwrap();
    let engine = start(clean_gpu(), in_dir(&dir), JournalFinding::default());
    assert!(matches!(engine.store_failures(), [StoreError::Untrusted { .. }]));
    let held = engine.baseline(&GpuId::new("g0")).expect("held in memory");
    assert_eq!(fs::read(&dir).unwrap(), b"x");
    // An administrator removes what was in the way.
    fs::remove_file(&dir).unwrap();
    engine.refresh_baselines();
    assert!(!dir.exists(), "not before the waiting time is over");
    time_passes(&engine);
    engine.refresh_baselines();
    assert_eq!(on_disk(&dir), [held]);
    assert!(engine.refresh_failures().is_empty());
    assert!(baseline_line(&engine).contains("stored in"), "{}", baseline_line(&engine));
    drop(engine);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn an_engine_that_only_reads_uses_the_stored_record_and_writes_nothing() {
    let dir = temp_dir("read-only");
    let id = GpuId::new("g0");
    // What the service left behind: a baseline for driver 1.0 and a rating.
    let service = start(clean_gpu(), in_dir(&dir), JournalFinding::default());
    service.set_adapter_rating(Some(330_000)).unwrap();
    let record = service.baseline(&id).unwrap();
    drop(service);
    let settings_before = fs::read(dir.join(SETTINGS_FILE)).unwrap();

    // Same driver: the stored record is the one served.
    let engine = read_only(clean_gpu(), in_dir(&dir));
    assert_eq!(engine.baseline(&id), Some(record.clone()));
    assert!(engine.store_failures().is_empty() && engine.settings_failures().is_empty());
    assert_eq!(engine.settings().adapter_rating_mw, Some(330_000));
    let refused = engine.set_adapter_rating(Some(90_000)).unwrap_err();
    assert!(
        matches!(refused, SetAdapterRatingError::NotSaved(SettingsStoreError::NoDirectory { .. })),
        "{refused}"
    );
    assert_eq!(engine.settings().adapter_rating_mw, Some(330_000));
    drop(engine);

    // A newer driver: its baseline is built in memory and never written.
    let mut newer = gpu("g0", Fake { name: "fake", ..Fake::default() });
    newer.identity = identity("g0", 0x10de, "2.0");
    let engine = read_only(vec![newer], in_dir(&dir));
    assert_ne!(engine.baseline(&id).expect("built in memory").key, record.key);
    time_passes(&engine);
    engine.refresh_baselines();
    let line = baseline_line(&engine);
    assert!(line.contains("kept in memory and not stored: this engine only reads"), "{line}");
    assert_eq!(on_disk(&dir), [record]);
    drop(engine);

    // An unusable settings file stays where it is: nothing is moved aside.
    fs::write(dir.join(SETTINGS_FILE), b"{broken").unwrap();
    let engine = read_only(clean_gpu(), in_dir(&dir));
    assert_eq!(engine.settings(), MachineSettings::default());
    assert!(matches!(engine.settings_failures(), [SettingsStoreError::Corrupt { .. }]));
    drop(engine);
    assert_eq!(names(&dir), [BASELINE_FILE, SETTINGS_FILE]);
    assert_eq!(fs::read(dir.join(SETTINGS_FILE)).unwrap(), b"{broken");
    assert_ne!(settings_before, b"{broken");

    // A folder that is not there is not created.
    let missing = temp_dir("read-only-missing");
    let engine = read_only(clean_gpu(), in_dir(&missing));
    assert!(engine.baseline(&id).is_some());
    time_passes(&engine);
    engine.refresh_baselines();
    drop(engine);
    assert!(!missing.exists());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn without_a_folder_everything_stays_in_memory() {
    let engine = start(clean_gpu(), BaselineStore::Memory, JournalFinding::default());
    assert!(engine.store_dir().is_none() && engine.store_failures().is_empty());
    assert!(engine.baseline(&GpuId::new("g0")).is_some());
    time_passes(&engine);
    engine.refresh_baselines();
    assert!(engine.refresh_failures().is_empty());
    let line = baseline_line(&engine);
    assert!(line.contains("kept in memory and not stored: this engine was started without"), "{line}");
    // Settings follow the baselines: in memory, by the caller's choice.
    assert_eq!(engine.set_adapter_rating(Some(90_000)).unwrap().adapter_rating_mw, Some(90_000));
    assert!(engine.settings_failures().is_empty());
}

#[test]
fn a_data_folder_that_cannot_be_located_refuses_a_rating_instead_of_keeping_it() {
    let mut engine = start(Vec::new(), BaselineStore::Memory, JournalFinding::default());
    engine.settings_nowhere("Windows did not give the folder".to_string(), true);
    assert!(matches!(engine.settings_failures(), [SettingsStoreError::NoDirectory { .. }]));
    let refused = engine.set_adapter_rating(Some(330_000)).unwrap_err();
    let text = refused.to_string();
    assert!(text.contains("there is no folder the settings may be stored in"), "{text}");
    assert!(text.contains("Windows did not give the folder"), "{text}");
    assert_eq!(engine.settings(), MachineSettings::default());
}
