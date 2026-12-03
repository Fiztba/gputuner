//! The calibration's state machine, second by second, with readings and a
//! time the test chooses. Nothing here touches anything.

use gt_core::budget::{curve_headroom_mw, curve_rise_mw};

use super::*;

const START: u64 = 1_764_050_000_000;

fn at(second: u64) -> u64 {
    START + second * 1_000
}

fn g0() -> GpuId {
    GpuId::new("g0")
}

/// A reading on mains: the package drawing `cpu`, the one GPU `gpu`.
fn mains_with(cpu: u32, gpu: u32) -> Reading {
    Reading {
        on_ac: Some(true),
        cpu_mw: Some(cpu),
        gpus_mw: gpu,
        busy_permille: Some(1_000),
        gpu_draws: vec![(g0(), Some(gpu))],
        ..Reading::default()
    }
}

fn mains(cpu: u32) -> Reading {
    mains_with(cpu, 20_000)
}

fn battery(rate: i32, cpu: u32, gpus: u32) -> Reading {
    Reading {
        on_ac: Some(false),
        battery_rate_mw: Some(rate),
        cpu_mw: Some(cpu),
        gpus_mw: gpus,
        gpu_unread: false,
        busy_permille: Some(1_000),
        gpu_draws: Vec::new(),
    }
}

/// A curve run beside one GPU whose highest limit is 175 W; `allowance`
/// is the allowance and the total draw limit in use it comes from.
fn curve_run(allowance: Option<(u32, u32)>) -> Run {
    Run::curve(START, vec![(g0(), 175_000)], allowance)
}

/// The experiment's table joined by straight lines, level from 4000 MHz:
/// what the package draws under `cap` with every core busy.
fn laptop(cap: u32) -> u32 {
    const POINTS: [(u32, u32); 5] =
        [(1_000, 26_000), (1_500, 34_000), (2_000, 47_000), (3_000, 87_000), (4_000, 152_000)];
    if cap >= 4_000 {
        return 152_000;
    }
    let upper = POINTS.iter().position(|(mhz, _)| *mhz >= cap).unwrap_or(0).max(1);
    let ((x0, y0), (x1, y1)) = (POINTS[upper - 1], POINTS[upper]);
    y0 + (y1 - y0) * (cap.max(x0) - x0) / (x1 - x0)
}

/// Drives `run` second by second from 0: each second the package draws
/// what `draw` says under the cap in force (for the first two seconds after
/// a cap is set, a settling figure halfway from the cap before), the GPU
/// what `gpu` says. A cap asked for is set at once. Returns the last step,
/// its second, and every cap asked for with its second.
fn drive(run: &mut Run, draw: impl Fn(u32) -> u32, gpu: impl Fn(u64) -> u32) -> (Step, u64, Vec<(u64, u32)>) {
    let mut asked = Vec::new();
    let (mut cap, mut before, mut set_at) = (CPU_CAP_FLOOR_MHZ, CPU_CAP_FLOOR_MHZ, 0u64);
    for second in 0..400 {
        let settling = second > set_at && second <= set_at + 2 && set_at > 0;
        let cpu = if settling { (draw(cap) + draw(before)) / 2 } else { draw(cap) };
        match run.pass(at(second), &mains_with(cpu, gpu(second))) {
            Step::Go => {}
            Step::SetCap(mhz) => {
                asked.push((second, mhz));
                before = cap;
                cap = mhz;
                set_at = second;
                run.mark_cap_set(at(second));
            }
            step => return (step, second, asked),
        }
    }
    panic!("the run never ended")
}

