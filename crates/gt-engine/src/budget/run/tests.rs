//! The calibration's state machine, second by second, with readings and a
//! time the test chooses. Nothing here touches anything.

use super::*;

const START: u64 = 1_764_050_000_000;

fn at(second: u64) -> u64 {
    START + second * 1_000
}

fn mains(cpu: u32) -> Reading {
    Reading { on_ac: Some(true), cpu_mw: Some(cpu), ..Reading::default() }
}

fn battery(rate: i32, cpu: u32, gpus: u32) -> Reading {
    Reading {
        on_ac: Some(false),
        battery_rate_mw: Some(rate),
        cpu_mw: Some(cpu),
        gpus_mw: gpus,
        gpu_unread: false,
        busy_permille: Some(1_000),
    }
}

#[test]
fn the_cpu_minimum_reads_five_seconds_uncapped_then_asks_for_the_cap_and_counts_the_last_ten() {
    let mut run = Run::new(CalibrationStep::CpuMinimum, START);
    assert_eq!(run.view().phase, CalibrationPhase::Loaded);
    assert_eq!(run.view().ends_at_unix_s - run.view().started_at_unix_s, 20);
    for second in 0..5 {
        assert_eq!(run.pass(at(second), &mains(150_000 + second as u32 * 1_000)), Step::Go);
    }
    assert_eq!(run.pass(at(5), &mains(151_000)), Step::SetCap);
    run.mark_cap_set();
    for second in 6..20 {
        // Seconds 6 to 9 settle; 10 to 19 count.
        let draw = if second < 10 { 90_000 } else { 26_000 + (second as u32 - 10) * 100 };
        assert_eq!(run.pass(at(second), &mains(draw)), Step::Go);
    }
    assert_eq!(run.counted(), (5, 10));
    let Step::Done(Ok(Measured::CpuMinimum(minimum))) = run.pass(at(20), &mains(1)) else {
        panic!("a result at twenty seconds")
    };
    assert_eq!(minimum.uncapped_mw, 152_000);
    // The median of 26.0 to 26.9 W is the mean of the middle two.
    assert_eq!(minimum.mw, 26_450);
    assert_eq!(minimum.cap_mhz, CPU_CAP_FLOOR_MHZ);
    assert_eq!(minimum.at_unix_s, at(20) / 1_000);
    let text = stored_text(&Measured::CpuMinimum(minimum));
    assert!(text.contains("26.4 W") || text.contains("26.5 W"), "{text}");
    assert!(text.contains("152.0 W") && text.contains("1000 MHz"), "{text}");
}

#[test]
fn a_cap_that_does_nothing_is_a_refusal() {
    let mut run = Run::new(CalibrationStep::CpuMinimum, START);
    for second in 0..20 {
        if run.pass(at(second), &mains(150_000)) == Step::SetCap {
            run.mark_cap_set();
        }
    }
    let Step::Done(Err(why)) = run.pass(at(20), &mains(150_000)) else { panic!("a refusal") };
    assert!(why.contains("did not lower"), "{why}");
}

#[test]
fn readings_before_the_cap_took_do_not_count_as_capped() {
    // The first pass after five seconds comes late, at twelve: the reading
    // of that pass was taken before the cap was set.
    let mut run = Run::new(CalibrationStep::CpuMinimum, START);
    run.pass(at(0), &mains(150_000));
    assert_eq!(run.pass(at(12), &mains(150_000)), Step::SetCap);
    run.mark_cap_set();
    assert_eq!(run.counted(), (1, 0));
}

#[test]
fn the_reserve_leaves_out_fifteen_seconds_of_each_phase_and_asks_for_the_load_at_forty_five() {
    let mut run = Run::new(CalibrationStep::Reserve, START);
    assert_eq!(run.view().phase, CalibrationPhase::Idle);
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
    // Readings only every five seconds: six per phase.
    let mut run = Run::new(CalibrationStep::Reserve, START);
    for second in (0..90).step_by(5) {
        let step = run.pass(at(second), &battery(-40_000, 16_000, 0));
        assert!(matches!(step, Step::Go | Step::StartLoad), "{step:?}");
    }
    let Step::Done(Err(why)) = run.pass(at(90), &battery(-40_000, 16_000, 0)) else { panic!() };
    assert!(why.contains("did not come often enough") && why.contains("6 figure"), "{why}");

    // A discharge that the CPU's draw alone exceeds.
    let mut run = Run::new(CalibrationStep::Reserve, START);
    for second in 0..90 {
        run.pass(at(second), &battery(-17_000, 16_000, 0));
    }
    let Step::Done(Err(why)) = run.pass(at(90), &battery(-17_000, 16_000, 0)) else { panic!() };
    assert!(why.contains("do not add up") && why.contains("1.0 W"), "{why}");
}

#[test]
fn a_gpu_that_cannot_be_read_in_a_counted_second_marks_the_reserve() {
    let mut run = Run::new(CalibrationStep::Reserve, START);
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
    let mut run = Run::new(CalibrationStep::Reserve, START);
    run.pass(at(0), &battery(-40_000, 16_000, 0));
    let plugged = Reading { on_ac: Some(true), ..battery(-40_000, 16_000, 0) };
    let step = run.pass(at(3), &plugged);
    assert_eq!(step, Step::End(EndReason::PowerChanged { on_ac: true }));
    let plugged_in = EndReason::PowerChanged { on_ac: true };
    let text = ended_text(CalibrationStep::Reserve, run.elapsed_s(at(3)), &plugged_in);
    assert!(text.contains("after 3 s") && text.contains("plugged in"), "{text}");

    let mut run = Run::new(CalibrationStep::CpuMinimum, START);
    let pulled = Reading { on_ac: Some(false), ..mains(150_000) };
    assert_eq!(run.pass(at(1), &pulled), Step::End(EndReason::PowerChanged { on_ac: false }));
}

#[test]
fn a_reading_missing_for_ten_seconds_ends_it() {
    let mut run = Run::new(CalibrationStep::CpuMinimum, START);
    run.pass(at(0), &mains(150_000));
    // As though the cap were set already, so that no pass asks for it.
    run.mark_cap_set();
    let none = Reading { on_ac: Some(true), ..Reading::default() };
    for second in 1..10 {
        assert_eq!(run.pass(at(second), &none), Step::Go, "second {second}");
    }
    assert_eq!(run.pass(at(10), &none), Step::End(EndReason::Missing("the CPU package's draw")));

    let mut run = Run::new(CalibrationStep::Reserve, START);
    let no_rate = Reading { battery_rate_mw: None, ..battery(0, 16_000, 0) };
    assert_eq!(run.pass(at(9), &no_rate), Step::Go);
    assert_eq!(run.pass(at(10), &no_rate), Step::End(EndReason::Missing("the battery's rate")));

    // Without any pass, the tick says the same.
    let run = Run::new(CalibrationStep::Reserve, START);
    assert_eq!(run.tick(at(9)), Step::Go);
    assert_eq!(run.tick(at(10)), Step::End(EndReason::Missing("the battery's rate")));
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
    ] {
        let text = ended_text(CalibrationStep::CpuMinimum, 1, &reason);
        assert!(text.ends_with("nothing was stored"), "{text}");
    }
    assert_eq!(
        refused_text(CalibrationStep::CpuMinimum, "the cap did not lower the draw"),
        "the calibration of the CPU minimum stored nothing: the cap did not lower the draw"
    );
}
