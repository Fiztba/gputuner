//! Where the engine keeps a firmware image: in its data folder, through the
//! trust gate, or in memory when it has no folder it may write. On a fake
//! backend; nothing but temporary folders is touched.

use std::fs;

use gt_core::MapError;
use gt_platform::hash::sha256_hex;

use super::tests::{discovery_of, temp_dir, test_trust};
use super::tests_ceiling::{ceiling_gpu, checked, id, image, state_of, unix_now};
use super::tests_store::start;
use super::*;
use crate::baseline_store::{BaselineStore, BASELINE_FILE};
use crate::ceiling::{
    image_file_name, record_file_name, CeilingError, CeilingFault, ImageRecord,
    IMAGE_RECORD_VERSION, NO_IMAGE,
};
use crate::testing::{fake_map, FakeCeiling, FakeSystem};
use crate::tuning::TuningStoreError;

/// The device id of the one GPU model these tests use.
const DEVICE: u16 = 0x2860;

pub(super) fn in_dir(dir: &Path) -> BaselineStore {
    BaselineStore::Dir { dir: dir.to_path_buf(), trust: test_trust() }
}

/// The service's engine over one GPU, `g0`, storing in `store`.
pub(super) fn service(store: BaselineStore, ceiling: &FakeCeiling) -> Engine {
    start(vec![ceiling_gpu("g0", DEVICE, ceiling)], store, JournalFinding::default())
}

/// An engine that only reads `store`: the command line's direct mode.
pub(super) fn reader(store: BaselineStore, ceiling: &FakeCeiling) -> Engine {
    let system = Arc::new(FakeSystem::default());
    let (journal, config) = (JournalFinding::default(), SamplerConfig::fast(5));
    let discovery = discovery_of(vec![ceiling_gpu("g0", DEVICE, ceiling)]);
    Engine::read_only_with(discovery, store, journal, config, system).unwrap()
}

/// The PCI ids of `g0`, which name its two files.
fn model(engine: &Engine) -> gt_core::PciIds {
    engine.system().gpus[0].pci.expect("the fake has PCI ids")
}

