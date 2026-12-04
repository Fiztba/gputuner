//! The calibration's state machine, second by second, with readings and a
//! time the test chooses. Nothing here touches anything. Only the reserve's
//! calibration is left (P54-R2).

use super::*;

const START: u64 = 1_764_050_000_000;

fn at(second: u64) -> u64 {
    START + second * 1_000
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

/// A reserve run driven a pass a second to `last`, idle then loaded, the
/// load marked started when it is asked for.
fn reserve_to(last: u64) -> Run {
    let mut run = Run::reserve(START);
    for second in 0..=last {
        let (rate, cpu) = if second < 45 { (-44_000, 16_000) } else { (-190_000, 150_000) };
        if run.pass(at(second), &battery(rate, cpu, 4_000)) == Step::StartLoad {
            run.mark_load_started(at(second));
        }
    }
    run
}

#[test]
fn the_reserve_leaves_out_fifteen_seconds_of_each_phase_and_asks_for_the_load_at_forty_five() {
    let mut run = Run::reserve(START);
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
    assert!(run.load_checked());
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
fn a_weak_load_on_the_reserve_is_a_refusal() {
    let mut run = Run::reserve(START);
    for second in 0..90 {
        let reading = Reading { busy_permille: Some(500), ..battery(-44_000, 16_000, 4_000) };
        run.pass(at(second), &reading);
    }
    let Step::Done(Err(why)) = run.pass(at(90), &battery(-1, 1, 0)) else { panic!() };
    assert!(why.contains("reached only 50 %"), "{why}");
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
fn the_adapter_plugged_in_ends_it() {
    let mut run = Run::reserve(START);
    run.pass(at(0), &battery(-40_000, 16_000, 0));
    let plugged = Reading { on_ac: Some(true), ..battery(-40_000, 16_000, 0) };
    let step = run.pass(at(3), &plugged);
    assert_eq!(step, Step::End(EndReason::PowerChanged { on_ac: true }));
    let plugged_in = EndReason::PowerChanged { on_ac: true };
    let text = ended_text(CalibrationStep::Reserve, run.elapsed_s(at(3)), &plugged_in);
    assert!(text.contains("after 3 s") && text.contains("plugged in"), "{text}");
}

#[test]
fn a_reading_missing_for_ten_seconds_ends_it() {
    let mut run = Run::reserve(START);
    let no_rate = Reading { battery_rate_mw: None, ..battery(0, 16_000, 0) };
    for second in 0..10 {
        assert_eq!(run.pass(at(second), &no_rate), Step::Go, "second {second}");
    }
    assert_eq!(run.pass(at(10), &no_rate), Step::End(EndReason::Missing("the battery's rate")));

    let mut run = Run::reserve(START);
    run.pass(at(0), &battery(-40_000, 16_000, 0));
    let no_cpu = Reading { cpu_mw: None, ..battery(-40_000, 0, 0) };
    for second in 1..10 {
        assert_eq!(run.pass(at(second), &no_cpu), Step::Go, "second {second}");
    }
    assert_eq!(run.pass(at(10), &no_cpu), Step::End(EndReason::Missing("the CPU package's draw")));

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
    // A caller that never acts on the result: the run still ends at its
    // limit of 90 s and 60.
    let mut run = Run::reserve(START);
    assert_eq!(run.limit_s(), u64::from(run.seconds()) + u64::from(RUN_SPARE_SECONDS));
    assert_eq!(run.limit_s(), 150);
    let mut last = Step::Go;
    let mut ended_at = None;
    for second in 0..400 {
        last = run.pass(at(second), &battery(-44_000, 16_000, 4_000));
        if matches!(last, Step::End(_)) {
            ended_at = Some(second);
            break;
        }
    }
    assert_eq!(ended_at, Some(150), "{last:?}");
    assert_eq!(last, Step::End(EndReason::OverTime { limit_s: 150 }));
    let text = ended_text(CalibrationStep::Reserve, 150, &EndReason::OverTime { limit_s: 150 });
    assert!(text.contains("ended after 150 s because it reached its limit of 150 s"), "{text}");
    assert!(text.ends_with("ended as failed; nothing was stored"), "{text}");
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
fn every_end_has_its_sentence() {
    let cancelled = ended_text(CalibrationStep::Reserve, 20, &EndReason::Cancelled);
    assert_eq!(
        cancelled,
        "the calibration of the system reserve was cancelled after 20 s; nothing was stored"
    );
    let stopped = ended_text(
        CalibrationStep::Reserve,
        7,
        &EndReason::Stopped("for a stop of the service".to_owned()),
    );
    assert_eq!(
        stopped,
        "the calibration of the system reserve ended after 7 s for a stop of the service; \
         nothing was stored"
    );
    for reason in [
        EndReason::LoadFailed("no".to_owned()),
        EndReason::Missing("the power state"),
        EndReason::PowerChanged { on_ac: false },
    ] {
        let text = ended_text(CalibrationStep::Reserve, 1, &reason);
        assert!(text.contains("nothing was stored"), "{text}");
    }
    assert_eq!(
        refused_text(CalibrationStep::Reserve, "the figures do not add up"),
        "the calibration of the system reserve stored nothing: the figures do not add up"
    );
}

#[test]
fn a_gap_the_run_cannot_explain_ends_it_and_counts_nothing_after_it() {
    let mut run = reserve_to(30);
    let counted = run.counted();
    let step = run.pass(at(35), &battery(-9_000, 1_000, 0));
    assert_eq!(step, Step::End(EndReason::Unwatched { gap_s: 5 }));
    assert_eq!(run.counted(), counted, "nothing measured after the gap is counted");
    let text = ended_text(CalibrationStep::Reserve, 35, &EndReason::Unwatched { gap_s: 5 });
    assert_eq!(
        text,
        "the calibration of the system reserve ended after 35 s because no reading came for 5 s \
         (the machine may have slept, or the service was held up), so nothing it measured is \
         used; nothing was stored. Start it again"
    );
    // A look without a pass ends it the same way.
    let mut run = reserve_to(30);
    assert_eq!(run.tick(at(34)), Step::End(EndReason::Unwatched { gap_s: 4 }));
    // Three seconds is still one measurement; looks keep it watched.
    let mut run = reserve_to(30);
    assert_eq!(run.tick(at(33)), Step::Go);
    assert_eq!(run.tick(at(36)), Step::Go);
    assert_eq!(run.pass(at(37), &battery(-44_000, 16_000, 4_000)), Step::Go);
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
    assert_eq!(UNWATCHED_MS, 3_000);
    assert_eq!(LOAD_SPARE_SECONDS, 10);
    // Below the ten seconds a missing reading is borne, so a sleep is
    // named for what it is before it reads as a reading that went missing.
    assert!(UNWATCHED_MS < MISSING_FOR_MS);
}

#[test]
fn the_load_is_told_its_own_end_beyond_the_runs_limit() {
    // The reserve's load starts after its idle phase: what is left of 160 s.
    let run = Run::reserve(START);
    assert_eq!(run.load_limit_ms(at(45)), 115_000);
}

#[test]
fn a_load_that_stopped_by_itself_ends_the_run_with_its_own_sentence_only() {
    // The load ran from 45 s; nothing looked at the run until its end.
    let mut run = reserve_to(50);
    let counted = run.counted();
    assert_eq!(run.tick(at(160)), Step::End(EndReason::LoadStopped { after_s: 115 }));
    assert_eq!(run.counted(), counted);
    let mut run = reserve_to(50);
    let step = run.pass(at(170), &battery(-190_000, 150_000, 4_000));
    assert_eq!(step, Step::End(EndReason::LoadStopped { after_s: 115 }), "not the gap's");
    // Short of the load's end, the same stall is the gap's.
    let mut run = reserve_to(50);
    assert_eq!(run.tick(at(159)), Step::End(EndReason::Unwatched { gap_s: 109 }));
    // Without a load started, the idle phase has none to stop.
    let mut run = Run::reserve(START);
    run.pass(at(0), &battery(-44_000, 16_000, 4_000));
    assert_eq!(run.tick(at(160)), Step::End(EndReason::Unwatched { gap_s: 160 }));
    let text = ended_text(CalibrationStep::Reserve, 160, &EndReason::LoadStopped { after_s: 115 });
    assert_eq!(
        text,
        "the calibration of the system reserve ended after 160 s because its load stopped by \
         itself after 115 s, at its own limit, because the run was not being watched (the \
         service's checks of it did not come in time); nothing was stored. Start it again"
    );
}