#[test]
fn a_whole_curve_rises_point_by_point_and_ends_where_the_cap_no_longer_binds() {
    let mut run = curve_run(Some((302_200, 330_000)));
    assert_eq!(run.view().phase, CalibrationPhase::Loaded);
    assert!(run.cap_set(), "the cap stands at the floor from the start");
    assert_eq!(run.cap_mhz(), CPU_CAP_FLOOR_MHZ);
    // At most thirty points: 8 s and 29 times 6 s.
    assert_eq!(run.view().ends_at_unix_s - run.view().started_at_unix_s, 182);
    let (step, second, asked) = drive(&mut run, laptop, |_| 20_000);
    // The first point lasts eight seconds, each later one six.
    assert_eq!(asked[0], (8, 1_500));
    assert_eq!(asked[1], (14, 2_000));
    let caps: Vec<u32> = asked.iter().map(|(_, mhz)| *mhz).collect();
    assert_eq!(caps, [1_500, 2_000, 2_500, 3_000, 3_500, 4_000, 4_500, 5_000]);
    // 4500 and 5000 MHz each rose by less than 7.6 W, 5 % of the highest
    // draw so far: the end, at 5000.
    assert_eq!(second, 8 + 8 * 6);
    let Step::Done(Ok(Measured::Curve { curve, minimum, how })) = step else { panic!("{step:?}") };
    let figures: Vec<(u32, u32)> = curve.iter().map(|point| (point.cap_mhz, point.mw)).collect();
    assert_eq!(
        figures,
        [
            (1_000, 26_000),
            (1_500, 34_000),
            (2_000, 47_000),
            (2_500, 67_000),
            (3_000, 87_000),
            (3_500, 119_500),
            (4_000, 152_000),
            (4_500, 152_000),
            (5_000, 152_000)
        ],
        "the settling seconds after each raise do not count"
    );
    assert_eq!((minimum.mw, minimum.uncapped_mw, minimum.cap_mhz), (26_000, 152_000, CPU_CAP_FLOOR_MHZ));
    assert!(how.contains("no longer binds"), "{how}");
    assert!(how.contains("less than 7.6 W (5 % of 152.0 W, the highest draw measured so far)"), "{how}");
    assert!(!run.floor_first());
    let text = stored_text(&Measured::Curve { curve, minimum, how });
    assert!(text.contains("9 points") && text.contains("26.0 W at 1000 MHz"), "{text}");
    assert!(text.contains("152.0 W at 5000 MHz") && text.contains("CPU minimum is 26.0 W"), "{text}");
}

#[test]
fn a_point_counts_only_the_readings_after_its_cap_was_really_set() {
    let mut run = curve_run(None);
    for second in 0..=8 {
        let step = run.pass(at(second), &mains(26_000));
        if second == 8 {
            assert_eq!(step, Step::SetCap(1_500));
        }
    }
    // The write takes a while: until it is marked set, nothing counts and
    // the point does not end.
    for second in 9..30 {
        assert_eq!(run.pass(at(second), &mains(99_000)), Step::Go, "second {second}");
    }
    run.mark_cap_set(at(30));
    for second in 31..36 {
        assert_eq!(run.pass(at(second), &mains(34_000)), Step::Go);
    }
    assert_eq!(run.pass(at(36), &mains(34_000)), Step::SetCap(2_000));
    assert_eq!(run.points()[1], CurvePoint { cap_mhz: 1_500, mw: 34_000 });
}

#[test]
fn near_the_allowance_the_curve_ends_at_the_point_before_with_the_floor_first() {
    // A limit of 230 W less a reserve of 30 W: an allowance of 200 W and a
    // headroom of two bands of 5.8 W. The GPU at 40 W: the pair reaches
    // 192 W at 4000 MHz (152 + 40), within 11.6 W of it.
    assert_eq!(curve_headroom_mw(230_000), 11_600);
    let mut run = curve_run(Some((200_000, 230_000)));
    let (step, second, asked) = drive(&mut run, laptop, |_| 40_000);
    assert_eq!(asked.last(), Some(&(38, 4_000)));
    // The first two readings at 4000 MHz are settling ones (136 + 40 = 176
    // W); the third, at full draw, is the end.
    assert_eq!(second, 41);
    let Step::Done(Ok(Measured::Curve { curve, how, .. })) = step else { panic!("{step:?}") };
    assert_eq!(curve.last().map(|point| point.cap_mhz), Some(3_500), "the point before");
    assert!(how.contains("192.0 W") && how.contains("within 11.6 W"), "{how}");
    assert!(run.floor_first(), "the cap goes back to the floor before the load stops");
}