pub(super) fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn an_image_is_stored_in_the_data_folder_and_survives_a_new_engine() {
    let dir = temp_dir("image-stored");
    let ceiling = FakeCeiling::new();
    let bytes = image(1, 300_000);
    ceiling.set_map(&bytes, Ok(fake_map()));
    let engine = service(in_dir(&dir), &ceiling);
    let (image_name, record_name) = (image_file_name(&model(&engine)), record_file_name(&model(&engine)));
    assert_eq!(image_name, "firmware-10de-2860-xxxx-xxxx-xx.rom");
    assert_eq!(record_name, "firmware-10de-2860-xxxx-xxxx-xx.json");
    assert_eq!(state_of(&engine).image, None);
    assert!(!dir.join(&image_name).exists() && !dir.join(&record_name).exists());

    let before = unix_now();
    let state = checked(engine.put_firmware_image(&id(), &bytes).unwrap());
    let held = state.image.clone().expect("held");
    assert!(held.stored, "an engine with a folder it writes keeps the image there");
    assert_eq!((held.sha256.clone(), held.bytes), (sha256_hex(&bytes).unwrap(), 300_000));
    assert!((before..=unix_now()).contains(&held.taken_at_unix_s));
    assert_eq!(state.map, Some(fake_map()));
    // The app's own copy: the file as it was given, and its record.
    assert!(fs::read(dir.join(&image_name)).unwrap() == bytes);
    let record: ImageRecord =
        serde_json::from_slice(&fs::read(dir.join(&record_name)).unwrap()).unwrap();
    let expected = ImageRecord {
        version: IMAGE_RECORD_VERSION,
        gpu_model: model(&engine),
        sha256: held.sha256.clone(),
        bytes: 300_000,
        taken_at_unix_s: held.taken_at_unix_s,
        source: gt_core::ImageSource::File,
    };
    assert_eq!(record, expected);
    // Nothing else was written for it: the baseline file is the engine's
    // own from its start, and there is no temporary file left.
    assert_eq!(names(&dir), [BASELINE_FILE.to_owned(), record_name.clone(), image_name.clone()]);
    drop(engine);

    // A new engine on the same folder holds the image: read through the
    // trust gate, checked against its record, and handed to the backend
    // byte for byte.
    let later = FakeCeiling::new();
    later.set_map(&bytes, Ok(fake_map()));
    let engine = service(in_dir(&dir), &later);
    let state = state_of(&engine);
    assert_eq!(state.image, Some(held.clone()));
    assert_eq!(state.map, Some(fake_map()));
    assert_eq!(later.handed(), [bytes.clone()]);
    // An engine that only reads shows it as well.
    let direct = reader(in_dir(&dir), &later);
    assert_eq!(state_of(&direct).image, Some(held));
    drop((engine, direct));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_newer_image_replaces_the_stored_one_and_a_refused_one_leaves_it_untouched() {
    let dir = temp_dir("image-replaced");
    let ceiling = FakeCeiling::new();
    let (first, second, theirs) = (image(1, 8_192), image(2, 100_000), image(3, 8_192));
    ceiling.set_map(&first, Ok(fake_map()));
    // The second does not reconcile today, and is kept all the same.
    let waits = MapError::DoesNotReconcile("a restart of Windows may be pending".into());
    ceiling.set_map(&second, Err(waits.clone()));
    let engine = service(in_dir(&dir), &ceiling);
    let (image_path, record_path) =
        (dir.join(image_file_name(&model(&engine))), dir.join(record_file_name(&model(&engine))));

    engine.put_firmware_image(&id(), &first).unwrap();
    let state = checked(engine.put_firmware_image(&id(), &second).unwrap());
    let held = state.image.clone().expect("held");
    assert_eq!((held.sha256.clone(), held.bytes, held.stored), (sha256_hex(&second).unwrap(), 100_000, true));
    assert_eq!(state.no_map_reason, Some(waits.to_string()));
    assert!(fs::read(&image_path).unwrap() == second);
    assert_eq!(names(&dir).len(), 3, "one image and one record, beside the baselines");
    let (image_before, record_before) = (fs::read(&image_path).unwrap(), fs::read(&record_path).unwrap());

    // Not this GPU's, empty, too large: refused, and nothing is kept. The
    // image held before stays exactly as it was, record and all.
    let refused = engine.put_firmware_image(&id(), &theirs).unwrap_err();
    assert!(matches!(refused, CeilingError::ImageRefused(_)), "{refused}");
    assert!(matches!(engine.put_firmware_image(&id(), &[]), Err(CeilingError::Empty)));
    let too_large = vec![0_u8; gt_core::FIRMWARE_IMAGE_MAX_BYTES + 1];
    let refused = engine.put_firmware_image(&id(), &too_large).unwrap_err();
    assert!(matches!(refused, CeilingError::TooLarge { .. }), "{refused}");
    assert!(fs::read(&image_path).unwrap() == image_before);
    assert_eq!(fs::read(&record_path).unwrap(), record_before);
    assert_eq!(state_of(&engine).image, Some(held));
    assert_eq!(names(&dir).len(), 3);
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_stored_image_that_was_changed_behind_the_engines_back_is_not_used() {
    let dir = temp_dir("image-changed");
    let ceiling = FakeCeiling::new();
    let bytes = image(1, 16_384);
    // The fake would build a map from anything it is handed.
    ceiling.set_map_for_other_images(Ok(fake_map()));
    let engine = service(in_dir(&dir), &ceiling);
    let image_path = dir.join(image_file_name(&model(&engine)));
    let held = checked(engine.put_firmware_image(&id(), &bytes).unwrap()).image;
    assert!(held.is_some());
    let handed = ceiling.handed().len();

    // One byte of the stored file is changed. The file is the same length.
    let mut changed = bytes.clone();
    changed[1_000] ^= 0x40;
    fs::write(&image_path, &changed).unwrap();
    let state = state_of(&engine);
    assert_eq!((state.image.clone(), state.map.clone()), (None, None));
    let why = state.no_map_reason.expect("a reason");
    assert!(why.contains("has changed since it was taken and is not used"), "{why}");
    assert!(why.contains(&image_path.display().to_string()), "{why}");
    // The changed bytes never reached the backend.
    assert_eq!(ceiling.handed().len(), handed);
    // A new engine on the folder does not use it either.
    let later = service(in_dir(&dir), &ceiling);
    assert!(state_of(&later).no_map_reason.is_some_and(|why| why.contains("has changed")));
    assert_eq!(ceiling.handed().len(), handed);
    drop(later);

    // Longer, shorter, gone: the same, each time told from the record.
    for other in [&bytes[..16_000], &[&bytes[..], &[0_u8; 8]].concat()[..]] {
        fs::write(&image_path, other).unwrap();
        let state = state_of(&engine);
        assert!(state.image.is_none() && state.map.is_none());
        let why = state.no_map_reason.expect("a reason");
        assert!(why.contains("bytes long where its record says 16384"), "{why}");
    }
    fs::remove_file(&image_path).unwrap();
    assert!(state_of(&engine).no_map_reason.is_some_and(|why| why.contains("is no longer there")));
    assert_eq!(ceiling.handed().len(), handed);

    // The file as it was is used again, and giving the image again mends
    // whatever was there.
    fs::write(&image_path, &bytes).unwrap();
    assert_eq!(state_of(&engine).image, held);
    fs::write(&image_path, &changed).unwrap();
    let state = checked(engine.put_firmware_image(&id(), &bytes).unwrap());
    assert_eq!(state.image.map(|held| held.sha256), Some(sha256_hex(&bytes).unwrap()));
    assert!(fs::read(&image_path).unwrap() == bytes);
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_untrusted_folder_is_neither_read_nor_written() {
    // An ordinary folder, as any user could make under ProgramData before
    // the service first runs, holding an image and a record that match.
    // Judged by the machine rule, as the service judges it.
    let dir = temp_dir("image-planted");
    fs::create_dir_all(&dir).unwrap();
    let ceiling = FakeCeiling::new();
    ceiling.set_map_for_other_images(Ok(fake_map()));
    let store = || BaselineStore::Dir { dir: dir.clone(), trust: Trust::machine() };
    let engine = service(store(), &ceiling);
    let planted = image(66, 4_096);
    let record = ImageRecord {
        version: IMAGE_RECORD_VERSION,
        gpu_model: model(&engine),
        sha256: sha256_hex(&planted).unwrap(),
        bytes: 4_096,
        taken_at_unix_s: 5,
        source: gt_core::ImageSource::File,
    };
    let record = serde_json::to_vec(&record).unwrap();
    let (image_path, record_path) =
        (dir.join(image_file_name(&model(&engine))), dir.join(record_file_name(&model(&engine))));
    fs::write(&image_path, &planted).unwrap();
    fs::write(&record_path, &record).unwrap();

    // Not read: there is no image, the reason says why, and the planted
    // bytes never reach the backend. Nor is an override journal: what
    // GPUTuner has written is then not known.
    let state = engine.override_state(&id()).unwrap();
    assert_eq!(state.status, gt_core::OverrideStatus::Unknown);
    assert_eq!(state.image, None);
    let why = state.no_map_reason.expect("a reason");
    assert!(why.contains("is not trusted and is not used"), "{why}");
    assert!(why.contains(&dir.display().to_string()), "{why}");
    assert!(ceiling.handed().is_empty());

    // Not written: the image is fine and cannot be kept. That is the
    // service's failure, and one that administrator rights do not cure.
    let real = image(1, 8_192);
    let refused = engine.put_firmware_image(&id(), &real).unwrap_err();
    let CeilingError::NotKept(TuningStoreError::Untrusted { path, .. }) = &refused else {
        panic!("{refused}")
    };
    assert_eq!(path, &dir);
    assert_eq!(refused.fault(), CeilingFault::Service);
    assert!(!refused.needs_administrator_rights());
    let text = refused.to_string();
    assert!(text.starts_with("the firmware image was not kept: "), "{text}");
    assert!(text.contains("is not trusted and is not used"), "{text}");
    // And it is not held in memory instead.
    let state = engine.override_state(&id()).unwrap();
    assert_eq!(state.image, None);
    assert!(state.no_map_reason.is_some_and(|why| why.contains("is not trusted")));
    // Nothing was read into use, replaced, added or removed.
    assert!(fs::read(&image_path).unwrap() == planted);
    assert_eq!(fs::read(&record_path).unwrap(), record);
    assert_eq!(names(&dir).len(), 2);
    drop(engine);
    // An engine that only reads does not open it either.
    let direct = reader(store(), &ceiling);
    assert_eq!(direct.override_state(&id()).unwrap().image, None);
    assert_eq!(ceiling.handed(), [real], "only what was given, once, to decide about it");
    drop(direct);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_engine_without_a_folder_it_may_write_holds_the_image_in_memory() {
    let dir = temp_dir("image-memory");
    let ceiling = FakeCeiling::new();
    let (stored, given) = (image(1, 4_096), image(2, 6_000));
    for bytes in [&stored, &given] {
        ceiling.set_map(bytes, Ok(fake_map()));
    }
    // The service stored an image, and is gone.
    let engine = service(in_dir(&dir), &ceiling);
    engine.put_firmware_image(&id(), &stored).unwrap();
    let image_path = dir.join(image_file_name(&model(&engine)));
    drop(engine);
    let files = names(&dir);

    // Direct mode over the same folder: it shows what is stored, and an
    // image given to it is held in memory and shown instead.
    let direct = reader(in_dir(&dir), &ceiling);
    let held = state_of(&direct).image.expect("the stored image");
    assert!(held.stored);
    let state = checked(direct.put_firmware_image(&id(), &given).unwrap());
    let in_memory = state.image.clone().expect("held in memory");
    assert!(!in_memory.stored);
    assert_eq!((in_memory.sha256.clone(), in_memory.bytes), (sha256_hex(&given).unwrap(), 6_000));
    assert_eq!(state.map, Some(fake_map()));
    assert_eq!(state_of(&direct).image, Some(in_memory));
    assert_eq!(ceiling.handed().last(), Some(&given));
    // It stored nothing: the folder holds what the service left.
    assert!(fs::read(&image_path).unwrap() == stored);
    assert_eq!(names(&dir), files);
    drop(direct);
    // For the life of that engine only: the next one shows the stored image.
    let direct = reader(in_dir(&dir), &ceiling);
    assert_eq!(state_of(&direct).image, Some(held));
    drop(direct);

    // No folder at all: in memory, and gone with the engine.
    for engine in [service(BaselineStore::Memory, &ceiling), reader(BaselineStore::Memory, &ceiling)] {
        assert_eq!(state_of(&engine).no_map_reason.as_deref(), Some(NO_IMAGE));
        let state = checked(engine.put_firmware_image(&id(), &given).unwrap());
        assert_eq!(state.image.map(|held| held.stored), Some(false));
    }
    assert_eq!(state_of(&service(BaselineStore::Memory, &ceiling)).image, None);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_folder_that_cannot_be_written_is_the_services_failure_not_the_requests() {
    let root = temp_dir("image-blocked");
    fs::create_dir_all(&root).unwrap();
    // A file where the data folder should be.
    let blocked = root.join("blocked");
    fs::write(&blocked, b"x").unwrap();
    let ceiling = FakeCeiling::new();
    ceiling.set_map_for_other_images(Ok(fake_map()));
    let engine = service(in_dir(&blocked), &ceiling);
    let refused = engine.put_firmware_image(&id(), &image(1, 512)).unwrap_err();
    assert!(matches!(refused, CeilingError::NotKept(_)), "{refused}");
    assert_eq!(refused.fault(), CeilingFault::Service);
    assert_eq!(fs::read(&blocked).unwrap(), b"x");
    // A file where the folder should be holds no override journal that
    // can be read: what GPUTuner has written is not known.
    let state = engine.override_state(&id()).unwrap();
    assert_eq!((state.image, state.status), (None, gt_core::OverrideStatus::Unknown));
    drop(engine);

    // The old app's folder is never written.
    let legacy = root.join("GPUTuner");
    let engine = service(in_dir(&legacy), &ceiling);
    let refused = engine.put_firmware_image(&id(), &image(1, 512)).unwrap_err();
    let CeilingError::NotKept(TuningStoreError::LegacyDirectory { .. }) = &refused else {
        panic!("{refused}")
    };
    assert!(!legacy.exists());
    drop(engine);
    fs::remove_dir_all(&root).unwrap();
}
