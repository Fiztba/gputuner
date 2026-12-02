//! Three leftovers of the adapter budget, through the engine, with fakes
//! throughout (a power plan in memory, a load that makes none, samples and
//! a clock the test chooses): a numbers' file that cannot be read, which the
//! state says and which no change writes over; a GPU's limit that changes
//! while the budget is off, which is told; and a calibration whose process
//! died, which the next start records. No real power plan is read or
//! written, no core is kept busy and nothing is switched on anywhere but in
//! a fake.

use std::sync::atomic::{AtomicU64, Ordering};

use gt_core::budget::{CalibrationStep, Reserve, ReserveOrigin};
use gt_core::TelemetrySample;

use super::tests::test_trust;
use super::tests_budget::{
    budget_engine, laptop_curve, on_battery, on_mains, BudgetRig, START_MS, WHO,
};
use super::*;
use crate::budget::{file, BudgetError, BudgetFile, BUDGET_FILE};
use crate::testing::{FakeControls, FakeLoad, FakePowerPlan};

/// A reserve of `mw` the user entered.
fn entered(mw: u32) -> Reserve {
    Reserve {
        mw,
        origin: ReserveOrigin::Entered,
        at_unix_s: START_MS / 1_000,
        idle_mw: None,
        loaded_mw: None,
        gpu_uncounted: false,
    }
}

/// Whether `outcome` was refused as not available, with a sentence that
/// says that the numbers' file cannot be used.
fn refused_unread(outcome: Result<crate::BudgetChange, BudgetError>) -> String {
    let error = outcome.err().expect("a refusal");
    assert!(matches!(error, BudgetError::NotAvailable(_)), "{error:?}");
    let text = error.to_string();
    assert!(text.contains("numbers' file cannot be used"), "{text}");
    text
}

