//! The power-ceiling override through the engine: its state, and taking a
//! firmware image, on a fake backend with everything kept in memory. What
//! is kept in the data folder is in `tests_ceiling_store`. No hardware, no
//! registry and no real firmware image is touched.

use gt_core::{
    KeyEffect, MapError, MapFieldKind, OverrideState, OverrideStatus, OverrideValue,
    PowerPolicyRole, FIRMWARE_IMAGE_MAX_BYTES,
};
use gt_platform::hash::sha256_hex;

use super::tests::gpu;
use super::tests_store::start;
use super::*;
use crate::baseline_store::BaselineStore;
use crate::ceiling::{CeilingError, CeilingFault, NO_IMAGE};
use crate::testing::{fake_key_value, fake_map, Fake, FakeCeiling, UNKNOWN_IMAGE};

pub(super) fn id() -> GpuId {
    GpuId::new("g0")
}

/// `id` on a fake backend whose key and maps are `ceiling`, of the GPU
/// model with the device id `device_id`.
pub(super) fn ceiling_gpu(id: &str, device_id: u16, ceiling: &FakeCeiling) -> DiscoveredGpu {
    let fake = Fake { name: "fake", ceiling: Some(ceiling.clone()), ..Fake::default() };
    let mut found = gpu(id, fake);
    found.identity.pci.as_mut().expect("the fake has PCI ids").device_id = device_id;
    found
}

/// The service's engine over `gpus`, with no data folder: it holds what it
/// is given in memory.
fn in_memory(gpus: Vec<DiscoveredGpu>) -> Engine {
    start(gpus, BaselineStore::Memory, JournalFinding::default())
}

/// One GPU, `g0`, and the handle to its key and maps.
pub(super) fn one_gpu() -> (Engine, FakeCeiling) {
    let ceiling = FakeCeiling::new();
    (in_memory(vec![ceiling_gpu("g0", 0x2860, &ceiling)]), ceiling)
}

/// Bytes that are no firmware image at all: the engine never looks inside
/// one, and the fake backend knows an image by its bytes.
pub(super) fn image(seed: u8, len: usize) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(13).wrapping_add(seed)).collect()
}

/// Checks the state's own rules, and hands it back: a map or a reason,
/// never both and never neither; no override written by this build; values
/// or the reason they could not be read.
pub(super) fn checked(state: OverrideState) -> OverrideState {
    assert_ne!(state.map.is_some(), state.no_map_reason.is_some(), "{state:?}");
    assert!(state.no_map_reason.as_ref().is_none_or(|why| !why.trim().is_empty()), "{state:?}");
    assert_eq!(state.status, OverrideStatus::None);
    assert!(state.key_error.is_none() || state.key_values.is_empty(), "{state:?}");
    if state.image.is_none() {
        assert!(state.map.is_none(), "no map without an image: {state:?}");
    }
    state
}

pub(super) fn state_of(engine: &Engine) -> OverrideState {
    checked(engine.override_state(&id()).expect("g0 is known"))
}

pub(super) fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

#[test]
fn a_gpu_the_engine_does_not_know_is_refused_by_both_calls() {
    let (engine, ceiling) = one_gpu();
    let nobody = GpuId::new("nope");
    let refused = engine.override_state(&nobody).unwrap_err();
    assert!(matches!(&refused, CeilingError::UnknownGpu(gpu) if gpu == &nobody), "{refused}");
    assert_eq!(refused.to_string(), "there is no GPU with the id `nope`");
    assert_eq!(refused.fault(), CeilingFault::Request);
    let refused = engine.put_firmware_image(&nobody, &image(1, 64)).unwrap_err();
    assert!(matches!(&refused, CeilingError::UnknownGpu(gpu) if gpu == &nobody), "{refused}");
    // Nobody was asked anything.
    assert!(ceiling.handed().is_empty());
    assert_eq!(ceiling.key_reads(), 0);
}

#[test]
fn without_an_image_the_state_says_so_and_still_shows_the_key() {
    let (engine, ceiling) = one_gpu();
    let state = state_of(&engine);
    assert_eq!(state.gpu, id());
    assert_eq!((state.image.clone(), state.map.clone()), (None, None));
    assert_eq!(state.no_map_reason.as_deref(), Some(NO_IMAGE));
    assert_eq!(NO_IMAGE, "no firmware image has been given for this GPU yet");
    assert!(state.key_values.is_empty() && state.key_error.is_none());
    // The values in the key are shown as they are; without a map nothing is
    // claimed about what they touch.
    let values = vec![fake_key_value("romOverride00", 0x100A, 250_000)];
    ceiling.set_key_values(values.clone());
    let state = state_of(&engine);
    let [shown] = &state.key_values[..] else { panic!("one value: {state:?}") };
    assert_eq!((shown.name.as_str(), &shown.data_hex), ("romOverride00", &values[0].data_hex));
    assert_eq!(shown.record, values[0].record);
    assert_eq!(shown.touches, None);
    // Without an image there is no map to build: the backend was not asked.
    assert!(ceiling.handed().is_empty());
    assert_eq!(ceiling.key_reads(), 2, "the key is read afresh for every answer");
}

