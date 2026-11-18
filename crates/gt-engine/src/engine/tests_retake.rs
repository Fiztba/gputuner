//! Taking an untrusted baseline again, through the engine: in a later run
//! of Windows, or at once with a firmware image whose map proves factory.
//! On a fake backend, with the run of Windows told by a value the test
//! chooses; no hardware, no registry and no real firmware image is touched.

use std::fs;
use std::sync::atomic::AtomicBool;

use gt_core::{Baseline, BaselineKey, KeyEffect, MapError, ModificationKind};
use gt_platform::secure_dir::{self, Kind};

use super::tests::{discovery_of, gpu, temp_dir, test_trust};
use super::tests_store::{baseline_line, time_passes};
use super::*;
use crate::baseline_store::retake::{MODIFIED_AGAIN, RUN_UNKNOWN, WAITING};
use crate::baseline_store::{BaselineStore, StoredBaselines, BASELINE_FILE};
use crate::testing::{fake_map, identity, Fake, FakeCeiling, FakeSystem};

/// Three runs of Windows, as the creation time of the System process names
/// them.
pub(super) const MONDAY: u64 = 134_072_352_000_000_123;
pub(super) const TUESDAY: u64 = 134_073_216_000_000_456;
pub(super) const WEDNESDAY: u64 = 134_074_080_000_000_789;

pub(super) fn id() -> GpuId {
    GpuId::new("g0")
}

/// What a backend finds while override values are in the GPU's driver key.
pub(super) fn found() -> ExternalModification {
    ExternalModification {
        kind: ModificationKind::RomOverridePresent,
        description: "Another tool has stored power-ceiling override values in this GPU's \
                      driver key."
            .into(),
        evidence: "2 value(s): romOverride00, romOverride01".into(),
    }
}

/// The hardware of one GPU, as it stays while engines come and go: whether
/// override values are in its key, what its firmware images come to, and
/// whether its vendor library is up.
pub(super) struct Machine {
    pub modifications: Arc<Mutex<Vec<ExternalModification>>>,
    pub ceiling: FakeCeiling,
    pub not_ready: Arc<AtomicBool>,
}

impl Machine {
    /// A machine that arrives with another tool's override values in the
    /// key.
    pub(super) fn modified() -> Self {
        Self {
            modifications: Arc::new(Mutex::new(vec![found()])),
            ceiling: FakeCeiling::new(),
            not_ready: Arc::new(AtomicBool::new(false)),
        }
    }

    /// The values are removed from the key.
    pub(super) fn clean(&self) {
        self.modifications.lock().unwrap().clear();
    }

    /// The values are put into the key again.
    pub(super) fn modify(&self) {
        *self.modifications.lock().unwrap() = vec![found()];
    }

    pub(super) fn backend(&self) -> Fake {
        Fake {
            name: "fake",
            modifications_now: Some(self.modifications.clone()),
            ceiling: Some(self.ceiling.clone()),
            limits_not_ready: Some(self.not_ready.clone()),
            ..Fake::default()
        }
    }

    pub(super) fn gpu(&self, id: &str) -> DiscoveredGpu {
        gpu(id, self.backend())
    }
}

/// The service's engine over `gpus`, storing in `store`, in the run of
/// Windows `session`.
pub(super) fn service_over(
    gpus: Vec<DiscoveredGpu>,
    store: BaselineStore,
    journal: JournalFinding,
    session: Option<u64>,
) -> Engine {
    let system = Arc::new(FakeSystem::default());
    let config = SamplerConfig::new(5_000);
    let session: BootSessionSource = Arc::new(move || session);
    Engine::start_in_boot_session(discovery_of(gpus), store, journal, config, system, session)
        .unwrap()
}

pub(super) fn in_dir(dir: &Path) -> BaselineStore {
    BaselineStore::Dir { dir: dir.to_path_buf(), trust: test_trust() }
}

/// A run of the service over `dir` on `machine`, in the run of Windows
/// `session`.
pub(super) fn service(dir: &Path, machine: &Machine, session: Option<u64>) -> Engine {
    service_over(vec![machine.gpu("g0")], in_dir(dir), JournalFinding::default(), session)
}

/// The engine looks again, as it does by itself every thirty seconds.
pub(super) fn look(engine: &Engine) {
    time_passes(engine);
    engine.refresh_baselines();
}

pub(super) fn on_disk(dir: &Path) -> StoredBaselines {
    baseline_store::load_file(dir, &test_trust()).unwrap()
}