/// The numbers' file is damaged. Until 2026-12-02 the state then read as
/// "off, nothing stored", with nothing that said that numbers exist and
/// could not be read. Now the state says so, with why; and every change a
/// client can ask for is refused with nothing written, so that the numbers
/// that could not be read are not lost (that part was so already).
#[test]
fn a_numbers_file_that_cannot_be_read_says_so_and_nothing_is_written_over_it() {
    let dir = super::tests::temp_dir("budget-unread");
    let (plan, load) = (FakePowerPlan::laptop(), FakeLoad::new());
    let clock = Arc::new(AtomicU64::new(START_MS));
    // A file the user filled, then damaged on disk.
    let damaged = b"{ \"version\": 1, \"reserve\": { not json";
    // The folder is made as the service makes it (protected), then the
    // file is damaged.
    file::save(&dir, &test_trust(), &BudgetFile::default()).unwrap();
    std::fs::write(dir.join(BUDGET_FILE), damaged).unwrap();
    let engine = budget_engine(&dir, &plan, &load, &clock);
    let state = engine.budget_state();
    let why = state.file_unread.clone().expect("the state says that the file could not be read");
    assert!(why.contains(BUDGET_FILE) || why.contains("numbers' file"), "{why}");
    assert!(!state.enabled && state.reserve.is_none(), "the figures are not known");

    // Every change is refused, and the file stays as it was.
    let events = engine.subscribe_events();
    engine.calibration_sample(&SampleEvent::System { sample: on_mains(Some(16_000)) });
    refused_unread(engine.set_system_reserve(Some(30_000), WHO));
    refused_unread(engine.set_system_reserve(None, WHO));
    refused_unread(engine.set_total_draw_limit(Some(200_000), WHO));
    refused_unread(engine.set_budget_enabled(true, WHO));
    refused_unread(engine.set_budget_enabled(false, WHO));
    let text = engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap_err().to_string();
    assert!(text.contains("numbers' file cannot be used"), "{text}");
    engine.calibration_sample(&SampleEvent::System { sample: on_battery(Some(-40_000), Some(16_000), 80) });
    let text = engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap_err().to_string();
    assert!(text.contains("numbers' file cannot be used"), "{text}");
    // Forgetting a learned limit: none is known, so nothing is written.
    let forgot = engine.forget_learned_limit(WHO).unwrap();
    assert!(forgot.state.file_unread.is_some());
    // A new adapter rating is stored in the machine's settings; the learned
    // limit in the numbers' file cannot be forgotten meanwhile.
    engine.set_adapter_rating(Some(330_000)).unwrap();
    assert_eq!(std::fs::read(dir.join(BUDGET_FILE)).unwrap(), damaged);
    assert_eq!(load.starts(), 0);
    assert!(plan.writes().is_empty());
    // Every state told meanwhile says it too.
    for event in events.try_iter() {
        if let crate::events::EngineEvent::Budget { state } = event {
            assert!(state.file_unread.is_some(), "{state:?}");
        }
    }

    // Once a good file is there, the tick reads it, and the state no
    // longer says it.
    let good = BudgetFile { reserve: Some(entered(31_000)), ..BudgetFile::default() };
    file::save(&dir, &test_trust(), &good).unwrap();
    clock.fetch_add(5_000, Ordering::SeqCst);
    let lines = engine.calibration_tick();
    assert!(lines.iter().any(|line| line.contains("is read now")), "{lines:?}");
    let state = engine.budget_state();
    assert_eq!(state.file_unread, None);
    assert_eq!(state.reserve.map(|reserve| reserve.mw), Some(31_000));
    drop(engine);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The budget is off and everything it needs is stored, so its state says
/// what would hold if it were switched on. A profile lowers the GPU's power
/// limit. Until 2026-12-02 no `budget` event went out, and the window showed
/// the figure from before until "Read again". Now the next pass tells it,
/// once, and a pass with nothing changed tells nothing.
#[test]
fn a_gpus_limit_changed_while_the_budget_is_off_is_told_once() {
    let controls = FakeControls::laptop();
    let file = BudgetFile { reserve: Some(entered(31_000)), cpu_curve: laptop_curve(), ..BudgetFile::default() };
    let rig = BudgetRig::seeded_over("budget-off-limit", &file, Some(&controls));
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    // The allowance is 299 W; beside the GPU's limit of 175 W, 124 W fits.
    let before = rig.engine.budget_state();
    assert!(!before.enabled);
    assert_eq!(before.clamp.fitting_sustained_mw, Some(124_000));
    let gpu = |limit: u32| {
        let sample = TelemetrySample {
            power_mw: Some(20_000),
            power_limit_mw: Some(limit),
            ..TelemetrySample::empty(0)
        };
        rig.engine.calibration_sample(&SampleEvent::Gpu { gpu: gt_core::GpuId::new("g0"), sample });
    };
    gpu(175_000);
    rig.pass(0, on_mains(Some(16_000)));
    gpu(175_000);
    rig.pass(1, on_mains(Some(16_000)));
    let _ = rig.told();

    // The profile sets 120 W: 179 W fits beside it now.
    controls.power_limit().set_current(120_000);
    gpu(120_000);
    rig.pass(2, on_mains(Some(16_000)));
    let told = rig.told();
    let [state] = &told[..] else { panic!("one event: {told:?}") };
    assert!(!state.enabled);
    assert_eq!(state.clamp.fitting_sustained_mw, Some(179_000));
    // Nothing changed since: nothing told, pass after pass, and the GPU's
    // controls are not read because time has passed (that would keep a
    // GPU that could rest awake for as long as the budget is off).
    let reads = controls.power_limit().reads();
    for second in 3..60 {
        gpu(120_000);
        rig.pass(second, on_mains(Some(16_000)));
    }
    assert!(rig.told().is_empty());
    assert_eq!(controls.power_limit().reads(), reads, "no read without a change");
    assert!(rig.plan.writes().is_empty(), "the budget is off: no cap");
    rig.finish();
}

/// The service dies in the middle of a calibration of the reserve. Until
/// 2026-12-02 nothing in the numbers' file said that a run was under way,
/// and after the restart the state showed the outcome of the run before it,
/// or none. Now the run is stamped in the file before it starts, and the
/// next start records that it ended because the service stopped without
/// ending it, with the time, and clears the stamp.
#[test]
fn a_calibration_whose_process_died_is_recorded_at_the_next_start() {
    let rig = BudgetRig::new("budget-died");
    rig.pass(0, on_battery(Some(-40_000), Some(16_000), 80));
    rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap();
    let path = rig.dir.join(BUDGET_FILE);
    let at_death = std::fs::read(&path).unwrap_or_default();
    let json: serde_json::Value = serde_json::from_slice(&at_death).unwrap_or_default();
    assert!(json.get("under_way").is_some_and(|stamp| !stamp.is_null()), "the run is stamped: {json}");

    // The process dies: nothing ends the run. The file stays as it was.
    let BudgetRig { dir, mut engine, .. } = rig;
    engine.shutdown();
    drop(engine);
    std::fs::write(&path, &at_death).unwrap();
    let (plan, load) = (FakePowerPlan::laptop(), FakeLoad::new());
    let clock = Arc::new(AtomicU64::new(START_MS + 600_000));
    let engine = budget_engine(&dir, &plan, &load, &clock);
    let lines = engine.budget_at_start();
    assert!(lines.iter().any(|line| line.contains("stopped without ending it")), "{lines:?}");
    let outcome = engine.budget_state().last_calibration.expect("an outcome");
    assert_eq!(outcome.step, CalibrationStep::Reserve);
    assert!(!outcome.stored);
    assert_eq!(outcome.at_unix_s, (START_MS + 600_000) / 1_000);
    assert!(outcome.text.contains("ended because the service stopped without ending it"), "{}", outcome.text);
    let stored = file::load(&dir, &test_trust()).unwrap();
    assert_eq!(stored.last_calibration, Some(outcome.clone()));
    assert_eq!(stored.under_way, None, "the stamp is cleared");
    // Said once: a second engine of the same start finds nothing.
    assert!(!engine.budget_at_start().iter().any(|line| line.contains("stopped without")));
    drop(engine);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A run that ends as it should leaves no stamp; an engine that replaces
/// another while a run is under way records nothing; and a file from before
/// the stamp reads with none.
#[test]
fn a_run_that_ends_leaves_no_stamp_and_an_older_file_has_none() {
    let rig = BudgetRig::new("budget-stamp-ends");
    rig.pass(0, on_battery(Some(-40_000), Some(16_000), 80));
    rig.engine.start_calibration(CalibrationStep::Reserve, WHO).unwrap();
    assert!(rig.file().under_way.is_some());
    // Built while the first still serves, as the service does.
    let next = budget_engine(&rig.dir, &rig.plan, &rig.load, &rig.clock);
    assert!(!next.budget_at_start().iter().any(|line| line.contains("stopped without")));
    assert!(next.calibration_under_way());
    drop(next);
    rig.engine.end_calibration("for a stop of the service");
    let stored = rig.file();
    assert_eq!(stored.under_way, None);
    assert!(stored.last_calibration.as_ref().is_some_and(|outcome| !outcome.text.contains("without ending it")));
    // A file written before the stamp existed.
    let mut older = serde_json::to_value(&stored).unwrap();
    older.as_object_mut().unwrap().remove("under_way");
    assert_eq!(serde_json::from_value::<BudgetFile>(older).unwrap(), stored);
    rig.finish();
}
