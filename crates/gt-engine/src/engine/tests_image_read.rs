//! Reading the firmware image from the driver through the engine, on the
//! fake backend: the driver's image is bytes held in memory, its key a list
//! held in memory, and a data folder a fresh folder under the system temp
//! directory. No vendor library is called, no registry value is touched and
//! no hardware is woken.

use std::fs;

use gt_core::{
    GpuError, ImageRead, ImageSource, MapError, OverrideStatus, FIRMWARE_IMAGE_MAX_BYTES,
};

use super::tests::{gpu, temp_dir};
use super::tests_ceiling::{ceiling_gpu, id, image, one_gpu};
use super::tests_ceiling_store::{in_dir, names, reader, service};
use super::tests_override::{Rig, TUESDAY, WHO};
use super::tests_store::start;
use super::*;
use crate::baseline_store::BaselineStore;
use crate::ceiling::image_read::{self, AS_A_FILE};
use crate::ceiling::{record_file_name, CeilingError, CeilingFault};
use crate::testing::{fake_key_value, fake_map, Fake, FakeCeiling};
use crate::EngineEvent;

/// What the fake driver hands over in these tests.
fn driver_image() -> Vec<u8> {
    image(77, 8_192)
}

/// One GPU in memory whose driver hands [`driver_image`] over, which maps
/// to [`fake_map`].
fn readable() -> (Engine, FakeCeiling) {
    let (engine, ceiling) = one_gpu();
    ceiling.set_driver_image(Some(Ok(driver_image())));
    ceiling.set_map(&driver_image(), Ok(fake_map()));
    (engine, ceiling)
}

fn refused(engine: &Engine) -> (CeilingError, String) {
    let error = engine.read_firmware_image(&id()).unwrap_err();
    let text = error.to_string();
    (error, text)
}

#[test]
fn a_backend_without_the_read_says_so_in_the_state_and_refuses_it_before_anything() {
    // The fake as every backend but NVIDIA's: the trait's default answer.
    let (engine, ceiling) = one_gpu();
    let state = engine.override_state(&id()).unwrap();
    let why = "the firmware image cannot be read from the driver for this GPU: not supported on \
               this hardware: reading the firmware image from the driver is not built for this \
               GPU's backend; the image can be given as a file";
    assert_eq!(state.image_read, ImageRead::not_possible(why));
    let reads = ceiling.key_reads();
    let (error, text) = refused(&engine);
    assert!(matches!(error, CeilingError::CannotReadImage(_)), "{error:?}");
    assert_eq!((text.as_str(), error.fault()), (why, CeilingFault::Request));
    // Refused before the state was read: neither the key nor the driver.
    assert_eq!((ceiling.key_reads(), ceiling.image_reads()), (reads, 0));
    // A GPU the engine does not know is that, first.
    let nobody = engine.read_firmware_image(&GpuId::new("nope")).unwrap_err();
    assert!(matches!(nobody, CeilingError::UnknownGpu(_)), "{nobody:?}");
    // A backend with no ceiling side at all says the same.
    let generic = start(
        vec![gpu("g0", Fake { name: "generic", ..Fake::default() })],
        BaselineStore::Memory,
        JournalFinding::default(),
    );
    assert_eq!(generic.override_state(&id()).unwrap().image_read, ImageRead::not_possible(why));
}

#[test]
fn a_gpu_whose_pci_ids_are_not_known_gets_no_read() {
    let ceiling = FakeCeiling::new();
    ceiling.set_driver_image(Some(Ok(driver_image())));
    let mut found = ceiling_gpu("g0", 0x2860, &ceiling);
    found.identity.pci = None;
    let engine = start(vec![found], BaselineStore::Memory, JournalFinding::default());
    let why = image_read::no_model("g0");
    assert_eq!(engine.override_state(&id()).unwrap().image_read, ImageRead::not_possible(&why));
    let (error, text) = refused(&engine);
    assert!(matches!(error, CeilingError::CannotReadImage(_)) && text == why, "{error:?}");
    assert_eq!(ceiling.image_reads(), 0);
}

