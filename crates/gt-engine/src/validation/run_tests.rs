//! What a test comes to, from its samples, its reports and its end.

use gt_core::validation::LoadEnd;
use gt_core::LimiterReason;

use super::*;

const VOLTS: [u32; 3] = [740_000, 850_000, 940_000];

fn subject(values: Option<TuningValues>) -> Subject {
    Subject {
        gpu: GpuId::new("g0"),
        kind: TestKind::Stability,
        values,
        applied_at_unix_s: values.map(|_| 100),
        profile: None,
        raised_power_limit_mw: None,
        driver_version: Some("621.47".into()),
        vbios_version: Some("95.03".into()),
        load_version: "0.1.0".into(),
        search_step: None,
    }
}

fn at(seconds: u64) -> Moment {
    Moment { awake_ms: 5_000_000 + seconds * 1000, slept_ms: 70_000 }
}

fn sample(use_percent: Option<u32>, uv: u32) -> TelemetrySample {
    TelemetrySample {
        gpu_util_percent: use_percent,
        core_voltage_uv: Some(uv),
        power_mw: Some(150_000),
        core_temp_mc: Some(80_000),
        hotspot_temp_mc: Some(95_000),
        ..TelemetrySample::empty(0)
    }
}

/// A run of `seconds` whose GPU was busy in three samples of four.
fn run_of(seconds: u64) -> Run {
    let mut run = Run::new(7, subject(None), 100, at(0));
    for second in 0..seconds {
        let busy = second % 4 != 3;
        run.sample(&sample(Some(if busy { 100 } else { 10 }), VOLTS[second as usize % 3]), at(second));
        run.report("heavy".into(), second * 10, Some(12 << 30), at(second));
    }
    run
}

fn load(end: LoadEnd) -> End {
    End::Load { end, every_kind_checked: true, detail: None }
}

fn came_to(run: &Run, end: &End, seconds: u64) -> (TestOutcome, String) {
    let result = run.result(end, at(seconds), 900);
    (result.outcome, result.detail)
}

#[test]
fn a_whole_run_with_a_busy_gpu_and_right_answers_is_passed() {
    let run = run_of(600);
    let result = run.result(&load(LoadEnd::Clean), at(600), 900);
    assert_eq!(result.outcome, TestOutcome::Passed);
    assert_eq!(result.detail, "every answer was right for 10 min");
    assert_eq!((result.at_unix_s, result.driver_version.as_deref()), (900, Some("621.47")));
    let figures = &result.figures;
    assert_eq!((figures.lasted_s, figures.checks, figures.memory_bytes), (600, 5_990, Some(12 << 30)));
    assert_eq!((figures.voltage_min_uv, figures.voltage_max_uv), (Some(740_000), Some(940_000)));
    assert_eq!((figures.power_avg_mw, figures.power_peak_mw), (Some(150_000), Some(150_000)));
    assert_eq!((figures.core_temp_peak_mc, figures.hotspot_temp_peak_mc), (Some(80_000), Some(95_000)));
    // The client's count starts a moment after the service's.
    assert_eq!(came_to(&run, &load(LoadEnd::Clean), 598).0, TestOutcome::Passed);
}

#[test]
fn a_clean_load_that_shows_too_little_is_not_a_pass() {
    use TestOutcome::NotFinished;
    // Too short, whatever the client says.
    let short = came_to(&run_of(300), &load(LoadEnd::Clean), 300);
    assert_eq!(short, (NotFinished, "the load ended after 5 min, before its 10 min were up".into()));
    // Not every kind of work.
    let some = End::Load { end: LoadEnd::Clean, every_kind_checked: false, detail: None };
    let (outcome, why) = came_to(&run_of(600), &some, 600);
    assert_eq!((outcome, why.contains("every kind")), (NotFinished, true), "{why}");
    // The GPU was idle: something else did the client's work, or nothing.
    let mut idle = Run::new(7, subject(None), 100, at(0));
    (0..600).for_each(|_| idle.sample(&sample(Some(5), 700_000), at(0)));
    let (outcome, why) = came_to(&idle, &load(LoadEnd::Clean), 600);
    assert_eq!((outcome, why.contains("not busy")), (NotFinished, true), "{why}");
    // Nobody could read how busy it was.
    let mut blind = Run::new(7, subject(None), 100, at(0));
    (0..600).for_each(|_| blind.sample(&sample(None, 700_000), at(0)));
    assert_eq!(came_to(&blind, &load(LoadEnd::Clean), 600).0, NotFinished);
    // No sample at all.
    let none = Run::new(7, subject(None), 100, at(0));
    assert_eq!(came_to(&none, &load(LoadEnd::Clean), 600).0, NotFinished);
}