#[test]
fn a_backend_with_no_override_says_so_and_keeps_no_image() {
    // Every backend but NVIDIA's: no such key, and no map for any image.
    let engine = in_memory(vec![gpu("g0", Fake { name: "generic", ..Fake::default() })]);
    let state = state_of(&engine);
    assert!(state.key_values.is_empty());
    let unsupported = "not supported on this hardware: the power-ceiling override";
    assert_eq!(state.key_error.as_deref(), Some(unsupported));
    assert_eq!(state.no_map_reason.as_deref(), Some(NO_IMAGE));

    let refused = engine.put_firmware_image(&id(), &image(1, 64)).unwrap_err();
    let CeilingError::NotSupported(why) = &refused else { panic!("{refused}") };
    assert_eq!(why, "the power-ceiling override exists for NVIDIA GPUs only");
    assert_eq!(refused.fault(), CeilingFault::Request);
    assert_eq!(state_of(&engine).image, None, "nothing was kept");
}

#[test]
fn an_empty_or_oversized_image_is_refused_before_the_backend_sees_it() {
    let (engine, ceiling) = one_gpu();
    ceiling.set_map_for_other_images(Ok(fake_map()));
    let refused = engine.put_firmware_image(&id(), &[]).unwrap_err();
    assert!(matches!(refused, CeilingError::Empty), "{refused}");
    assert_eq!(refused.fault(), CeilingFault::Request);
    let too_large = vec![0x55_u8; FIRMWARE_IMAGE_MAX_BYTES + 1];
    let refused = engine.put_firmware_image(&id(), &too_large).unwrap_err();
    let CeilingError::TooLarge { bytes, max } = refused else { panic!("{refused}") };
    assert_eq!((bytes, max), (FIRMWARE_IMAGE_MAX_BYTES + 1, FIRMWARE_IMAGE_MAX_BYTES));
    assert!(ceiling.handed().is_empty(), "the backend saw neither");
    assert_eq!(state_of(&engine).image, None, "nothing was kept");
    assert_eq!(ceiling.handed().len(), 0);

    // One of exactly the largest size is taken.
    let largest = vec![0x55_u8; FIRMWARE_IMAGE_MAX_BYTES];
    let state = checked(engine.put_firmware_image(&id(), &largest).unwrap());
    assert_eq!(state.image.map(|held| held.bytes as usize), Some(FIRMWARE_IMAGE_MAX_BYTES));
    // A single byte is an image as far as the engine can tell.
    let state = checked(engine.put_firmware_image(&id(), &[0x55]).unwrap());
    assert_eq!(state.image.map(|held| held.bytes), Some(1));
}

#[test]
fn an_image_is_kept_on_a_map_and_the_state_is_built_from_it_every_time() {
    let (engine, ceiling) = one_gpu();
    let bytes = image(3, 70_000);
    ceiling.set_map(&bytes, Ok(fake_map()));
    let before = unix_now();
    let state = checked(engine.put_firmware_image(&id(), &bytes).unwrap());
    let held = state.image.clone().expect("the image is held");
    assert_eq!(held.sha256, sha256_hex(&bytes).unwrap());
    assert_eq!(held.bytes, 70_000);
    assert!(!held.stored, "an engine with no folder holds it in memory");
    assert!((before..=unix_now()).contains(&held.taken_at_unix_s), "{held:?}");
    assert_eq!(state.map, Some(fake_map()));
    assert_eq!(state.no_map_reason, None);
    // The answer is the state as it is given afterwards.
    assert_eq!(state_of(&engine), state);
    // The backend was handed exactly the bytes that were given: once to
    // decide about the image, and once for each state.
    assert_eq!(ceiling.handed(), [bytes.clone(), bytes.clone(), bytes.clone()]);

    // Nothing about a map is kept: when the driver reports something else,
    // the next answer says so, with the image still held.
    let stale = "the driver reports other values than the image holds; a restart may be pending";
    ceiling.set_map(&bytes, Err(MapError::DoesNotReconcile(stale.into())));
    let state = state_of(&engine);
    assert_eq!(state.image, Some(held.clone()));
    assert_eq!((state.map, state.no_map_reason.as_deref()), (None, Some(stale)));
    let mut in_effect = fake_map();
    in_effect.key_effect = KeyEffect::InEffect;
    ceiling.set_map(&bytes, Ok(in_effect.clone()));
    assert_eq!(state_of(&engine).map, Some(in_effect));
    assert_eq!(ceiling.handed().len(), 5);
}