#[test]
fn after_thirty_points_it_ends() {
    // A draw that rises a tenth a point and never stops binding: each rise
    // is more than 5 % of the highest draw so far, however high it gets.
    let mut run = curve_run(None);
    let rising = |cap: u32| (0..(cap - 1_000) / 500).fold(26_000u32, |mw, _| mw + mw / 10);
    let (step, _, asked) = drive(&mut run, rising, |_| 20_000);
    assert_eq!(asked.len(), CURVE_MOST_POINTS - 1);
    let Step::Done(Ok(Measured::Curve { curve, how, .. })) = step else { panic!("{step:?}") };
    assert_eq!(curve.len(), CURVE_MOST_POINTS);
    assert_eq!(curve.last().unwrap().cap_mhz, 1_000 + 29 * 500);
    assert!(how.contains("thirty points"), "{how}");
}

#[test]
fn a_gpu_that_wakes_up_ends_it_at_once_with_the_floor_first() {
    let mut run = curve_run(Some((302_200, 330_000)));
    // 175 W / 3 is 58.3 W: 58 W is still idle, 59 W is not.
    let (step, second, _) = drive(&mut run, laptop, |second| if second < 20 { 58_000 } else { 59_000 });
    assert_eq!(second, 20);
    let Step::End(EndReason::GpuWoke(what)) = &step else { panic!("{step:?}") };
    assert!(what.contains("GPU g0 drew 59.0 W") && what.contains("58.3 W") && what.contains("175.0 W"), "{what}");
    assert!(run.floor_first());
    let text = ended_text(CalibrationStep::CpuMinimum, 20, &EndReason::GpuWoke(what.clone()));
    assert!(text.contains("back to its floor") && text.contains("Close what uses the GPU"), "{text}");
}

#[test]
fn a_curve_too_short_or_that_falls_is_refused() {
    // The allowance is near from the second point on: one point only. At a
    // limit of 100 W the headroom is 5 W.
    let near = 26_000 + 20_000 + curve_headroom_mw(100_000) + 5_000;
    let mut run = curve_run(Some((near, 100_000)));
    let (step, _, _) = drive(&mut run, laptop, |_| 20_000);
    let Step::Done(Err(why)) = step else { panic!("{step:?}") };
    assert!(why.contains("1 point") && why.contains("at least three"), "{why}");

    // A draw that falls by more than a rise (5 % of the curve's highest
    // draw of 60 W: 3 W) from one point to the next.
    let mut run = curve_run(None);
    let fall = |cap: u32| match cap {
        1_000 => 30_000,
        1_500 => 60_000,
        2_000 => 60_000 - curve_rise_mw(60_000) - 1_000,
        _ => 52_000,
    };
    let (step, _, _) = drive(&mut run, fall, |_| 20_000);
    let Step::Done(Err(why)) = step else { panic!("{step:?}") };
    assert!(why.contains("fell from 60.0 W at 1500 MHz") && why.contains("does not hold together"), "{why}");
    assert!(why.contains("by more than 3.0 W (5 % of 60.0 W, the curve's highest draw)"), "{why}");

    // A curve whose first point is its highest: the cap did nothing.
    let mut run = curve_run(None);
    let (step, _, _) = drive(&mut run, |_| 150_000, |_| 20_000);
    let Step::Done(Err(why)) = step else { panic!("{step:?}") };
    assert!(why.contains("did not lower"), "{why}");
}