pub(super) fn key() -> BaselineKey {
    BaselineKey::from_identity(&identity("g0", 0x10de, "1.0"))
}

/// The baseline `g0` is handed.
pub(super) fn served(engine: &Engine) -> Baseline {
    engine.baseline(&id()).expect("a baseline")
}

/// The line that follows the baseline line of `g0` about its newest look,
/// when there is one.
pub(super) fn look_line(engine: &Engine) -> Option<String> {
    let lines = engine.discovery_lines();
    let about_g0 = lines.into_iter().filter(|line| line.starts_with("baseline for g0: "));
    about_g0.skip(1).find(|line| !line.starts_with("baseline for g0: note: "))
}

/// A machine whose stored baseline is untrusted, with the values gone from
/// the key since: what the first run of this build finds on a machine
/// another tool's override was removed from. The engine that stored the
/// baseline, in the run of Windows `session`, is over.
pub(super) fn stored_untrusted(name: &str, session: Option<u64>) -> (PathBuf, Machine, Baseline) {
    let (dir, machine) = (temp_dir(name), Machine::modified());
    let engine = service(&dir, &machine, session);
    let untrusted = served(&engine);
    assert!(!untrusted.is_trusted());
    assert_eq!(untrusted.modifications, [found()]);
    assert_eq!(on_disk(&dir).baselines, [untrusted.clone()]);
    drop(engine);
    machine.clean();
    (dir, machine, untrusted)
}