#[test]
fn an_image_is_kept_when_it_does_not_reconcile_or_could_not_be_compared() {
    for (seed, answer) in [
        (1, MapError::DoesNotReconcile("12 of 13 policies match; a restart may be pending".into())),
        (2, MapError::CannotRead("the driver's power policies could not be read".into())),
    ] {
        let (engine, ceiling) = one_gpu();
        let bytes = image(seed, 4_096);
        ceiling.set_map(&bytes, Err(answer.clone()));
        let state = checked(engine.put_firmware_image(&id(), &bytes).unwrap());
        // It is this GPU's image: it may reconcile once the driver has
        // loaded again.
        let held = state.image.expect("kept");
        assert_eq!(held.sha256, sha256_hex(&bytes).unwrap());
        assert_eq!(state.map, None);
        assert_eq!(state.no_map_reason, Some(answer.to_string()));
        // And when it does, there is a map without the image given again.
        ceiling.set_map(&bytes, Ok(fake_map()));
        assert_eq!(state_of(&engine).map, Some(fake_map()));
        assert_eq!(state_of(&engine).image, Some(held));
    }
    // A backend that gives no map and no sentence still leaves a reason.
    let (engine, ceiling) = one_gpu();
    ceiling.set_map_for_other_images(Err(MapError::DoesNotReconcile("  ".into())));
    let state = checked(engine.put_firmware_image(&id(), &image(9, 16)).unwrap());
    assert_eq!(state.no_map_reason.as_deref(), Some("the GPU's backend built no map and gave no reason"));
}

#[test]
fn an_image_that_is_not_this_gpus_is_refused_and_the_one_held_before_stays() {
    let (engine, ceiling) = one_gpu();
    let (mine, theirs) = (image(1, 8_192), image(2, 8_192));
    // Nothing held yet: refused, and still nothing.
    let refused = engine.put_firmware_image(&id(), &theirs).unwrap_err();
    let CeilingError::ImageRefused(why) = &refused else { panic!("{refused}") };
    assert_eq!(why, UNKNOWN_IMAGE);
    assert_eq!(refused.fault(), CeilingFault::Request);
    assert_eq!(state_of(&engine).image, None);

    ceiling.set_map(&mine, Ok(fake_map()));
    let kept = checked(engine.put_firmware_image(&id(), &mine).unwrap());
    let other_device = "the image is for device 2684, and this GPU is device 2860";
    ceiling.set_map(&theirs, Err(MapError::NotThisGpu(other_device.into())));
    let refused = engine.put_firmware_image(&id(), &theirs).unwrap_err();
    assert!(matches!(&refused, CeilingError::ImageRefused(why) if why == other_device), "{refused}");
    assert_eq!(refused.to_string(), other_device);
    // The image held before is what it was, with its map.
    assert_eq!(state_of(&engine), kept);
    let handed = ceiling.handed();
    assert_eq!(handed.last(), Some(&mine), "the state was built from the image that stayed");
    assert_eq!(handed.iter().filter(|bytes| *bytes == &theirs).count(), 2);
}

#[test]
fn the_values_in_the_key_are_explained_with_the_map_and_without() {
    let (engine, ceiling) = one_gpu();
    let bytes = image(4, 2_048);
    ceiling.set_map(&bytes, Ok(fake_map()));
    let undecoded = OverrideValue { name: "romOverride02".into(), data_hex: "ff".into(), record: None };
    ceiling.set_key_values(vec![
        fake_key_value("romOverride00", 0x100A, 250_000),
        fake_key_value("romOverride01", 0x1F00, 250_000),
        undecoded.clone(),
    ]);
    // Without an image: the values as they are, nothing about what they do.
    let state = state_of(&engine);
    assert_eq!(state.key_values.len(), 3);
    assert!(state.key_values.iter().all(|value| value.touches.is_none()));

    let state = checked(engine.put_firmware_image(&id(), &bytes).unwrap());
    let [power, elsewhere, raw] = &state.key_values[..] else { panic!("three: {state:?}") };
    // The first replaces the board power maximum, whose factory value the
    // image holds.
    let touched = power.touches.expect("it points at a field of the map");
    assert_eq!((touched.policy, touched.role), (0, PowerPolicyRole::TotalBoardPower));
    assert_eq!((touched.field, touched.factory), (MapFieldKind::Maximum, 175_000));
    assert_eq!(power.record.as_ref().map(|record| record.value), Some(250_000));
    // The second points at nothing the map describes, and the third is in
    // no form this build knows: nothing is claimed about either.
    assert_eq!((elsewhere.name.as_str(), elsewhere.touches), ("romOverride01", None));
    assert_eq!((raw.name.as_str(), raw.touches, &raw.record), ("romOverride02", None, &None));
    assert_eq!(raw.data_hex, undecoded.data_hex);

    // A key that cannot be read: no values, the reason, and the map all the
    // same.
    ceiling.fail_key(GpuError::other("the driver key could not be opened: access denied"));
    let state = state_of(&engine);
    assert!(state.key_values.is_empty());
    let denied = "the driver key could not be opened: access denied";
    assert_eq!(state.key_error.as_deref(), Some(denied));
    assert_eq!(state.map, Some(fake_map()));
    // An empty key is not an error.
    ceiling.set_key_values(Vec::new());
    let state = state_of(&engine);
    assert!(state.key_values.is_empty() && state.key_error.is_none());
}

