//! Taking an untrusted baseline again: what never does it. A build that
//! could not read everything, an engine that only reads, one GPU of two
//! that share a key. And where the two baselines are kept when there is no
//! folder. On a fake backend; nothing but temporary folders is touched.

use std::fs;
use std::sync::atomic::Ordering;

use gt_core::{Baseline, BaselineKey};

use super::tests::{discovery_of, gpu, temp_dir};
use super::tests_retake::{
    found, id, in_dir, key, look, look_line, on_disk, served, service, service_over,
    stored_untrusted, Machine, MONDAY, TUESDAY, WEDNESDAY,
};
use super::tests_store::baseline_line;
use super::*;
use crate::baseline_store::retake::WAITING;
use crate::baseline_store::{BaselineStore, Kept, StoredBaselines};
use crate::testing::{fake_map, identity, Fake, FakeSystem};

fn nvml_missing() -> GpuError {
    GpuError::LibraryUnavailable { library: "nvml.dll".into() }
}

#[test]
fn a_build_that_could_not_read_everything_never_takes_a_baseline_again() {
    let (dir, machine, untrusted) = stored_untrusted("rules-held-back", Some(MONDAY));
    drop(service(&dir, &machine, Some(MONDAY)));
    assert_eq!(on_disk(&dir).seen_clean_in(&key()), Some(MONDAY));
    // An image whose map would prove factory is held as well.
    let image = vec![7_u8; 1_024];
    machine.ceiling.set_map(&image, Ok(fake_map()));

    // Windows has started anew, and the service is up before the GPU's
    // vendor library: the limits cannot be read, and no modification is
    // found. Everything else would allow a new baseline, twice over. None
    // is taken, and nothing is forgotten either.
    machine.not_ready.store(true, Ordering::SeqCst);
    let engine = service(&dir, &machine, Some(TUESDAY));
    assert_eq!(served(&engine), untrusted);
    look(&engine);
    assert_eq!(served(&engine), untrusted);
    assert_eq!(look_line(&engine), None, "nothing new is known");
    let unread = &engine.discovery_lines()[0];
    assert!(unread.contains("errors: baseline power_limit: "), "{unread}");
    let file = on_disk(&dir);
    assert_eq!(file.baselines, [untrusted.clone()]);
    assert_eq!(file.seen_clean_in(&key()), Some(MONDAY), "the wait is not set back");
    // The image is taken (the backend builds its map), and still nothing.
    engine.put_firmware_image(&id(), &image).unwrap();
    assert_eq!(served(&engine), untrusted);

    // The library comes up. The next look reads everything: the baseline is
    // taken again, in the same engine, for the earlier run's sake.
    machine.not_ready.store(false, Ordering::SeqCst);
    look(&engine);
    let taken = served(&engine);
    assert!(taken.is_trusted());
    assert!(look_line(&engine).is_some_and(|line| line.contains("an earlier run of Windows")));
    assert_eq!(on_disk(&dir).baselines, [untrusted, taken]);
    assert!(engine.discovery_lines()[0].ends_with("; no errors"));
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_gpu_on_the_generic_backend_never_takes_a_baseline_again() {
    let (dir, machine, untrusted) = stored_untrusted("rules-fallback", Some(MONDAY));
    drop(service(&dir, &machine, Some(MONDAY)));
    let image = vec![7_u8; 1_024];
    machine.ceiling.set_map(&image, Ok(fake_map()));
    // The vendor backend did not start: the GPU is read through Windows
    // alone, which finds no modification because it cannot look for any.
    let fallen = || {
        let mut fallen = machine.gpu("g0");
        fallen.fallback_reason = Some(nvml_missing());
        fallen
    };
    for session in [Some(TUESDAY), Some(WEDNESDAY), None] {
        let engine = service_over(vec![fallen()], in_dir(&dir), JournalFinding::default(), session);
        engine.put_firmware_image(&id(), &image).unwrap();
        look(&engine);
        assert_eq!(served(&engine), untrusted);
        assert_eq!(look_line(&engine), None);
        drop(engine);
        let file = on_disk(&dir);
        assert_eq!(file.baselines, [untrusted.clone()]);
        assert_eq!(file.seen_clean_in(&key()), Some(MONDAY));
    }
    // The check for modifications itself fails: the same.
    let unchecked = Fake { modification_error: Some(GpuError::other("denied")), ..machine.backend() };
    let gpus = vec![gpu("g0", unchecked)];
    let engine = service_over(gpus, in_dir(&dir), JournalFinding::default(), Some(TUESDAY));
    look(&engine);
    assert_eq!(served(&engine), untrusted);
    assert_eq!(on_disk(&dir).seen_clean_in(&key()), Some(MONDAY));
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_engine_that_only_reads_never_takes_a_baseline_again() {
    let (dir, machine, untrusted) = stored_untrusted("rules-read-only", Some(MONDAY));
    drop(service(&dir, &machine, Some(MONDAY)));
    let image = vec![7_u8; 1_024];
    machine.ceiling.set_map(&image, Ok(fake_map()));
    let before = fs::read(dir.join(crate::baseline_store::BASELINE_FILE)).unwrap();

    // Direct mode: the key is clean, an earlier run saw it clean (whatever
    // this run is, it is not MONDAY), and an image is given that proves
    // factory. It hands out the stored record, and writes nothing.
    let (system, config) = (Arc::new(FakeSystem::default()), SamplerConfig::new(5_000));
    let discovery = discovery_of(vec![machine.gpu("g0")]);
    let journal = JournalFinding::default();
    let reader = Engine::read_only_with(discovery, in_dir(&dir), journal, config, system).unwrap();
    assert_eq!(served(&reader), untrusted);
    let state = reader.put_firmware_image(&id(), &image).unwrap();
    assert!(state.map.is_some_and(|map| map.proves_factory()));
    look(&reader);
    assert_eq!(served(&reader), untrusted);
    assert_eq!(look_line(&reader), None);
    assert!(baseline_line(&reader).ends_with("not trusted (1 finding)"));
    drop(reader);
    assert_eq!(fs::read(dir.join(crate::baseline_store::BASELINE_FILE)).unwrap(), before);

    // An engine built from parts takes its baselines as they are given.
    let parts = Engine::from_parts(
        discovery_of(vec![machine.gpu("g0")]),
        vec![untrusted.clone()],
        SamplerConfig::new(5_000),
    )
    .unwrap();
    look(&parts);
    assert_eq!(served(&parts), untrusted);
    drop(parts);
    // The service, in a later run, does take it.
    let engine = service(&dir, &machine, Some(TUESDAY));
    assert!(served(&engine).is_trusted());
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn without_a_folder_both_baselines_are_kept_in_memory() {
    // The service's engine with no data folder: everything stays in memory,
    // and the run of Windows changes under it only in this test.
    let machine = Machine::modified();
    let gpus = vec![machine.gpu("g0")];
    let journal = JournalFinding::default();
    let mut engine = service_over(gpus, BaselineStore::Memory, journal, Some(MONDAY));
    let untrusted = served(&engine);
    assert!(!untrusted.is_trusted());
    machine.clean();
    look(&engine);
    assert_eq!(served(&engine), untrusted);
    assert_eq!(look_line(&engine), Some(format!("baseline for g0: {WAITING}")));
    assert_eq!(engine.live().book.seen_clean_in(&key()), Some(MONDAY));

    engine.set_boot_session_source(Arc::new(|| Some(TUESDAY)));
    look(&engine);
    let taken = served(&engine);
    assert!(taken.is_trusted());
    {
        let live = engine.live();
        assert_eq!(live.book.behind(&key()), [&untrusted]);
        assert_eq!(live.book.kept(&key()), Some(&Kept::Memory));
        assert_eq!(live.book.len(), 2);
        assert_eq!(live.book.seen_clean_in(&key()), None);
    }
    let line = baseline_line(&engine);
    assert!(line.contains("kept in memory and not stored: this engine was started without"), "{line}");
    assert!(line.ends_with("trusted; 1 other baseline of the same key is kept behind it"), "{line}");
    assert!(engine.refresh_failures().is_empty() && engine.store_dir().is_none());

    // With an image in memory, and no run of Windows to go by.
    let machine = Machine::modified();
    let gpus = vec![machine.gpu("g0")];
    let engine = service_over(gpus, BaselineStore::Memory, JournalFinding::default(), None);
    let untrusted = served(&engine);
    machine.clean();
    let image = vec![9_u8; 2_048];
    machine.ceiling.set_map(&image, Ok(fake_map()));
    let state = engine.put_firmware_image(&id(), &image).unwrap();
    assert_eq!(state.image.map(|held| held.stored), Some(false));
    let taken = served(&engine);
    assert!(taken.is_trusted());
    assert_eq!(engine.live().book.behind(&key()), [&untrusted]);
}

#[test]
fn every_gpu_that_shares_the_key_must_be_clean() {
    // Two GPUs of one model, VBIOS and driver share a baseline. The first
    // has override values in its key when the baseline is recorded.
    let dir = temp_dir("rules-shared-key");
    let (first, second) = (Machine::modified(), Machine::modified());
    second.clean();
    let gpus = || vec![first.gpu("g0"), second.gpu("g1")];
    let run = |session| service_over(gpus(), in_dir(&dir), JournalFinding::default(), session);
    let both = |engine: &Engine| -> [Baseline; 2] {
        [served(engine), engine.baseline(&GpuId::new("g1")).expect("a baseline")]
    };
    assert_eq!(key(), BaselineKey::from_identity(&identity("g1", 0x10de, "1.0")));

    let engine = run(Some(MONDAY));
    let untrusted = served(&engine);
    assert_eq!(untrusted.modifications, [found()]);
    assert_eq!(both(&engine), [untrusted.clone(), untrusted.clone()]);
    // One of the two is clean: that is not the key seen clean.
    look(&engine);
    assert_eq!(on_disk(&dir), StoredBaselines { baselines: vec![untrusted.clone()], seen_clean: vec![] });
    assert_eq!(look_line(&engine), None);
    // Both are: now it is.
    first.clean();
    look(&engine);
    assert_eq!(on_disk(&dir).seen_clean_in(&key()), Some(MONDAY));
    let lines = engine.discovery_lines();
    for gpu in ["g0", "g1"] {
        assert!(lines.contains(&format!("baseline for {gpu}: {WAITING}")), "{lines:?}");
    }
    drop(engine);

    // In the next run the second GPU has values in its key. The first being
    // clean is not enough, and what was remembered no longer counts.
    second.modify();
    let engine = run(Some(TUESDAY));
    assert_eq!(both(&engine), [untrusted.clone(), untrusted.clone()]);
    assert!(on_disk(&dir).seen_clean.is_empty());
    // Nor does an image that proves factory help while one of them is not
    // clean.
    let image = vec![3_u8; 512];
    first.ceiling.set_map(&image, Ok(fake_map()));
    second.ceiling.set_map(&image, Ok(fake_map()));
    engine.put_firmware_image(&id(), &image).unwrap();
    assert_eq!(both(&engine), [untrusted.clone(), untrusted.clone()]);
    // Both clean, and the image's map must prove it for both of them.
    second.clean();
    let mut unconfirmed = fake_map();
    unconfirmed.policies[1].default.confirmed = false;
    second.ceiling.set_map(&image, Ok(unconfirmed));
    look(&engine);
    assert_eq!(both(&engine), [untrusted.clone(), untrusted.clone()]);
    second.ceiling.set_map(&image, Ok(fake_map()));
    look(&engine);
    let taken = served(&engine);
    assert!(taken.is_trusted());
    assert_eq!(both(&engine), [taken.clone(), taken.clone()]);
    assert_eq!(on_disk(&dir).baselines, [untrusted, taken]);
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_store_that_fails_keeps_the_new_baseline_in_memory_and_tries_again() {
    let (dir, machine, untrusted) = stored_untrusted("rules-store-fails", Some(MONDAY));
    drop(service(&dir, &machine, Some(MONDAY)));
    let engine = service(&dir, &machine, Some(MONDAY));
    assert_eq!(served(&engine), untrusted);
    // The baseline file gets a second name outside the folder: it fails the
    // file check, so it is neither read nor replaced.
    let outside = temp_dir("rules-store-fails-outside");
    fs::create_dir_all(&outside).unwrap();
    let file = dir.join(crate::baseline_store::BASELINE_FILE);
    fs::hard_link(&file, outside.join("elsewhere.json")).unwrap();
    let image = vec![5_u8; 256];
    machine.ceiling.set_map(&image, Ok(fake_map()));
    engine.put_firmware_image(&id(), &image).unwrap();
    // Taken again, and served, though it could not be stored.
    let taken = served(&engine);
    assert!(taken.is_trusted());
    let [failure] = &engine.refresh_failures()[..] else { panic!("one failure expected") };
    assert!(failure.contains("is not trusted and is not used"), "{failure}");
    assert_eq!(engine.live().book.kept(&key()), Some(&Kept::Memory));
    assert_eq!(engine.live().book.behind(&key()), [&untrusted]);
    // An administrator removes the other name: the next attempt stores it,
    // behind the untrusted one.
    fs::remove_file(outside.join("elsewhere.json")).unwrap();
    look(&engine);
    assert!(engine.refresh_failures().is_empty());
    assert_eq!(on_disk(&dir).baselines, [untrusted, taken.clone()]);
    assert_eq!(served(&engine), taken);
    assert_eq!(engine.live().book.kept(&key()), Some(&Kept::Stored));
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
    fs::remove_dir_all(&outside).unwrap();
}
