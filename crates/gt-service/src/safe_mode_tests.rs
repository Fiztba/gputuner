//! The removal at the start of a run in Safe Mode and its log lines, on the
//! engine crate's fake backend and a class key in memory over its driver
//! key. No registry value is created, changed or deleted anywhere, and the
//! data folder is a fresh folder under the system temp directory.

use std::time::Duration;

use gt_core::{GpuId, OverrideRequest, OverrideStatus};
use gt_engine::testing::{fake_map, fake_policies, CeilingRegistry, FakeCeiling};

use super::*;
use crate::testing::{ceiling_gpu, engine_in, in_session, temp_dir, test_trust, unique_gpu, MONDAY, TUESDAY};

#[test]
fn the_values_are_deleted_and_every_step_is_a_line_for_the_log() {
    let (dir, gpu, ceiling) = (temp_dir("safe-mode-lines"), unique_gpu("safe-mode-lines"), FakeCeiling::new());
    let id = GpuId::new(gpu.as_str());
    let image: Vec<u8> = (0..512u32).map(|i| (i % 233) as u8).collect();
    ceiling.set_map(&image, Ok(fake_map()));
    ceiling.set_power(Some(fake_policies()));
    let engine = in_session(engine_in(&dir, vec![ceiling_gpu(&gpu, Some(ceiling.clone()))]), Some(MONDAY));
    engine.put_firmware_image(&id, &image).unwrap();
    engine.apply_override(&id, &OverrideRequest::proof(), r"MACHINE\owner").unwrap();
    assert!(engine.shutdown_within(Duration::from_secs(5)));
    drop(engine);
    let written = ceiling.key_now()[0].data_hex.clone();

    let safe = SafeMode {
        data_dir: Ok(dir.clone()),
        trust: test_trust(),
        registry: Box::new(CeilingRegistry::new(ceiling.clone(), 0x10de, 0x1234, Some(TUESDAY))),
    };
    let lines = remove_at_start(&safe);
    let file = gt_engine::ceiling::journal_file_name(&id);
    assert_eq!(
        lines,
        [
            SAFE_MODE_START.to_owned(),
            format!("Safe Mode: Deleted romOverride00 = {written} in the driver key 0000 (Fake NVIDIA adapter)."),
            format!("Safe Mode: Override journal {file} (GPU {gpu}): closed as removed in Safe Mode."),
            "Safe Mode: Start Windows normally: the graphics driver is not loaded in Safe Mode, and when it next loads it no longer finds the values that were deleted.".to_owned(),
        ]
    );
    assert!(ceiling.key_now().is_empty());
    // The next normal start shows what happened.
    let engine = in_session(engine_in(&dir, vec![ceiling_gpu(&gpu, Some(ceiling.clone()))]), Some(TUESDAY + 1));
    assert_eq!(engine.override_state(&id).unwrap().status, OverrideStatus::RemovedInSafeMode);
    assert!(engine.shutdown_within(Duration::from_secs(5)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn without_a_data_folder_nothing_is_deleted_and_the_log_says_why() {
    let ceiling = FakeCeiling::new();
    let safe = SafeMode {
        data_dir: Err("the program data folder is not known".into()),
        trust: test_trust(),
        registry: Box::new(CeilingRegistry::new(ceiling, 0x10de, 0x1234, Some(TUESDAY))),
    };
    assert_eq!(
        remove_at_start(&safe),
        [
            SAFE_MODE_START.to_owned(),
            "Safe Mode: the data folder cannot be located (the program data folder is not known), so the override journals cannot be read and no override value was deleted".to_owned(),
        ]
    );
}