#[test]
fn the_state_says_whether_the_read_may_be_asked_for_and_never_calls_the_driver_for_it() {
    let (engine, ceiling) = readable();
    for _ in 0..3 {
        let state = engine.override_state(&id()).unwrap();
        assert_eq!(state.image_read, ImageRead::possible());
    }
    // A lookup for each answer, and not one read of the image.
    assert_eq!(ceiling.image_reads(), 0);
    assert_eq!(ceiling.image_lookups(), 3);
    // Values in the key: not possible, with the key's sentence.
    ceiling.set_key_values(vec![fake_key_value("romOverride00", 0x100A, 250_000)]);
    let state = engine.override_state(&id()).unwrap();
    let said = state.image_read.reason.clone().expect("a reason");
    assert!(!state.image_read.possible);
    assert!(said.contains("holds override values (romOverride00)"), "{said}");
    // A key that cannot be read: not possible either.
    ceiling.fail_key(GpuError::other("access denied"));
    let state = engine.override_state(&id()).unwrap();
    let said = state.image_read.reason.expect("a reason");
    assert!(said.contains("could not be read (access denied)"), "{said}");
    // The plan and the event read the state the same way, and read nothing.
    ceiling.set_key_values(Vec::new());
    let _ = engine.plan_override(&id(), &gt_core::OverrideRequest::proof());
    assert_eq!(ceiling.image_reads(), 0);
    // Possible says the read may be asked for, not that it is needed: it
    // stays possible while a usable image is held.
    engine.read_firmware_image(&id()).unwrap();
    let state = engine.override_state(&id()).unwrap();
    assert!(state.image.is_some() && state.image_read.possible);
    assert_eq!(ceiling.image_reads(), 1, "only the request read the image");
}

#[test]
fn an_image_is_read_when_none_is_held_and_recorded_as_the_drivers() {
    let (engine, ceiling) = readable();
    // The sampler stopped first, so that samples do not push the event out.
    assert!(engine.shutdown_within(std::time::Duration::from_secs(10)), "the sampler stopped");
    let events = engine.subscribe_events();
    let done = engine.read_firmware_image(&id()).unwrap();
    assert!(done.read);
    let held = done.state.image.clone().expect("the image read is held");
    assert_eq!((held.source, held.bytes, held.stored), (ImageSource::Driver, 8_192, false));
    assert_eq!(done.state.map, Some(fake_map()));
    assert_eq!(ceiling.image_reads(), 1);
    // The backend was handed the very bytes the driver gave, to build the
    // map, as for a file.
    assert!(ceiling.handed().contains(&driver_image()));
    // The `override` event went out with the state.
    let told: Vec<EngineEvent> = events.try_iter().collect();
    let sent = told.iter().any(|event| {
        matches!(event, EngineEvent::Override { state } if state.image == done.state.image)
    });
    assert!(sent, "the override event went out");
    let before = events.try_iter().count();
    // Asked again: a usable image is held, nothing is read (rule 3), and
    // the answer is the state as it is.
    let again = engine.read_firmware_image(&id()).unwrap();
    assert!(!again.read);
    assert_eq!(again.state, engine.override_state(&id()).unwrap());
    assert_eq!(ceiling.image_reads(), 1);
    // Nothing changed, so no event went out.
    let overrides = events
        .try_iter()
        .filter(|event| matches!(event, EngineEvent::Override { .. }))
        .count();
    assert_eq!((before, overrides), (0, 0));
    // A file given afterwards is recorded as a file's.
    let given = image(5, 4_096);
    ceiling.set_map(&given, Ok(fake_map()));
    let taken = engine.put_firmware_image(&id(), &given).unwrap();
    assert_eq!(taken.image.unwrap().source, ImageSource::File);
}

#[test]
fn a_held_image_that_does_not_reconcile_stands_and_one_of_another_gpu_is_replaced() {
    let (engine, ceiling) = readable();
    let held = image(9, 4_096);
    ceiling.set_map(&held, Err(MapError::DoesNotReconcile("not today".into())));
    engine.put_firmware_image(&id(), &held).unwrap();
    // This GPU's, though it does not reconcile today: nothing is read.
    let kept = engine.read_firmware_image(&id()).unwrap();
    assert!(!kept.read);
    assert_eq!(kept.state.no_map_reason.as_deref(), Some("not today"));
    // Nor while it could not be compared.
    ceiling.set_map(&held, Err(MapError::CannotRead("the driver did not answer".into())));
    assert!(!engine.read_firmware_image(&id()).unwrap().read);
    assert_eq!(ceiling.image_reads(), 0);
    // Refused now as another firmware version's (the driver changed): read.
    ceiling.set_map(&held, Err(MapError::NotThisGpu("another firmware version".into())));
    let done = engine.read_firmware_image(&id()).unwrap();
    assert!(done.read);
    assert_eq!(done.state.image.unwrap().source, ImageSource::Driver);
    assert_eq!(ceiling.image_reads(), 1);
}

