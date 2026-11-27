//! The curve's calibration through the engine, second by second, with
//! fakes throughout: a power plan in memory whose every write is noted with
//! whether the load ran at that moment, a load that makes none, samples the
//! test chooses and a clock the test moves. Here: the cap at the floor
//! before the load starts, each point, each way it ends, each with the load
//! stopped before the cap is cleared, and the refusals beside a GPU. No real
//! power plan is read or written and no core is kept busy.

use gt_core::budget::{CalibrationPhase, CalibrationStep, CurvePoint};
use gt_core::cpu_cap::CPU_CAP_FLOOR_MHZ;

use super::tests_budget::{laptop_draw, on_mains, BudgetRig, START_MS, WHO};
use super::tests_budget_switch::refused;
use crate::budget::BudgetFile;
use crate::testing::{FakePlanWrite, BALANCED};

/// Drives a curve's calibration on `rig` from `from` until it is over:
/// each pass the package draws what `draw` says under the cap the journal
/// holds, and `g0`, when `gpu` is given, what it says. Returns the lines and
/// the second the run ended.
pub(super) fn drive_curve(
    rig: &BudgetRig,
    from: u64,
    draw: impl Fn(Option<u32>) -> u32,
    gpu: Option<&dyn Fn(u64) -> u32>,
) -> (Vec<String>, u64) {
    let mut lines = Vec::new();
    for second in from..400 {
        if let Some(gpu) = gpu {
            rig.gpu_at(Some(gpu(second)));
        }
        lines.extend(rig.pass(second, on_mains(Some(draw(rig.cap())))));
        if !rig.engine.calibration_under_way() {
            return (lines, second);
        }
    }
    panic!("the calibration never ended")
}

#[test]
fn a_whole_curve_sets_the_floor_before_the_load_raises_it_point_by_point_and_stores_it() {
    let rig = BudgetRig::new("budget-curve");
    let writes = rig.watch_writes();
    rig.pass(0, on_mains(Some(16_000)));
    let started = rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap();
    let run = started.state.calibration.unwrap();
    assert_eq!((run.step, run.phase), (CalibrationStep::CpuMinimum, CalibrationPhase::Loaded));
    assert_eq!(run.ends_at_unix_s, START_MS / 1_000 + 182, "thirty points at the latest");
    assert!(started.lines[0].contains(WHO) && started.lines[0].contains("started"), "{:?}", started.lines);
    assert_eq!(rig.told(), [started.state.clone()]);
    // The cap stood at the floor before the load started, in the journal
    // with an account that says who set it.
    assert_eq!(writes.lock().unwrap().as_slice(), [(CPU_CAP_FLOOR_MHZ, false)]);
    assert!(rig.load.running());
    let entry = rig.engine.cpu_cap_entry().expect("the journal entry of the cap");
    assert_eq!(entry.applied_mhz, CPU_CAP_FLOOR_MHZ);
    assert_eq!(entry.who, format!("the calibration of the CPU minimum, for {WHO}"));
    let (lines, second) = drive_curve(&rig, 1, laptop_draw, None);
    // Nine points, the last two level: the end at 5000 MHz.
    assert_eq!(second, 8 + 8 * 6);
    assert!(lines.iter().any(|line| line.contains("the point at 1000 MHz is 26.0 W")), "{lines:?}");
    let writes = writes.lock().unwrap().clone();
    let caps: Vec<u32> = writes.iter().map(|(cap, _)| *cap).collect();
    assert_eq!(caps, [1_000, 1_500, 2_000, 2_500, 3_000, 3_500, 4_000, 4_500, 5_000, 0]);
    // Every raise with the load running, the clearing with it stopped.
    assert!(writes[1..9].iter().all(|(_, running)| *running), "{writes:?}");
    assert_eq!(writes[9], (0, false), "the load stops before the cap is cleared");
    assert!(!rig.load.running());
    assert_eq!(rig.engine.cpu_cap_entry(), None);
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]));
    let state = rig.engine.budget_state();
    assert_eq!(state.calibration, None);
    assert_eq!(state.cpu_curve.len(), 9);
    assert_eq!(state.cpu_curve[5], CurvePoint { cap_mhz: 3_500, mw: 119_500 });
    let minimum = state.cpu_minimum.expect("a CPU minimum");
    assert_eq!((minimum.mw, minimum.uncapped_mw, minimum.cap_mhz), (26_000, 152_000, CPU_CAP_FLOOR_MHZ));
    let outcome = state.last_calibration.clone().unwrap();
    assert!(outcome.stored && outcome.step == CalibrationStep::CpuMinimum);
    assert!(outcome.text.contains("9 points") && outcome.text.contains("no longer binds"), "{}", outcome.text);
    // On disk as in memory.
    let file = rig.file();
    assert_eq!(file.cpu_curve, state.cpu_curve);
    assert_eq!(file.cpu_minimum, Some(minimum));
    assert_eq!(rig.told().last(), Some(&state));
    rig.finish();
}