#[test]
fn an_untrusted_baseline_is_taken_again_in_a_later_run_of_windows_not_in_the_same_one() {
    let (dir, machine) = (temp_dir("retake-later"), Machine::modified());
    let engine = service(&dir, &machine, Some(MONDAY));
    let untrusted = served(&engine);
    assert!(!untrusted.is_trusted());
    assert!(baseline_line(&engine).ends_with("not trusted (1 finding)"));
    assert_eq!(look_line(&engine), None, "the values are still there: nothing to say");
    assert_eq!(on_disk(&dir), StoredBaselines { baselines: vec![untrusted.clone()], seen_clean: vec![] });

    // The values are removed from the key. The driver still holds what it
    // loaded, so the baseline stays what it is: the key was seen clean, and
    // the next run of Windows decides.
    machine.clean();
    look(&engine);
    assert_eq!(served(&engine), untrusted);
    assert_eq!(on_disk(&dir).seen_clean_in(&key()), Some(MONDAY));
    assert_eq!(on_disk(&dir).baselines, [untrusted.clone()]);
    let waiting = format!("baseline for g0: {WAITING}");
    assert_eq!(look_line(&engine), Some(waiting.clone()));
    assert!(waiting.contains("a new baseline is taken when a later run of Windows finds none"));
    // However often it looks in this run.
    look(&engine);
    look(&engine);
    assert_eq!(served(&engine), untrusted);
    assert_eq!(look_line(&engine), Some(waiting.clone()));
    drop(engine);
    // The service starts again in the same run of Windows: still waiting.
    let engine = service(&dir, &machine, Some(MONDAY));
    assert_eq!(served(&engine), untrusted);
    assert_eq!(look_line(&engine), Some(waiting));
    assert_eq!(on_disk(&dir).seen_clean_in(&key()), Some(MONDAY));
    drop(engine);

    // Windows has started anew, and still no modification is found: the
    // driver has loaded since with nothing in the key.
    let engine = service(&dir, &machine, Some(TUESDAY));
    let taken = served(&engine);
    assert!(taken.is_trusted() && taken.modifications.is_empty());
    assert_eq!(taken.key, untrusted.key);
    assert!(taken.recorded_at_unix_s >= untrusted.recorded_at_unix_s);
    assert_eq!(engine.report("t").gpus[0].baseline_trusted, Some(true));
    // The untrusted one is kept behind it, in memory and in the file, and
    // the wait is over.
    assert_eq!(engine.live().book.behind(&key()), [&untrusted]);
    let file = on_disk(&dir);
    assert_eq!(file.baselines, [untrusted.clone(), taken.clone()]);
    assert!(file.seen_clean.is_empty());
    assert_eq!(file.current(&key()), Some(&taken));
    // The log says that it was taken again, and why.
    let expected = format!(
        "baseline for g0: stored in {}, trusted; 1 other baseline of the same key is kept \
         behind it",
        dir.join(BASELINE_FILE).display()
    );
    assert_eq!(baseline_line(&engine), expected);
    let why = look_line(&engine).expect("a line about the retake");
    assert!(why.starts_with("baseline for g0: taken again: no modification is found"), "{why}");
    assert!(why.contains("an earlier run of Windows had found none either"), "{why}");
    assert!(why.ends_with("the untrusted baseline recorded before is kept behind it"), "{why}");
    assert!(engine.store_failures().is_empty() && engine.refresh_failures().is_empty());
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_trusted_baseline_is_never_replaced_whatever_is_found_later() {
    let (dir, machine, untrusted) = stored_untrusted("retake-never-back", Some(MONDAY));
    drop(service(&dir, &machine, Some(MONDAY)));
    let engine = service(&dir, &machine, Some(TUESDAY));
    let taken = served(&engine);
    assert!(taken.is_trusted());
    let file = on_disk(&dir);
    assert_eq!(file.baselines, [untrusted.clone(), taken.clone()]);

    // Another tool writes its values again. The trusted baseline stays the
    // record: in this run, and in every later one.
    machine.modify();
    look(&engine);
    look(&engine);
    assert_eq!(served(&engine), taken);
    // The report still tells what is found now, next to the record.
    assert_eq!(engine.report("t").gpus[0].modifications, [found()]);
    drop(engine);
    for session in [Some(TUESDAY), Some(WEDNESDAY), None] {
        let engine = service(&dir, &machine, session);
        assert_eq!(served(&engine), taken);
        look(&engine);
        assert_eq!(served(&engine), taken);
        assert_eq!(engine.live().book.behind(&key()), [&untrusted]);
        drop(engine);
    }
    // And when the values are gone once more, nothing is taken a third time.
    machine.clean();
    let engine = service(&dir, &machine, Some(MONDAY));
    look(&engine);
    assert_eq!(served(&engine), taken);
    assert_eq!(look_line(&engine), None);
    drop(engine);
    assert_eq!(on_disk(&dir), file, "the file was never written again");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn without_a_boot_session_the_runs_of_windows_prove_nothing() {
    let (dir, machine, untrusted) = stored_untrusted("retake-no-session", None);
    // No modification is found, and this run of Windows cannot be told from
    // another: nothing is remembered and nothing is taken, start after
    // start.
    for _ in 0..3 {
        let engine = service(&dir, &machine, None);
        look(&engine);
        assert_eq!(served(&engine), untrusted);
        assert_eq!(look_line(&engine), Some(format!("baseline for g0: {RUN_UNKNOWN}")));
        drop(engine);
        assert_eq!(on_disk(&dir), StoredBaselines { baselines: vec![untrusted.clone()], seen_clean: vec![] });
    }
    // A run that can be told sees the key clean...
    drop(service(&dir, &machine, Some(MONDAY)));
    assert_eq!(on_disk(&dir).seen_clean_in(&key()), Some(MONDAY));
    // ...and one that cannot be told is not "a later run": it concludes
    // nothing, and leaves what is remembered alone.
    let engine = service(&dir, &machine, None);
    look(&engine);
    assert_eq!(served(&engine), untrusted);
    assert_eq!(look_line(&engine), Some(format!("baseline for g0: {RUN_UNKNOWN}")));
    drop(engine);
    assert_eq!(on_disk(&dir).seen_clean_in(&key()), Some(MONDAY));
    // The next run that can be told is a later one.
    let engine = service(&dir, &machine, Some(TUESDAY));
    assert!(served(&engine).is_trusted());
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_modification_that_came_back_in_between_starts_the_wait_over() {
    let (dir, machine, untrusted) = stored_untrusted("retake-came-back", Some(MONDAY));
    drop(service(&dir, &machine, Some(MONDAY)));
    assert_eq!(on_disk(&dir).seen_clean_in(&key()), Some(MONDAY));

    // Before the next start of Windows the values are written again, so the
    // driver loads them. The service finds them when it starts.
    machine.modify();
    let engine = service(&dir, &machine, Some(TUESDAY));
    let again = Some(format!("baseline for g0: {MODIFIED_AGAIN}"));
    assert_eq!(look_line(&engine), again);
    assert!(on_disk(&dir).seen_clean.is_empty(), "that it was seen clean is forgotten");
    assert_eq!(served(&engine), untrusted);
    // The line stands for as long as the modification is found, so that
    // the log gets it whenever it is written.
    look(&engine);
    assert_eq!(look_line(&engine), again);
    // The values are removed again in this run. The driver still holds
    // them: this run only sees the key clean for the first time.
    machine.clean();
    look(&engine);
    assert_eq!(served(&engine), untrusted);
    assert_eq!(look_line(&engine), Some(format!("baseline for g0: {WAITING}")));
    assert_eq!(on_disk(&dir).seen_clean_in(&key()), Some(TUESDAY));
    assert_eq!(on_disk(&dir).baselines, [untrusted.clone()]);
    drop(engine);
    // The run after that takes the baseline again.
    let engine = service(&dir, &machine, Some(WEDNESDAY));
    let taken = served(&engine);
    assert!(taken.is_trusted());
    assert_eq!(on_disk(&dir).baselines, [untrusted, taken]);
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_map_that_proves_factory_takes_the_baseline_again_at_once() {
    let (dir, machine, untrusted) = stored_untrusted("retake-map", Some(MONDAY));
    let engine = service(&dir, &machine, Some(MONDAY));
    assert_eq!(served(&engine), untrusted);
    assert_eq!(on_disk(&dir).seen_clean_in(&key()), Some(MONDAY));

    // An image whose map does not prove factory changes nothing: values in
    // effect, a field only the image vouches for, or no map at all.
    let image = vec![0x5A_u8; 4_096];
    let mut in_effect = fake_map();
    in_effect.key_effect = KeyEffect::InEffect;
    let mut unconfirmed = fake_map();
    unconfirmed.policies[0].max.confirmed = false;
    let no_map = MapError::DoesNotReconcile("the driver reports other values".into());
    for answer in [Ok(in_effect), Ok(unconfirmed), Err(no_map)] {
        machine.ceiling.set_map(&image, answer);
        engine.put_firmware_image(&id(), &image).unwrap();
        assert_eq!(served(&engine), untrusted);
        look(&engine);
        assert_eq!(served(&engine), untrusted);
    }
    assert_eq!(on_disk(&dir).baselines, [untrusted.clone()]);

    // The driver reports what the image holds, with nothing in the key: the
    // machine is at factory, and no run of Windows has to pass.
    machine.ceiling.set_map(&image, Ok(fake_map()));
    let state = engine.put_firmware_image(&id(), &image).unwrap();
    assert!(state.map.is_some_and(|map| map.proves_factory()));
    let taken = served(&engine);
    assert!(taken.is_trusted());
    let file = on_disk(&dir);
    assert_eq!(file.baselines, [untrusted.clone(), taken.clone()]);
    assert!(file.seen_clean.is_empty());
    let why = look_line(&engine).expect("a line about the retake");
    assert!(why.starts_with("baseline for g0: taken again: no modification is found"), "{why}");
    assert!(why.contains("the firmware image held for this GPU shows"), "{why}");
    assert_eq!(engine.live().book.behind(&key()), [&untrusted]);
    drop(engine);
    // A new engine on the folder finds the same record.
    let engine = service(&dir, &machine, Some(MONDAY));
    assert_eq!(served(&engine), taken);
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_image_that_is_already_held_proves_it_without_a_boot_session() {
    // The image was given while the values were still in the key; it was
    // kept though it did not reconcile then.
    let (dir, machine) = (temp_dir("retake-map-later"), Machine::modified());
    let image = b"an image this GPU's backend knows".to_vec();
    let waits = MapError::DoesNotReconcile("values in the key are in effect".into());
    machine.ceiling.set_map(&image, Err(waits));
    let engine = service(&dir, &machine, None);
    let untrusted = served(&engine);
    let state = engine.put_firmware_image(&id(), &image).unwrap();
    assert!(state.image.is_some() && state.map.is_none());
    look(&engine);
    assert_eq!(served(&engine), untrusted);
    drop(engine);

    // The values are removed and the driver has loaded again: the map
    // reconciles with nothing in the key. The next start takes the baseline
    // again, though no run of Windows can be told.
    machine.clean();
    machine.ceiling.set_map(&image, Ok(fake_map()));
    let engine = service(&dir, &machine, None);
    let taken = served(&engine);
    assert!(taken.is_trusted());
    assert_eq!(on_disk(&dir).baselines, [untrusted, taken]);
    assert!(look_line(&engine).is_some_and(|line| line.contains("the firmware image held")));
    // The backend was handed the stored image, byte for byte.
    assert_eq!(machine.ceiling.handed().last(), Some(&image));
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_untrusted_baseline_is_kept_and_written_back_with_every_later_change() {
    let (dir, machine, untrusted) = stored_untrusted("retake-kept", Some(MONDAY));
    drop(service(&dir, &machine, Some(MONDAY)));
    // A driver update while the service runs: a new key, and so a new
    // baseline, written after the two of the old key.
    let driver = Arc::new(Mutex::new(String::from("1.0")));
    let backend = Fake { driver_now: Some(driver.clone()), ..machine.backend() };
    let gpus = vec![gpu("g0", backend)];
    let engine = service_over(gpus, in_dir(&dir), JournalFinding::default(), Some(TUESDAY));
    let taken = served(&engine);
    assert!(taken.is_trusted());
    *driver.lock().unwrap() = "2.0".into();
    engine.live().checked = None;
    let newer = served(&engine);
    assert_ne!(newer.key, taken.key);
    let file = on_disk(&dir);
    assert_eq!(file.baselines, [untrusted.clone(), taken.clone(), newer.clone()]);
    // Going back to the old driver finds the baseline that was taken again,
    // with the untrusted one still behind it.
    *driver.lock().unwrap() = "1.0".into();
    engine.live().checked = None;
    assert_eq!(served(&engine), taken);
    assert_eq!(engine.live().book.behind(&key()), [&untrusted]);
    assert_eq!(engine.live().book.len(), 3);
    drop(engine);
    // What an older build makes of the file: a list of three baselines.
    let bytes = fs::read(dir.join(BASELINE_FILE)).unwrap();
    let list: Vec<Baseline> = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(list, [untrusted, taken, newer]);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_baseline_file_from_before_loads_unchanged_and_means_what_it_meant() {
    let dir = temp_dir("retake-old-file");
    secure_dir::create_protected_dir(&dir, &test_trust(), Kind::Data).unwrap();
    // What a build from before stored for this GPU's key while the old
    // app's journal was on the machine: untrusted, the journal being the
    // one "modification".
    let honest = Fake::default();
    let g0 = identity("g0", 0x10de, "1.0");
    let old_hint = ExternalModification {
        kind: ModificationKind::OtherToolState,
        description: "UNVERIFIED hint: the previous app left an override journal on this \
                      machine, so it may have changed power limits before."
            .into(),
        evidence: "old.json (2 bytes, JSON object with 0 top-level keys [])".into(),
    };
    let mut stored = baseline_store::build_baseline(&honest, &g0, None, None, 7).baseline;
    stored.add_modification(old_hint.clone());
    let written_before = serde_json::to_vec_pretty(&vec![stored.clone()]).unwrap();
    fs::write(dir.join(BASELINE_FILE), &written_before).unwrap();

    // An engine that only reads hands it out as it is, and writes nothing.
    let machine = Machine::modified();
    machine.clean();
    let note = baseline_store::summarise_legacy_journal(Path::new("old.json"), b"{}");
    let journal = || JournalFinding { hint: Some(note.clone()), notes: Vec::new() };
    let (system, config) = (Arc::new(FakeSystem::default()), SamplerConfig::new(5_000));
    let discovery = discovery_of(vec![machine.gpu("g0")]);
    let reader = Engine::read_only_with(discovery, in_dir(&dir), journal(), config, system).unwrap();
    assert_eq!(served(&reader), stored);
    look(&reader);
    assert_eq!(served(&reader), stored);
    drop(reader);
    assert_eq!(fs::read(dir.join(BASELINE_FILE)).unwrap(), written_before);

    // The service's engine: the stored baseline is still the record, still
    // untrusted for what it was untrusted for, and not rewritten into a
    // note. It is only taken again like any untrusted baseline.
    let engine = service_over(vec![machine.gpu("g0")], in_dir(&dir), journal(), Some(MONDAY));
    assert_eq!(served(&engine), stored);
    assert!(!served(&engine).is_trusted());
    assert_eq!(served(&engine).modifications, [old_hint]);
    assert!(served(&engine).notes.is_empty());
    assert_eq!(on_disk(&dir).baselines, [stored.clone()]);
    assert_eq!(on_disk(&dir).seen_clean_in(&key()), Some(MONDAY));
    drop(engine);
    let engine = service_over(vec![machine.gpu("g0")], in_dir(&dir), journal(), Some(TUESDAY));
    let taken = served(&engine);
    // The new baseline is trusted, and carries the journal as a note.
    assert!(taken.is_trusted());
    assert_eq!(taken.notes, [note.clone()]);
    assert_eq!(on_disk(&dir).baselines, [stored, taken]);
    let lines = engine.discovery_lines();
    let named = format!("baseline for g0: note: {} ({})", note.description, note.evidence);
    assert!(lines.contains(&named), "{lines:?}");
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}