#[test]
fn a_voltage_counts_only_while_the_gpu_works() {
    let mut run = Run::new(7, subject(None), 100, at(0));
    run.sample(&sample(Some(0), 600_000), at(0));
    // Seen on a real GPU: the pause between two kinds of work.
    run.sample(&sample(Some(58), 640_000), at(0));
    run.sample(&sample(Some(100), 800_000), at(0));
    run.sample(&sample(None, 1_100_000), at(0));
    let figures = run.result(&load(LoadEnd::Clean), at(600), 900).figures;
    assert_eq!((figures.voltage_min_uv, figures.voltage_max_uv), (Some(800_000), Some(800_000)));
}

#[test]
fn what_speaks_against_the_gpu_is_a_failure_and_what_does_not_is_none() {
    use TestOutcome::{Failed, NotFinished};
    let run = run_of(192);
    let said = End::Load {
        end: LoadEnd::Wrong,
        every_kind_checked: true,
        detail: Some("3 of 1024 float answers".into()),
    };
    assert_eq!(
        came_to(&run, &said, 192),
        (Failed, "the GPU gave a wrong answer after 3 min 12 s: 3 of 1024 float answers".into())
    );
    for (end, outcome) in [
        (load(LoadEnd::Lost), Failed),
        (load(LoadEnd::Crashed), Failed),
        (End::Gone("the power limit reads 175 W".into()), Failed),
        (load(LoadEnd::Unusable), NotFinished),
        (load(LoadEnd::Stopped), NotFinished),
        (End::Cancelled, NotFinished),
        (End::Silent, NotFinished),
        (End::Slept, NotFinished),
        (End::OnBattery, NotFinished),
        (End::Changed, NotFinished),
        (End::ServiceStops("for a stop of the service".into()), NotFinished),
    ] {
        assert_eq!(came_to(&run, &end, 192).0, outcome, "{end:?}");
    }
}

#[test]
fn a_run_nobody_reports_on_any_more_ends_by_itself() {
    let mut run = Run::new(7, subject(None), 100, at(0));
    // The service looks at it all the time.
    let looks = |run: &mut Run, from: u64, to: u64| (from..=to).find_map(|s| run.overdue(at(s)));
    assert_eq!(looks(&mut run, 1, 9), None);
    assert_eq!(run.overdue(at(10)), Some(End::Silent));
    run.report("heavy".into(), 1, None, at(9));
    assert_eq!(looks(&mut run, 10, 18), None);
    assert_eq!(run.overdue(at(19)), Some(End::Silent));
    // Asleep in between, however short the awake clock says it was.
    let woken = Moment { slept_ms: at(9).slept_ms + 60_000, ..at(10) };
    assert_eq!(run.overdue(woken), Some(End::Slept));
    // Told to stop, and the reports go on.
    assert!(run.cancel(at(10)));
    assert!(!run.cancel(at(12)), "told once");
    assert_eq!(run.report("heavy".into(), 1, None, at(19)), LoadNext::Stop, "the report says so");
    assert_eq!(run.overdue(at(19)), None);
    run.report("heavy".into(), 1, None, at(20));
    assert_eq!(run.overdue(at(20)), Some(End::Cancelled));
}

#[test]
fn a_service_the_driver_held_up_does_not_take_its_client_for_gone() {
    let mut run = Run::new(7, subject(None), 100, at(0));
    run.report("heavy".into(), 1, None, at(3));
    assert_eq!(run.overdue(at(4)), None);
    // A reset of the driver, in which the service could not look.
    assert_eq!(run.overdue(at(21)), None);
    // The client says how the load took it, or nothing any more.
    assert_eq!((22..=40).find_map(|s| run.overdue(at(s)).map(|end| (s, end))), Some((28, End::Silent)));
}

#[test]
fn clients_see_how_far_it_is_and_no_further_than_its_length() {
    let mut run = run_of(30);
    let seen = run.seen(at(31));
    assert_eq!((seen.id, seen.seconds, seen.lasted_s), (7, 1200, 31));
    assert_eq!((seen.left_s, seen.at_most), (569, false));
    assert_eq!((seen.phase.as_deref(), seen.checks, seen.stopping), (Some("heavy"), 290, false));
    run.cancel(at(31));
    assert!(run.seen(at(31)).stopping);
    // Past its least time it goes on until the heat has settled, for as long as that takes.
    let seen = run.seen(at(700));
    assert_eq!((seen.lasted_s, seen.left_s, seen.at_most), (700, 500, true));
    let seen = run.seen(at(1_300));
    assert_eq!((seen.lasted_s, seen.left_s), (1_200, 0));
}