#[test]
fn a_cap_that_does_nothing_stores_nothing_and_is_cleared() {
    let rig = BudgetRig::new("budget-cap-nothing");
    rig.pass(0, on_mains(Some(150_000)));
    rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap();
    let (_, second) = drive_curve(&rig, 1, |_| 150_000, None);
    assert_eq!(second, 20, "three level points");
    let state = rig.engine.budget_state();
    assert_eq!((state.cpu_minimum, state.cpu_curve.len()), (None, 0));
    let outcome = state.last_calibration.unwrap();
    assert!(!outcome.stored);
    let said = &outcome.text;
    assert!(said.contains("stored nothing") && said.contains("did not lower"), "{said}");
    assert_eq!(rig.engine.cpu_cap_entry(), None);
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]));
    assert!(!rig.load.running());
    assert_eq!(rig.file().cpu_minimum, None);
    rig.finish();
}

#[test]
fn beside_a_gpu_the_curve_is_refused_while_it_is_busy_and_ends_when_it_wakes() {
    let rig = BudgetRig::seeded("budget-curve-gpu", &BudgetFile::default(), true);
    let start = || rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO);
    // The draw of the GPU not read in the newest pass.
    rig.gpu_at(None);
    rig.pass(0, on_mains(Some(16_000)));
    let text = refused(start(), "wrong_state");
    assert!(text.contains("draw of GPU g0 cannot be read"), "{text}");
    // Busy: 100 W is more than a third of 175 W.
    rig.gpu_at(Some(100_000));
    rig.pass(1, on_mains(Some(16_000)));
    let text = refused(start(), "wrong_state");
    assert!(text.contains("100.0 W") && text.contains("58.3 W") && text.contains("close what uses the GPU"), "{text}");
    assert!(rig.plan.writes().is_empty());
    assert_eq!(rig.load.starts(), 0);
    // Idle: it starts; at 20 s the GPU wakes up.
    let writes = rig.watch_writes();
    rig.gpu_at(Some(30_000));
    rig.pass(2, on_mains(Some(16_000)));
    start().unwrap();
    let gpu = |second: u64| if second < 20 { 30_000 } else { 90_000 };
    let (_, second) = drive_curve(&rig, 3, laptop_draw, Some(&gpu));
    assert_eq!(second, 20);
    let outcome = rig.engine.budget_state().last_calibration.unwrap();
    assert!(!outcome.stored && outcome.text.contains("GPU g0 drew 90.0 W"), "{}", outcome.text);
    // The cap went back to the floor, then the load stopped, then the cap
    // was cleared.
    let writes = writes.lock().unwrap().clone();
    let n = writes.len();
    assert_eq!(writes[n - 2..], [(CPU_CAP_FLOOR_MHZ, true), (0, false)], "{writes:?}");
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]));
    rig.finish();
}

#[test]
fn near_the_allowance_the_curve_ends_at_the_point_before_with_the_floor_first() {
    // A limit of 240 W less a reserve of 31 W: an allowance of 209 W, and a
    // headroom of two bands of 240 W, 12 W. Beside the GPU at 50 W, 4000
    // MHz makes 202 W, within 12 W of it; 3500 MHz's 169.5 W is not.
    let rig = BudgetRig::seeded("budget-curve-headroom", &BudgetFile::default(), true);
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    rig.engine.set_total_draw_limit(Some(240_000), WHO).unwrap();
    let writes = rig.watch_writes();
    rig.gpu_at(Some(50_000));
    rig.pass(0, on_mains(Some(16_000)));
    rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap();
    drive_curve(&rig, 1, laptop_draw, Some(&|_| 50_000));
    let state = rig.engine.budget_state();
    let outcome = state.last_calibration.unwrap();
    assert!(outcome.stored && outcome.text.contains("within 12.0 W"), "{}", outcome.text);
    assert_eq!(state.cpu_curve.last().map(|point| point.cap_mhz), Some(3_500));
    let writes = writes.lock().unwrap().clone();
    let n = writes.len();
    assert_eq!(writes[n - 3..], [(4_000, true), (CPU_CAP_FLOOR_MHZ, true), (0, false)], "{writes:?}");
    rig.finish();
}