#[test]
fn a_weak_load_on_the_curve_is_a_refusal() {
    let mut run = curve_run(None);
    let mut step = Step::Go;
    let mut cap = CPU_CAP_FLOOR_MHZ;
    for second in 0..400 {
        let reading = Reading { busy_permille: Some(500), ..mains(laptop(cap)) };
        step = run.pass(at(second), &reading);
        if let Step::SetCap(mhz) = step {
            cap = mhz;
            run.mark_cap_set(at(second));
        } else if step != Step::Go {
            break;
        }
    }
    let Step::Done(Err(why)) = step else { panic!("{step:?}") };
    assert!(why.contains("reached only 50 %"), "{why}");
}

#[test]
fn the_reserve_leaves_out_fifteen_seconds_of_each_phase_and_asks_for_the_load_at_forty_five() {
    let mut run = Run::reserve(START);
    assert_eq!(run.view().phase, CalibrationPhase::Idle);
    assert!(!run.cap_set());
    assert_eq!(run.view().ends_at_unix_s - run.view().started_at_unix_s, 90);
    for second in 0..45 {
        // The battery's first readings lag: wild figures, left out.
        let rate = if second < 15 { -500_000 } else { -44_000 };
        assert_eq!(run.pass(at(second), &battery(rate, 16_000, 4_000)), Step::Go);
    }
    assert_eq!(run.counted(), (30, 0));
    assert_eq!(run.pass(at(45), &battery(-44_000, 16_000, 4_000)), Step::StartLoad);
    assert_eq!(run.view().phase, CalibrationPhase::Loaded);
    for second in 46..90 {
        let rate = if second < 60 { -500_000 } else { -190_000 };
        assert_eq!(run.pass(at(second), &battery(rate, 150_000, 9_000)), Step::Go);
    }
    assert_eq!(run.counted(), (30, 30));
    let Step::Done(Ok(Measured::Reserve(reserve))) = run.pass(at(90), &battery(-1, 1, 0)) else {
        panic!("a result at ninety seconds")
    };
    // Idle: 44 - 16 - 4 = 24 W; loaded: 190 - 150 - 9 = 31 W; the higher.
    let figures = (reserve.idle_mw, reserve.loaded_mw, reserve.mw);
    assert_eq!(figures, (Some(24_000), Some(31_000), 31_000));
    assert_eq!(reserve.origin, ReserveOrigin::Measured);
    assert!(!reserve.gpu_uncounted);
    assert_eq!(
        stored_text(&Measured::Reserve(reserve)),
        "the system reserve is 31.0 W: 24.0 W with the machine idle and 31.0 W with every core \
         busy, and the higher of the two is stored"
    );
}

#[test]
fn too_few_figures_and_a_reserve_out_of_bounds_are_refusals() {
    // Readings only every five seconds: six per phase. (The service looks
    // at the run in between, several times a second.)
    let mut run = Run::reserve(START);
    for second in 0..90 {
        if second % 5 != 0 {
            assert_eq!(run.tick(at(second)), Step::Go);
            continue;
        }
        let step = run.pass(at(second), &battery(-40_000, 16_000, 0));
        assert!(matches!(step, Step::Go | Step::StartLoad), "{step:?}");
    }
    let Step::Done(Err(why)) = run.pass(at(90), &battery(-40_000, 16_000, 0)) else { panic!() };
    assert!(why.contains("did not come often enough") && why.contains("6 figure"), "{why}");

    // A discharge that the CPU's draw alone exceeds.
    let mut run = Run::reserve(START);
    for second in 0..90 {
        run.pass(at(second), &battery(-17_000, 16_000, 0));
    }
    let Step::Done(Err(why)) = run.pass(at(90), &battery(-17_000, 16_000, 0)) else { panic!() };
    assert!(why.contains("do not add up") && why.contains("1.0 W"), "{why}");
}

