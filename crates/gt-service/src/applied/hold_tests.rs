//! The hold in the service: at start, beside the decisions about the
//! override, and on the watch's tick, with the log lines. The GPU is on the
//! engine crate's fake backend, whose driver key is a list held in memory
//! and whose power limit lives in memory and follows the board power
//! maximum the fake driver reports: no registry value is created, changed
//! or deleted anywhere, no hardware is touched, and the data folder is a
//! fresh folder under the system temp directory.

use std::fs;
use std::path::PathBuf;

use gt_core::{
    GpuId, MapFieldKind, OverrideRecord, OverrideRequest, OverrideStatus, OverrideValue,
    PlannedValue, PowerPolicyRole, PowerPolicyUnit, TouchedField,
};
use gt_engine::ceiling::journal::{self, JournalIdentity, JournalStatus, OverrideJournal};
use gt_engine::discovery::{DiscoveredGpu, Guarded};
use gt_engine::testing::{fake_map, fake_policies, identity, Fake, FakeCeiling, FakeControls, FakeLimit};

use super::*;
use crate::supervisor::recover_tuning;
use crate::testing::{engine_in, temp_dir, test_trust, unique_gpu, wait_for, MONDAY, TUESDAY};

/// A GPU of its own with a power ceiling of 200 W (on a factory 175 W)
/// written in the run of Windows MONDAY, and the driver reporting the
/// raised maximum: the power limit, which holds no limit of its own, reads
/// 200 W.
struct Raised {
    dir: PathBuf,
    gpu: String,
    ceiling: FakeCeiling,
    limit: FakeLimit,
}

impl Raised {
    fn new(tag: &str) -> Self {
        let (dir, gpu, ceiling) = (temp_dir(tag), unique_gpu(tag), FakeCeiling::new());
        let mut driver = fake_policies();
        driver.policies[0].max_raw = Some(200_000);
        ceiling.set_power(Some(driver));
        let limit = FakeLimit::following(&ceiling, 5_000, 150_000);
        let raised = Self { dir, gpu, ceiling, limit };
        let touches = TouchedField {
            policy: 0,
            role: PowerPolicyRole::TotalBoardPower,
            unit: PowerPolicyUnit::Milliwatt,
            field: MapFieldKind::Maximum,
            factory: 175_000,
        };
        let written = PlannedValue {
            name: "romOverride00".into(),
            data_hex: "01000000000a10000004400d0300".into(),
            touches,
            value: 200_000,
        };
        let record = OverrideRecord { version_hex: Some("0100000000".into()), offset: 0x100A, value: 200_000 };
        let value = OverrideValue { name: written.name.clone(), data_hex: written.data_hex.clone(), record: Some(record) };
        raised.ceiling.set_key_values(vec![value]);
        let found = raised.found();
        let entry = OverrideJournal {
            gpu: found.identity.id.clone(),
            identity: JournalIdentity {
                pci: found.identity.pci,
                firmware_version: "1.0".into(),
                vbios_version: found.identity.vbios_version.clone(),
                driver_version: found.identity.driver.version.clone(),
            },
            proof: false,
            request: OverrideRequest { power_ceiling_mw: Some(200_000), ..OverrideRequest::default() },
            factory: vec![touches],
            written: vec![written],
            key_before: Vec::new(),
            policies: fake_policies().policies,
            platform: None,
            boot_session: Some(MONDAY),
            written_at_unix_s: 1_763_553_600,
            who: r"MACHINE\owner".into(),
            status: JournalStatus::Written,
            first_run: None,
            check: None,
            owed: None,
            deleted_after_load: None,
            kept: None,
            reload: None,
            image_sha256: None,
        };
        journal::save(&raised.dir, &test_trust(), &entry).unwrap();
        raised
    }