#[test]
fn values_in_the_key_or_a_key_that_cannot_be_read_refuse_the_read_with_a_sentence() {
    let (engine, ceiling) = readable();
    ceiling.set_key_values(vec![fake_key_value("romOverride00", 0x100A, 250_000)]);
    let (error, text) = refused(&engine);
    assert!(matches!(error, CeilingError::ReadRefused(_)), "{error:?}");
    assert_eq!(error.fault(), CeilingFault::Machine);
    assert_eq!(
        text,
        "the GPU's driver key \
         holds override values (romOverride00), and the driver's copy of the image carries what \
         it loaded from them. Remove the values and restart Windows, then ask again; or the image \
         can be given as a file"
    );
    ceiling.fail_key(GpuError::other("access denied"));
    let (_, text) = refused(&engine);
    assert!(text.contains("could not be read (access denied)") && text.ends_with(AS_A_FILE));
    // The refusal is the sentence the state gave before the request.
    let state = engine.override_state(&id()).unwrap();
    assert_eq!(state.image_read.reason.as_deref(), Some(text.as_str()));
    // Nothing was read, and nothing is held.
    assert_eq!(ceiling.image_reads(), 0);
    assert_eq!(state.image, None);
}

#[test]
fn an_override_the_driver_may_still_hold_refuses_the_read_with_an_empty_key() {
    let rig = Rig::new("image-read-pending");
    rig.ceiling.set_driver_image(Some(Ok(driver_image())));
    rig.ceiling.set_map(&driver_image(), Ok(fake_map()));
    // Written: a usable image is held, so rule 3 answers before rule 2 and
    // nothing is read; the state still says why a read could not be made.
    rig.proof().unwrap();
    let answer = rig.engine.read_firmware_image(&id()).unwrap();
    assert!(!answer.read);
    let reason = answer.state.image_read.reason.unwrap();
    assert!(reason.contains("holds override values (romOverride00)"), "{reason}");
    assert_eq!(rig.ceiling.image_reads(), 0);
    // Removed in a later run of Windows: the key is empty, and the driver
    // keeps what it loaded until it loads again.
    rig.run_of_windows(TUESDAY);
    rig.ceiling.set_power(Some(super::tests_override_after::driver_with_max(174_000)));
    rig.engine.remove_override(&id(), WHO).unwrap();
    assert!(rig.ceiling.key_now().is_empty());
    assert_eq!(rig.state().status, OverrideStatus::RemovalPending);
    // The image held is the one the rig gave; make it another GPU's, so
    // that rule 3 does not answer first.
    rig.ceiling.set_map_for_other_images(Err(MapError::NotThisGpu("another GPU".into())));
    rig.ceiling.set_map(&image(3, 4096), Err(MapError::NotThisGpu("another GPU".into())));
    let error = rig.engine.read_firmware_image(&id()).unwrap_err();
    assert!(matches!(error, CeilingError::ReadRefused(_)), "{error:?}");
    assert_eq!(
        error.to_string(),
        "override values were \
         removed and the driver has not loaded since, so its copy of the image may still carry \
         them. Restart Windows, then ask again; or the image can be given as a file"
    );
    assert_eq!(rig.state().image_read.reason.as_deref(), Some(error.to_string().as_str()));
    assert_eq!(rig.ceiling.image_reads(), 0);
}

#[test]
fn an_image_that_came_beside_values_in_the_key_is_dropped() {
    let (engine, ceiling) = readable();
    ceiling.values_arrive_with_read(vec![fake_key_value("romOverride03", 0x100A, 250_000)]);
    let (error, text) = refused(&engine);
    assert!(matches!(error, CeilingError::ReadRefused(_)), "{error:?}");
    assert_eq!(
        text,
        "the firmware image read from the driver was dropped, because override values \
         (romOverride03) were in the GPU's driver key when it came, so it may carry them. Nothing \
         was kept; remove the values and restart Windows, then ask again; or the image can be \
         given as a file"
    );
    assert_eq!(ceiling.image_reads(), 1);
    let state = engine.override_state(&id()).unwrap();
    assert_eq!(state.image, None, "nothing was kept");
    assert!(ceiling.handed().is_empty(), "the image was not even mapped");
}