#[test]
fn a_gpu_that_cannot_be_read_in_a_counted_second_marks_the_reserve() {
    let mut run = Run::reserve(START);
    for second in 0..90 {
        let mut reading = battery(-44_000, 16_000, 0);
        reading.gpu_unread = second == 70;
        run.pass(at(second), &reading);
    }
    let Step::Done(Ok(Measured::Reserve(reserve))) = run.pass(at(90), &battery(-1, 1, 0)) else {
        panic!()
    };
    assert!(reserve.gpu_uncounted);
    assert!(stored_text(&Measured::Reserve(reserve)).contains("on the high side"));
}

#[test]
fn a_change_of_the_power_state_ends_it() {
    let mut run = Run::reserve(START);
    run.pass(at(0), &battery(-40_000, 16_000, 0));
    let plugged = Reading { on_ac: Some(true), ..battery(-40_000, 16_000, 0) };
    let step = run.pass(at(3), &plugged);
    assert_eq!(step, Step::End(EndReason::PowerChanged { on_ac: true }));
    let plugged_in = EndReason::PowerChanged { on_ac: true };
    let text = ended_text(CalibrationStep::Reserve, run.elapsed_s(at(3)), &plugged_in);
    assert!(text.contains("after 3 s") && text.contains("plugged in"), "{text}");

    let mut run = curve_run(None);
    let pulled = Reading { on_ac: Some(false), ..mains(150_000) };
    assert_eq!(run.pass(at(1), &pulled), Step::End(EndReason::PowerChanged { on_ac: false }));
}

#[test]
fn a_reading_missing_for_ten_seconds_ends_it() {
    let mut run = curve_run(None);
    run.pass(at(0), &mains(26_000));
    let none = Reading { cpu_mw: None, ..mains(0) };
    for second in 1..10 {
        assert_eq!(run.pass(at(second), &none), Step::Go, "second {second}");
    }
    assert_eq!(run.pass(at(10), &none), Step::End(EndReason::Missing("the CPU package's draw")));

    // The GPU's draw is needed too, beside the curve.
    let mut run = curve_run(None);
    let blind = Reading { gpu_draws: vec![(g0(), None)], ..mains(26_000) };
    for second in 0..10 {
        let step = run.pass(at(second), &blind);
        assert!(matches!(step, Step::Go | Step::SetCap(_)), "second {second}: {step:?}");
    }
    assert_eq!(run.pass(at(10), &blind), Step::End(EndReason::Missing("the draw of a GPU")));

    let mut run = Run::reserve(START);
    let no_rate = Reading { battery_rate_mw: None, ..battery(0, 16_000, 0) };
    for second in 0..10 {
        assert_eq!(run.pass(at(second), &no_rate), Step::Go, "second {second}");
    }
    assert_eq!(run.pass(at(10), &no_rate), Step::End(EndReason::Missing("the battery's rate")));

    // Without any pass, the looks (several a second in the service) say
    // the same.
    let mut run = Run::reserve(START);
    for second in 0..10 {
        assert_eq!(run.tick(at(second)), Step::Go, "second {second}");
    }
    assert_eq!(run.tick(at(10)), Step::End(EndReason::Missing("the battery's rate")));
}

#[test]
fn a_run_ends_as_failed_at_its_limit_whatever_its_steps_think() {
    // A curve whose next cap is never reported set: its point never begins,
    // and its steps would wait for ever with every core busy.
    let mut run = curve_run(None);
    assert_eq!(run.limit_s(), u64::from(run.seconds()) + u64::from(RUN_SPARE_SECONDS));
    assert_eq!(run.limit_s(), 242);
    let mut last = Step::Go;
    let mut ended_at = None;
    for second in 0..400 {
        last = run.pass(at(second), &mains(laptop(CPU_CAP_FLOOR_MHZ)));
        if matches!(last, Step::End(_) | Step::Done(_)) {
            ended_at = Some(second);
            break;
        }
    }
    assert_eq!(ended_at, Some(242), "{last:?}");
    assert_eq!(last, Step::End(EndReason::OverTime { limit_s: 242 }));
    let text = ended_text(CalibrationStep::CpuMinimum, 242, &EndReason::OverTime { limit_s: 242 });
    assert!(text.contains("ended after 242 s because it reached its limit of 242 s"), "{text}");
    assert!(text.ends_with("ended as failed; nothing was stored"), "{text}");
    // The tick says the same without a pass, the run looked at to the
    // second before; the reserve's limit is 150 s.
    let mut run = curve_run(None);
    for second in 0..242 {
        let step = run.pass(at(second), &mains(laptop(CPU_CAP_FLOOR_MHZ)));
        assert!(matches!(step, Step::Go | Step::SetCap(_)), "{second}: {step:?}");
    }
    assert_eq!(run.tick(at(242)), Step::End(EndReason::OverTime { limit_s: 242 }));
    assert_eq!(Run::reserve(START).limit_s(), 150);
}