#[test]
fn there_is_one_image_per_gpu_model_and_a_newer_one_replaces_it() {
    // Two GPUs of one model, and a third of another.
    let (same, other) = (FakeCeiling::new(), FakeCeiling::new());
    let engine = in_memory(vec![
        ceiling_gpu("g0", 0x2860, &same),
        ceiling_gpu("g1", 0x2860, &same),
        ceiling_gpu("g2", 0x2684, &other),
    ]);
    let state = |gpu: &str| checked(engine.override_state(&GpuId::new(gpu)).unwrap());
    let (first, second, theirs) = (image(1, 1_024), image(2, 2_048), image(3, 512));
    for bytes in [&first, &second] {
        same.set_map(bytes, Ok(fake_map()));
    }
    other.set_map(&theirs, Ok(fake_map()));

    engine.put_firmware_image(&id(), &first).unwrap();
    // The image is the model's: the other GPU of that model has it too.
    let held = state("g1").image.expect("held for the model");
    assert_eq!(held.sha256, sha256_hex(&first).unwrap());
    assert_eq!(state("g1").gpu, GpuId::new("g1"));
    // The other model has none, and its backend was never handed this one.
    assert_eq!(state("g2").image, None);
    assert_eq!(state("g2").no_map_reason.as_deref(), Some(NO_IMAGE));
    assert!(other.handed().is_empty());

    // A newer image, given for the second GPU, replaces it for both.
    engine.put_firmware_image(&GpuId::new("g1"), &second).unwrap();
    for gpu in ["g0", "g1"] {
        let held = state(gpu).image.expect("held for the model");
        assert_eq!((held.sha256, held.bytes), (sha256_hex(&second).unwrap(), 2_048));
    }
    assert_eq!(same.handed().last(), Some(&second), "the older image is gone");
    // The other model gets its own, and the first model's stays.
    engine.put_firmware_image(&GpuId::new("g2"), &theirs).unwrap();
    assert_eq!(state("g2").image.map(|held| held.bytes), Some(512));
    assert_eq!(state("g0").image.map(|held| held.bytes), Some(2_048));
    assert!(other.handed().iter().all(|bytes| bytes == &theirs));
}

#[test]
fn a_backend_that_panics_is_an_answer_never_a_crash() {
    let broken = Fake { name: "broken", panics: true, ..Fake::default() };
    let engine = in_memory(vec![gpu("g0", broken)]);
    let state = state_of(&engine);
    assert!(state.key_values.is_empty());
    let why = state.key_error.expect("the key could not be read");
    assert!(why.contains("panicked") && why.contains("override values"), "{why}");
    assert_eq!(state.no_map_reason.as_deref(), Some(NO_IMAGE));
    // Nothing was compared, and nothing is concluded about the image: it is
    // kept, and each answer says why there is no map.
    let bytes = image(6, 256);
    let state = checked(engine.put_firmware_image(&id(), &bytes).unwrap());
    assert_eq!(state.image.map(|held| held.sha256), Some(sha256_hex(&bytes).unwrap()));
    let why = state.no_map_reason.expect("no map");
    assert!(why.contains("panicked") && why.contains("power map"), "{why}");
}

#[test]
fn a_gpu_whose_pci_ids_are_not_known_has_no_model_to_keep_an_image_for() {
    let ceiling = FakeCeiling::new();
    ceiling.set_map_for_other_images(Ok(fake_map()));
    let mut nameless = ceiling_gpu("g0", 0x2860, &ceiling);
    nameless.identity.pci = None;
    let engine = in_memory(vec![nameless]);
    let refused = engine.put_firmware_image(&id(), &image(1, 64)).unwrap_err();
    let CeilingError::NotSupported(why) = &refused else { panic!("{refused}") };
    assert_eq!(
        why,
        "the PCI ids of g0 are not known, so a firmware image cannot be kept for its model"
    );
    assert_eq!(refused.fault(), CeilingFault::Request);
    let state = state_of(&engine);
    assert_eq!(state.image, None);
    assert_eq!(state.no_map_reason.as_deref(), Some(NO_IMAGE));
}