/// A run of `seconds` whose core is at `core` by the second, with what the
/// load is told at its end.
fn warmed(subject: Subject, seconds: u64, core: impl Fn(u64) -> i32) -> (Run, LoadNext) {
    let mut run = Run::new(7, subject, 100, at(0));
    let mut next = LoadNext::GoOn;
    for second in 0..=seconds {
        let warm = TelemetrySample {
            core_temp_mc: Some(core(second)),
            limiter: Some(gt_core::LimiterReasons::new([LimiterReason::Thermal], 1)),
            ..sample(Some(100), 800_000)
        };
        let phase = if second % 60 < 16 { "heavy" } else { "memory" };
        next = run.report(phase.into(), second, None, at(second));
        run.sample(&warm, at(second));
    }
    (run, next)
}

#[test]
fn it_ends_after_ten_minutes_once_the_heat_has_settled() {
    let steady = |_| 84_000;
    assert_eq!(warmed(subject(None), 599, steady).1, LoadNext::GoOn);
    let (run, next) = warmed(subject(None), 600, steady);
    assert_eq!(next, LoadNext::Finish);
    let result = run.result(&load(LoadEnd::Clean), at(601), 900);
    assert_eq!((result.outcome, result.detail.as_str()), (TestOutcome::Passed, "every answer was right for 10 min"));
    let ending = result.figures.ending.unwrap();
    assert_eq!((ending.settled, ending.full_power_mw, ending.core_temp_mc), (Some(true), Some(150_000), Some(84_000)));
    assert_eq!((ending.limited_by, ending.hotspot_temp_mc), (Some(LimiterReason::Thermal), Some(95_000)));
    assert_eq!((ending.raised_power_limit_mw, ending.battery_helped, ending.memory_temp_mc), (None, false, None));
}

#[test]
fn a_gpu_that_still_gets_warmer_is_tested_on_and_passes_all_the_same_after_twenty_minutes() {
    // A water loop: a degree a minute for 14 minutes, then no more.
    let slow = |second: u64| 40_000 + second.min(840) as i32 * 1000 / 60;
    assert_eq!(warmed(subject(None), 700, slow).1, LoadNext::GoOn);
    assert_eq!(warmed(subject(None), 900, slow).1, LoadNext::GoOn);
    let (run, next) = warmed(subject(None), 1_000, slow);
    assert_eq!(next, LoadNext::Finish);
    let result = run.result(&load(LoadEnd::Clean), at(1_000), 900);
    assert_eq!(result.detail, "every answer was right for 16 min");
    // One that never stops.
    let never = |second: u64| 40_000 + second as i32 * 1000 / 60;
    assert_eq!(warmed(subject(None), 1_199, never).1, LoadNext::GoOn);
    let (run, next) = warmed(subject(None), 1_200, never);
    assert_eq!(next, LoadNext::Finish);
    let result = run.result(&load(LoadEnd::Clean), at(1_200), 900);
    assert_eq!((result.outcome, result.figures.ending.unwrap().settled), (TestOutcome::Passed, Some(false)));
}

#[test]
fn a_comparison_is_never_told_that_it_is_enough() {
    let compared = Subject { kind: TestKind::Comparison, ..subject(None) };
    assert_eq!(warmed(compared, 1_300, |_| 84_000).1, LoadNext::GoOn);
}

#[test]
fn a_pass_says_what_the_raised_limit_drew_and_whether_the_battery_helped() {
    let raised = Subject { raised_power_limit_mw: Some(225_000), ..subject(None) };
    let (mut run, _) = warmed(raised, 600, |_| 87_000);
    let seen = |run: &Run| run.result(&load(LoadEnd::Clean), at(600), 900).figures.ending.unwrap();
    assert_eq!(seen(&run).raised_power_limit_mw, Some(225_000));
    assert_eq!(seen(&run).reached_the_raised_limit(), Some(false));
    let battery = |helps| SystemSample { battery_assist: helps, ..SystemSample::empty(0) };
    // A tenth of the time is what a peak may do; more is help.
    (0..9).for_each(|_| run.system_sample(&battery(Some(false))));
    run.system_sample(&battery(None));
    run.system_sample(&battery(Some(true)));
    assert!(!seen(&run).battery_helped);
    run.system_sample(&battery(Some(true)));
    assert!(seen(&run).battery_helped);
    // Only a pass has an ending.
    assert_eq!(run.result(&load(LoadEnd::Wrong), at(600), 900).figures.ending, None);
}