#[test]
fn lengths_are_taken_from_the_clock_given_and_unix_times_from_the_start() {
    // The clock that never goes back starts near zero (the process's
    // start); the wall clock said `START` when the run began.
    let steady = |second: u64| 5_000 + second * 1_000;
    let mut run = Run::reserve(steady(0)).begun_at_unix(START);
    let view = run.view();
    assert_eq!((view.started_at_unix_s, view.ends_at_unix_s), (START / 1_000, START / 1_000 + 90));
    assert_eq!(run.left_s(steady(30)), 60);
    for second in 0..90 {
        let rate = if second < 45 { -44_000 } else { -190_000 };
        let cpu = if second < 45 { 16_000 } else { 150_000 };
        let step = run.pass(steady(second), &battery(rate, cpu, 4_000));
        assert!(matches!(step, Step::Go | Step::StartLoad), "{second}: {step:?}");
    }
    let Step::Done(Ok(Measured::Reserve(reserve))) = run.pass(steady(90), &battery(-1, 1, 0)) else {
        panic!("a result at ninety seconds of the clock given")
    };
    // Stored at the Unix start plus the run's length.
    assert_eq!(reserve.at_unix_s, START / 1_000 + 90);
    assert_eq!(run.elapsed_s(steady(90)), 90);
}

#[test]
fn a_curve_with_a_draw_the_file_would_refuse_is_not_stored() {
    // A meter's glitch at the third point: a draw far above any package.
    let mut run = curve_run(None);
    let glitch = |cap: u32| if cap == 2_000 { 3_000_000 } else { laptop(cap) };
    let (step, _, _) = drive(&mut run, glitch, |_| 20_000);
    let Step::Done(Err(why)) = step else { panic!("{step:?}") };
    assert!(why.contains("the curve holds a draw of") && why.contains("cannot be right"), "{why}");
}

#[test]
fn every_end_has_its_sentence() {
    let cancelled = ended_text(CalibrationStep::Reserve, 20, &EndReason::Cancelled);
    assert_eq!(
        cancelled,
        "the calibration of the system reserve was cancelled after 20 s; nothing was stored"
    );
    let stopped = ended_text(
        CalibrationStep::CpuMinimum,
        7,
        &EndReason::Stopped("for a stop of the service".to_owned()),
    );
    assert_eq!(
        stopped,
        "the calibration of the CPU minimum ended after 7 s for a stop of the service; nothing \
         was stored"
    );
    for reason in [
        EndReason::CapGone,
        EndReason::CapSetByHand,
        EndReason::LoadFailed("no".to_owned()),
        EndReason::CapFailed("no".to_owned()),
        EndReason::Missing("the power state"),
        EndReason::GpuWoke("GPU g0 drew 80.0 W".to_owned()),
    ] {
        let text = ended_text(CalibrationStep::CpuMinimum, 1, &reason);
        assert!(text.ends_with("nothing was stored"), "{text}");
    }
    assert_eq!(
        refused_text(CalibrationStep::CpuMinimum, "the cap did not lower the draw"),
        "the calibration of the CPU minimum stored nothing: the cap did not lower the draw"
    );
}