#[test]
fn after_thirty_points_it_ends_and_the_curve_is_stored() {
    let rig = BudgetRig::new("budget-curve-thirty");
    rig.pass(0, on_mains(Some(16_000)));
    rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap();
    // A tenth more a point: each rise is more than 5 % of the highest draw
    // so far, so the cap never stops binding.
    let draw = |cap: Option<u32>| (0..(cap.unwrap_or(1_000) - 1_000) / 500).fold(26_000u32, |mw, _| mw + mw / 10);
    let (_, second) = drive_curve(&rig, 1, draw, None);
    assert_eq!(second, 182);
    let state = rig.engine.budget_state();
    assert_eq!(state.cpu_curve.len(), 30);
    assert!(state.last_calibration.unwrap().text.contains("thirty points"));
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]));
    assert!(!rig.load.running());
    rig.finish();
}

/// Asserts on the writes of the plan, in order, that the load never ran
/// while the plan was left with no cap: every write of no cap came with the
/// load stopped, the load was never started again after one, and it is
/// stopped at the end with no cap left.
fn never_loaded_without_a_cap(rig: &BudgetRig, writes: &[(u32, bool)]) {
    if let Some(first_clear) = writes.iter().position(|(cap, _)| *cap == 0) {
        assert!(writes[first_clear..].iter().all(|(_, running)| !running), "{writes:?}");
    }
    assert!(!rig.load.running());
    assert_eq!(rig.plan.caps(BALANCED), Some([0; 3]));
    assert_eq!(rig.engine.cpu_cap_entry(), None);
}

#[test]
fn a_first_write_to_the_floor_that_fails_never_starts_the_load() {
    let rig = BudgetRig::new("budget-curve-floor-fails");
    rig.plan.script_writes(vec![FakePlanWrite::Refused("access denied".into())]);
    let writes = rig.watch_writes();
    rig.pass(0, on_mains(Some(16_000)));
    let text = refused(rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO), "not_available");
    assert!(text.contains("could not be set to its floor"), "{text}");
    assert_eq!(rig.load.starts(), 0);
    let writes = writes.lock().unwrap().clone();
    assert!(writes.iter().all(|(_, running)| !running), "{writes:?}");
    never_loaded_without_a_cap(&rig, &writes);
    rig.finish();
}

#[test]
fn a_raise_that_fails_at_the_third_point_stops_the_load_before_the_cap_is_put_back() {
    let rig = BudgetRig::new("budget-curve-raise-fails");
    let refused = FakePlanWrite::Refused("access denied".into());
    rig.plan.script_writes(vec![FakePlanWrite::Taken, FakePlanWrite::Taken, refused]);
    let writes = rig.watch_writes();
    rig.pass(0, on_mains(Some(16_000)));
    rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap();
    drive_curve(&rig, 1, laptop_draw, None);
    let writes = writes.lock().unwrap().clone();
    // The floor, 1500 MHz, the refused 2000 MHz with the load running, and
    // the put-back to no cap with the load stopped already.
    assert_eq!(writes, [(1_000, false), (1_500, true), (2_000, true), (0, false)]);
    let outcome = rig.engine.budget_state().last_calibration.unwrap();
    assert!(!outcome.stored && outcome.text.contains("access denied"), "{}", outcome.text);
    never_loaded_without_a_cap(&rig, &writes);
    rig.finish();
}

#[test]
fn a_put_back_to_the_floor_that_fails_at_a_headroom_end_stops_the_load_first() {
    let rig = BudgetRig::seeded("budget-curve-headroom-fails", &BudgetFile::default(), true);
    rig.engine.set_adapter_rating(Some(330_000)).unwrap();
    rig.engine.set_system_reserve(Some(31_000), WHO).unwrap();
    rig.engine.set_total_draw_limit(Some(240_000), WHO).unwrap();
    let mut script = vec![FakePlanWrite::Taken; 7];
    script.push(FakePlanWrite::Refused("access denied".into()));
    rig.plan.script_writes(script);
    let writes = rig.watch_writes();
    rig.gpu_at(Some(50_000));
    rig.pass(0, on_mains(Some(16_000)));
    rig.engine.start_calibration(CalibrationStep::CpuMinimum, WHO).unwrap();
    drive_curve(&rig, 1, laptop_draw, Some(&|_| 50_000));
    let writes = writes.lock().unwrap().clone();
    let n = writes.len();
    // 4000 MHz with the load running, the refused floor with it running,
    // then the put-back to no cap with the load stopped already.
    assert_eq!(writes[n - 3..], [(4_000, true), (CPU_CAP_FLOOR_MHZ, true), (0, false)], "{writes:?}");
    assert_eq!(writes.iter().filter(|(cap, _)| *cap == 0).count(), 1, "{writes:?}");
    never_loaded_without_a_cap(&rig, &writes);
    rig.finish();
}