    /// The GPU on the fake backend: its key, its map, its policies and its
    /// power limit.
    fn found(&self) -> DiscoveredGpu {
        let controls = FakeControls::new().with(self.limit.clone());
        let backend = Fake { name: "fake", ceiling: Some(self.ceiling.clone()), controls: Some(controls), ..Fake::default() };
        DiscoveredGpu {
            identity: identity(&self.gpu, 0x10de, "1.0"),
            backend: Guarded::new(Box::new(backend)),
            fallback_reason: None,
            identity_errors: Vec::new(),
        }
    }

    /// A service engine in the run of Windows TUESDAY, with the firmware
    /// image taken.
    fn engine(&self) -> Engine {
        let mut engine = engine_in(&self.dir, vec![self.found()]);
        engine.set_boot_session_source(Arc::new(|| Some(TUESDAY)));
        let image: Vec<u8> = (0..512u32).map(|i| (i % 241) as u8).collect();
        self.ceiling.set_map(&image, Ok(fake_map()));
        engine.put_firmware_image(&GpuId::new(self.gpu.as_str()), &image).unwrap();
        engine
    }

    fn lines(&self, part: &str) -> Vec<String> {
        log::capture::containing(&self.gpu).into_iter().filter(|line| line.contains(part)).collect()
    }