/// A curve run driven a pass a second to `last`, the laptop's draw under the
/// cap it holds, each cap asked for set at once.
fn curve_to(last: u64) -> Run {
    let mut run = curve_run(None);
    for second in 0..=last {
        if let Step::SetCap(_) = run.pass(at(second), &mains(laptop(run.cap_mhz()))) {
            run.mark_cap_set(at(second));
        }
    }
    run
}

#[test]
fn a_gap_the_run_cannot_explain_ends_it_and_counts_nothing_after_it() {
    // The lid closes at 10 s, two seconds into the second point (1500 MHz,
    // set at 8 s), and opens at 15 s: the first pass after the wake carries
    // a draw the meter averaged over the sleep.
    let mut run = curve_to(10);
    assert_eq!(run.points().len(), 1);
    let step = run.pass(at(15), &mains(9_000));
    assert_eq!(run.points().len(), 1, "nothing measured after the gap is counted: {step:?}");
    assert_eq!(step, Step::End(EndReason::Unwatched { gap_s: 5 }));
    let text = ended_text(CalibrationStep::CpuMinimum, 15, &EndReason::Unwatched { gap_s: 5 });
    assert_eq!(
        text,
        "the calibration of the CPU minimum ended after 15 s because no reading came for 5 s (the \
         machine may have slept, or the service was held up), so nothing it measured is used; \
         nothing was stored. Start it again"
    );
    // A look without a pass ends it the same way.
    let mut run = curve_to(10);
    assert_eq!(run.tick(at(14)), Step::End(EndReason::Unwatched { gap_s: 4 }));
    // Three seconds is still one measurement; looks keep it watched.
    let mut run = curve_to(10);
    assert_eq!(run.tick(at(13)), Step::Go);
    assert_eq!(run.tick(at(16)), Step::Go);
    assert!(matches!(run.pass(at(17), &mains(34_000)), Step::Go | Step::SetCap(_)));
}

#[test]
fn a_point_is_never_completed_from_fewer_readings_than_its_window_holds() {
    // The second point's cap is set at 8 s; its readings come at 9 to 12,
    // none at 13 and 14 (the meter missed them), so at 14 s, when its six
    // seconds are up, its last three seconds hold one reading only.
    let mut run = curve_to(12);
    let none = Reading { cpu_mw: None, ..mains(0) };
    assert_eq!(run.pass(at(13), &none), Step::Go);
    assert_eq!(run.pass(at(14), &none), Step::Go, "one reading is not a point");
    assert_eq!(run.points().len(), 1);
    // Three readings in its window: the point is complete.
    assert_eq!(run.pass(at(15), &mains(33_000)), Step::Go);
    assert_eq!(run.pass(at(16), &mains(34_000)), Step::Go);
    assert_eq!(run.pass(at(17), &mains(35_000)), Step::SetCap(2_000));
    assert_eq!(run.points()[1], CurvePoint { cap_mhz: 1_500, mw: 34_000 });
}

#[test]
fn the_reserve_ends_at_a_gap_too() {
    // Its figures are a median over a phase: one taken after a sleep (a
    // battery reports its rate late) would sit among those from before.
    let mut run = Run::reserve(START);
    for second in 0..=30 {
        assert_eq!(run.pass(at(second), &battery(-44_000, 16_000, 4_000)), Step::Go);
    }
    let step = run.pass(at(38), &battery(-20_000, 16_000, 4_000));
    assert_eq!(step, Step::End(EndReason::Unwatched { gap_s: 8 }));
    assert_eq!(run.counted(), (16, 0), "the figure after the gap is not counted");
}

#[test]
fn the_pinned_numbers_of_a_run_left_alone() {
    // A point's window of three seconds holds three readings at one a
    // second; a gap is more than that window.
    assert_eq!(CURVE_MIN_READINGS, 3);
    assert_eq!(UNWATCHED_MS, 3_000);
    assert_eq!(LOAD_SPARE_SECONDS, 10);
    // Below the ten seconds a missing reading is borne, so a sleep is
    // named for what it is before it reads as a reading that went missing.
    assert!(UNWATCHED_MS < MISSING_FOR_MS);
}