#[test]
fn a_read_the_driver_refuses_is_a_sentence_that_ends_in_the_file() {
    let (engine, ceiling) = readable();
    ceiling.set_driver_image(Some(Err(GpuError::vendor_call("NVAPI", -5))));
    let (error, text) = refused(&engine);
    assert!(matches!(error, CeilingError::ReadFailed(_)), "{error:?}");
    assert_eq!(error.fault(), CeilingFault::Machine);
    assert_eq!(
        text,
        "the firmware image could not be read from the driver: NVAPI failed with vendor status -5. \
         Nothing was kept; the image can be given as a file"
    );
    assert_eq!(engine.override_state(&id()).unwrap().image, None);
}

#[test]
fn what_the_driver_handed_over_is_checked_as_a_file_is() {
    let (engine, ceiling) = readable();
    // Not this GPU's, as the backend says: refused and not kept.
    ceiling.set_map(&driver_image(), Err(MapError::NotThisGpu("for device 2684".into())));
    let (error, text) = refused(&engine);
    assert!(matches!(error, CeilingError::ImageRefused(_)) && text == "for device 2684", "{error:?}");
    assert_eq!(engine.override_state(&id()).unwrap().image, None);
    // Empty, and too long for the app to keep.
    ceiling.set_driver_image(Some(Ok(Vec::new())));
    assert!(matches!(refused(&engine).0, CeilingError::Empty));
    ceiling.set_driver_image(Some(Ok(vec![0x55; FIRMWARE_IMAGE_MAX_BYTES + 1])));
    assert!(matches!(refused(&engine).0, CeilingError::TooLarge { .. }));
    assert_eq!(engine.override_state(&id()).unwrap().image, None);
}

#[test]
fn with_a_data_folder_the_source_is_stored_and_read_back_by_a_new_engine() {
    let dir = temp_dir("image-read-stored");
    let ceiling = FakeCeiling::new();
    ceiling.set_driver_image(Some(Ok(driver_image())));
    ceiling.set_map(&driver_image(), Ok(fake_map()));
    let engine = service(in_dir(&dir), &ceiling);
    let done = engine.read_firmware_image(&id()).unwrap();
    let image = done.state.image.expect("held");
    assert_eq!((image.source, image.stored), (ImageSource::Driver, true));
    let model = engine.system().gpus[0].pci.expect("the fake has PCI ids");
    let record = fs::read_to_string(dir.join(record_file_name(&model))).unwrap();
    assert!(record.contains("\"source\": \"driver\""), "{record}");
    drop(engine);
    // A new engine, and the command line's reader, find it as the driver's.
    let again = service(in_dir(&dir), &ceiling);
    let held = again.override_state(&id()).unwrap().image.expect("held");
    assert_eq!((held.source, held.sha256.as_str()), (ImageSource::Driver, image.sha256.as_str()));
    drop(again);
    let direct = reader(in_dir(&dir), &ceiling);
    assert_eq!(direct.override_state(&id()).unwrap().image.unwrap().source, ImageSource::Driver);
    // The image file is the bytes the driver gave, byte for byte.
    let rom = names(&dir).into_iter().find(|name| name.ends_with(".rom")).expect("a .rom");
    assert!(fs::read(dir.join(rom)).unwrap() == driver_image());
    // A stored image that no longer matches its record is not used: a read
    // takes its place.
    let rom = dir.join(crate::ceiling::image_file_name(&model));
    fs::write(&rom, image_flipped()).unwrap();
    let engine = service(in_dir(&dir), &ceiling);
    assert_eq!(engine.override_state(&id()).unwrap().image, None);
    let done = engine.read_firmware_image(&id()).unwrap();
    assert!(done.read && done.state.image.is_some_and(|held| held.source == ImageSource::Driver));
    assert_eq!(ceiling.image_reads(), 2);
    drop(engine);
    let _ = fs::remove_dir_all(&dir);
}

fn image_flipped() -> Vec<u8> {
    let mut bytes = driver_image();
    bytes[0] ^= 0xFF;
    bytes
}

#[test]
fn the_command_lines_reader_holds_what_it_read_in_memory_only() {
    let dir = temp_dir("image-read-direct");
    let ceiling = FakeCeiling::new();
    ceiling.set_driver_image(Some(Ok(driver_image())));
    ceiling.set_map(&driver_image(), Ok(fake_map()));
    let direct = reader(in_dir(&dir), &ceiling);
    let done = direct.read_firmware_image(&id()).unwrap();
    let held = done.state.image.expect("held");
    assert_eq!((held.source, held.stored), (ImageSource::Driver, false));
    assert!(!dir.exists() || names(&dir).iter().all(|name| !name.starts_with("firmware-")));
    let _ = fs::remove_dir_all(&dir);
}
