//! What a test comes to, from its samples, its reports and its end.

use gt_core::validation::LoadEnd;

use super::*;

const VOLTS: [u32; 3] = [740_000, 850_000, 940_000];

fn subject(values: Option<TuningValues>) -> Subject {
    Subject {
        gpu: GpuId::new("g0"),
        kind: TestKind::Stability,
        values,
        applied_at_unix_s: values.map(|_| 100),
        profile: None,
        driver_version: Some("621.47".into()),
        vbios_version: Some("95.03".into()),
        load_version: "0.1.0".into(),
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
    assert_eq!(run.overdue(at(9)), None);
    assert_eq!(run.overdue(at(10)), Some(End::Silent));
    run.report("heavy".into(), 1, None, at(9));
    assert_eq!(run.overdue(at(18)), None);
    assert_eq!(run.overdue(at(19)), Some(End::Silent));
    // Asleep in between, however short the awake clock says it was.
    let woken = Moment { slept_ms: at(9).slept_ms + 60_000, ..at(10) };
    assert_eq!(run.overdue(woken), Some(End::Slept));
    // Told to stop, and the reports go on.
    assert!(run.cancel(at(10)));
    assert!(!run.cancel(at(12)), "told once");
    assert!(run.report("heavy".into(), 1, None, at(19)), "the report says so");
    assert_eq!(run.overdue(at(19)), None);
    run.report("heavy".into(), 1, None, at(20));
    assert_eq!(run.overdue(at(20)), Some(End::Cancelled));
}

#[test]
fn clients_see_how_far_it_is_and_no_further_than_its_length() {
    let mut run = run_of(30);
    let seen = run.seen(at(31));
    assert_eq!((seen.id, seen.seconds, seen.lasted_s), (7, 600, 31));
    assert_eq!((seen.phase.as_deref(), seen.checks, seen.stopping), (Some("heavy"), 290, false));
    run.cancel(at(31));
    assert!(run.seen(at(31)).stopping);
    assert_eq!(run.seen(at(700)).lasted_s, 600);
}