#[test]
fn the_load_is_told_its_own_end_beyond_the_runs_limit() {
    // The curve's load starts with the run: 242 s and 10.
    let run = curve_run(None);
    assert_eq!(run.load_limit_ms(START), 252_000);
    // The reserve's starts after its idle phase: what is left of 160 s.
    let mut run = Run::reserve(START);
    assert_eq!(run.load_limit_ms(at(45)), 115_000);
    run.mark_load_started(at(45));
    // Never less than the run's own limit: the run ends at its limit at
    // the first look after it, before the load's own end.
    // (A cap that is never reported set keeps it going to its limit.)
    let mut run = curve_to(10);
    for second in 11..242 {
        let step = run.pass(at(second), &mains(laptop(run.cap_mhz())));
        assert!(matches!(step, Step::Go | Step::SetCap(_)), "{second}: {step:?}");
    }
    assert_eq!(run.tick(at(242)), Step::End(EndReason::OverTime { limit_s: 242 }));
}

#[test]
fn a_load_that_stopped_by_itself_ends_the_run_with_its_own_sentence_only() {
    // Two points, then nothing looks at the run until after its load's end:
    // the next pass ends it, and its reading counts for nothing.
    let mut run = curve_to(20);
    let points = run.points().to_vec();
    let step = run.pass(at(260), &mains(47_000));
    assert_eq!(step, Step::End(EndReason::LoadStopped { after_s: 252 }), "not the gap's");
    assert_eq!(run.points(), points.as_slice());
    // A look says the same.
    let mut run = curve_to(20);
    assert_eq!(run.tick(at(252)), Step::End(EndReason::LoadStopped { after_s: 252 }));
    // Short of the load's end, the same stall is the gap's.
    let mut run = curve_to(20);
    assert_eq!(run.tick(at(251)), Step::End(EndReason::Unwatched { gap_s: 231 }));
    // The reserve's load ran from 45 s: 115 s.
    let mut run = Run::reserve(START);
    for second in 0..=45 {
        if run.pass(at(second), &battery(-44_000, 16_000, 4_000)) == Step::StartLoad {
            run.mark_load_started(at(second));
        }
    }
    assert_eq!(run.tick(at(160)), Step::End(EndReason::LoadStopped { after_s: 115 }));
    // Without a load started, the reserve's idle phase has none to stop.
    let mut run = Run::reserve(START);
    run.pass(at(0), &battery(-44_000, 16_000, 4_000));
    assert_eq!(run.tick(at(160)), Step::End(EndReason::Unwatched { gap_s: 160 }));
    let text = ended_text(CalibrationStep::CpuMinimum, 260, &EndReason::LoadStopped { after_s: 252 });
    assert_eq!(
        text,
        "the calibration of the CPU minimum ended after 260 s because its load stopped by itself \
         after 252 s, at its own limit, because the run was not being watched (the service's \
         checks of it did not come in time); nothing was stored. Start it again"
    );
}

#[test]
fn the_runs_view_names_the_cap_under_way_and_the_newest_point() {
    let mut run = curve_run(Some((302_200, 330_000)));
    let view = run.view();
    assert_eq!((view.cap_mhz, view.last_point), (Some(CPU_CAP_FLOOR_MHZ), None));
    for second in 0..=8 {
        if let Step::SetCap(_) = run.pass(at(second), &mains_with(26_000, 20_000)) {
            run.mark_cap_set(at(second));
        }
    }
    let view = run.view();
    assert_eq!(view.cap_mhz, Some(1_500), "the cap the second point is measured at");
    assert_eq!(view.last_point, Some(CurvePoint { cap_mhz: 1_000, mw: 26_000 }));
    // The reserve has neither.
    let view = Run::reserve(START).view();
    assert_eq!((view.cap_mhz, view.last_point), (None, None));
}