    fn finish(self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// The line of a hold written from 200 W to 175 W, after "override on GPU
/// <gpu>: ".
const HELD: &str = "the power limit read 200.0 W, above the factory maximum of 175.0 W, while a power ceiling of GPUTuner's is in force and no power limit is applied; it was written at 175.0 W and reads back so";

#[test]
fn the_start_holds_the_power_limit_before_the_decisions_and_the_check() {
    let raised = Raised::new("svc-hold-start");
    let (slot, stop) = (EngineSlot::new(), Stop::new());
    let engine = raised.engine();
    assert_eq!(raised.limit.current(), Some(200_000), "the raised maximum is in force");
    let lines = recover_tuning(&engine, &slot, &stop);
    let gpu = &raised.gpu;
    let first = lines.iter().position(|line| line.starts_with(&format!("override on GPU {gpu}: this is the first run of Windows under the values GPUTuner wrote")));
    let held = lines.iter().position(|line| line == &format!("override on GPU {gpu}: {HELD}"));
    // The hold comes first ("The sequence", step 7, as brief P18-S has it),
    // which replaces "after the decisions".
    assert!(matches!((first, held), (Some(first), Some(held)) if held < first), "{lines:?}");
    assert_eq!(raised.limit.own_limit(), Some(175_000));
    assert_eq!(engine.override_state(&GpuId::new(gpu.as_str())).unwrap().status, OverrideStatus::Written, "the check is not due yet");
    assert!(engine.tuning_state(&GpuId::new(gpu.as_str())).status == gt_core::TuningStatus::None, "nothing is applied");
    // Once the service is stopping nothing is held at start.
    stop.request();
    raised.limit.drop_own_limit();
    let lines = recover_tuning(&engine, &slot, &stop);
    assert!(!lines.iter().any(|line| line.contains("power limit")), "{lines:?}");
    assert_eq!(raised.limit.own_limit(), None);
    engine.shutdown_within(Duration::from_secs(5));
    raised.finish();
}

#[test]
fn the_watch_holds_the_power_limit_again_after_a_driver_reset_and_logs_each_write() {
    let raised = Raised::new("svc-hold-tick");
    let (slot, stop) = (Arc::new(EngineSlot::new()), Stop::new());
    let engine = raised.engine();
    recover_tuning(&engine, &slot, &stop);
    slot.install(engine);
    // The supervisor logs the lines of the start; here only the watch's.
    let watch = Watch {
        slot: Arc::clone(&slot),
        stop: Arc::clone(&stop),
        every: Duration::from_millis(20),
        poll: Duration::from_millis(10),
        settle_after: START_UP_SURVIVAL,
        check_after: gt_engine::OVERRIDE_CHECK_AFTER,
        discovery_minute: DISCOVERY_MINUTE,
    };
    let thread = watch.spawn().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(raised.lines("power limit").is_empty(), "nothing to do, nothing logged");
    assert_eq!(raised.limit.writes(), [175_000]);
    // A driver reset drops the policy's own limit.
    raised.limit.drop_own_limit();
    wait_for("the hold", || raised.limit.own_limit() == Some(175_000));
    wait_for("its line", || raised.lines(HELD).len() == 1);
    assert_eq!(raised.limit.writes(), [175_000, 175_000]);
    // Once the service is stopping the watch holds nothing more.
    slot.end_tuning();
    raised.limit.drop_own_limit();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(raised.limit.own_limit(), None);
    stop.request();
    wait_for("the watch to end", || thread.is_finished());
    thread.join().unwrap();
    let engine = slot.get().unwrap();
    engine.shutdown_within(Duration::from_secs(5));
    raised.finish();
}

#[test]
fn a_hold_that_fails_three_times_in_a_row_removes_the_override_and_says_so() {
    let raised = Raised::new("svc-hold-fails");
    let slot = EngineSlot::new();
    let engine = raised.engine();
    raised.limit.fail_next_writes(3, gt_core::GpuError::other("the driver refused the limit"));
    for _ in 0..3 {
        hold(&engine, &slot);
    }
    assert_eq!(raised.lines("(failure 1 of 3 in a row)").len(), 1);
    assert_eq!(raised.lines("(failure 2 of 3 in a row)").len(), 1);
    assert_eq!(raised.lines("could not be held there: the driver did not accept the write (the driver refused the limit) (failure 3 of 3 in a row)").len(), 1);
    let reason = "the power limit could not be held at the factory maximum 3 times in a row (the last time: the driver did not accept the write (the driver refused the limit)), and a ceiling GPUTuner cannot hold down is not left in force, so the values GPUTuner wrote (romOverride00) are deleted and the override journal is closed as unexpected";
    assert_eq!(raised.lines(reason).len(), 1);
    let closed = format!("override on GPU {}: the override journal is closed as unexpected; the driver may still hold them until it next loads, so a restart of Windows or a reload of the driver is needed", raised.gpu);
    assert_eq!(raised.lines(&closed).len(), 1);
    let deleted = raised.lines(&format!("override on GPU {}: deleted romOverride00 = 01000000000a10000004400d0300", raised.gpu));
    assert_eq!(deleted.len(), 1, "{deleted:?}");
    assert!(raised.ceiling.key_now().is_empty());
    assert_eq!(engine.override_state(&GpuId::new(raised.gpu.as_str())).unwrap().status, OverrideStatus::RemovalPending);
    engine.shutdown_within(Duration::from_secs(5));
    raised.finish();
}

#[test]
fn in_safe_mode_neither_the_start_nor_the_watch_holds_or_decides_anything() {
    let raised = Raised::new("svc-hold-safe-mode");
    let slot = EngineSlot::new().with_safe_mode(true);
    let engine = raised.engine();
    let lines = recover_tuning(&engine, &slot, &Stop::new());
    assert!(lines.iter().all(|line| line.contains("Windows is running in Safe Mode")), "{lines:?}");
    hold(&engine, &slot);
    override_tick(&engine, &slot, Duration::from_secs(600), gt_engine::OVERRIDE_CHECK_AFTER, true);
    assert_eq!(raised.limit.own_limit(), None, "the hold wrote nothing");
    assert!(raised.limit.writes().is_empty());
    assert!(raised.lines("power limit").is_empty());
    let entry = journal::load(&raised.dir, &test_trust(), &GpuId::new(raised.gpu.as_str())).unwrap().unwrap();
    assert_eq!(entry.first_run, None, "nothing was decided at start");
    assert_eq!(raised.ceiling.key_now().len(), 1, "nothing was deleted by the engine");
    engine.shutdown_within(Duration::from_secs(5));
    raised.finish();
}
