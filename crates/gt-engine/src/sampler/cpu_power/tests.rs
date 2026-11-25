use super::*;
use crate::testing::{FakeCpuMeter, FakeSystem};

fn at(start: Instant, seconds: u64) -> Instant {
    start + Duration::from_secs(seconds)
}

fn metered(meter: &FakeCpuMeter) -> FakeSystem {
    FakeSystem::default().with_cpu_meter(meter)
}

#[test]
fn an_open_meter_gives_its_readings_and_says_it_is_open() {
    let meter = FakeCpuMeter::reading(Some(43_070));
    let source = metered(&meter);
    let t0 = Instant::now();
    let mut cpu = CpuPower::open(&source, t0);
    assert_eq!(cpu.status(), Ok(()));
    assert_eq!(cpu.read(&source, at(t0, 1)), Some(43_070));
    meter.set_reading(Some(52_000));
    assert_eq!(cpu.read(&source, at(t0, 2)), Some(52_000));
    assert_eq!((meter.opens(), meter.reads()), (1, 2));
}

#[test]
fn a_meter_that_cannot_be_opened_gives_nothing_and_its_reason() {
    let t0 = Instant::now();
    // A source with no meter at all.
    let bare = FakeSystem::default();
    let mut cpu = CpuPower::open(&bare, t0);
    assert_eq!(cpu.status(), Err(NO_CPU_METER.to_owned()));
    assert_eq!(cpu.read(&bare, at(t0, 1)), None);
    // A meter Windows does not give.
    let reason = "this machine has no \"Energy Meter\" performance counters";
    let meter = FakeCpuMeter::unopenable(reason);
    let source = metered(&meter);
    let mut cpu = CpuPower::open(&source, t0);
    assert_eq!(cpu.status(), Err(reason.to_owned()));
    assert_eq!(cpu.read(&source, at(t0, 1)), None);
    assert_eq!((meter.opens(), meter.reads()), (0, 0));
}

#[test]
fn a_reading_that_fails_and_comes_back_keeps_the_meter() {
    let meter = FakeCpuMeter::reading(Some(40_000));
    let source = metered(&meter);
    let t0 = Instant::now();
    let mut cpu = CpuPower::open(&source, t0);
    assert_eq!(cpu.read(&source, at(t0, 1)), Some(40_000));
    meter.set_reading(None);
    for second in 2..2 + u64::from(REOPEN_AFTER_FAILURES) - 1 {
        // Never the number from before.
        assert_eq!(cpu.read(&source, at(t0, 100 + second)), None);
    }
    meter.set_reading(Some(41_000));
    assert_eq!(cpu.read(&source, at(t0, 200)), Some(41_000));
    // Nine failures in a row are not ten: the meter was never opened again.
    assert_eq!(meter.opens(), 1);
    assert_eq!(cpu.status(), Ok(()));
}

#[test]
fn ten_failures_in_a_row_open_the_meter_again() {
    let meter = FakeCpuMeter::reading(None);
    let source = metered(&meter);
    let t0 = Instant::now();
    let mut cpu = CpuPower::open(&source, t0);
    // Long after the opening, so the pace allows another at once.
    for n in 1..REOPEN_AFTER_FAILURES {
        assert_eq!(cpu.read(&source, at(t0, 100 + u64::from(n))), None);
        assert_eq!(meter.opens(), 1, "after {n} failures");
    }
    // The tenth opens it again; this pass still has no reading.
    let tenth = at(t0, 100 + u64::from(REOPEN_AFTER_FAILURES));
    assert_eq!(cpu.read(&source, tenth), None);
    assert_eq!(meter.opens(), 2);
    assert_eq!(meter.reads(), REOPEN_AFTER_FAILURES);
    // The new meter reads from the next pass on.
    meter.set_reading(Some(30_000));
    assert_eq!(cpu.read(&source, at(t0, 200)), Some(30_000));
    assert_eq!(cpu.status(), Ok(()));
}

#[test]
fn the_meter_is_opened_again_at_most_once_a_minute() {
    let meter = FakeCpuMeter::reading(None);
    let source = metered(&meter);
    let t0 = Instant::now();
    let mut cpu = CpuPower::open(&source, t0);
    // Every reading fails, one a second: ten failures within the first
    // minute do not open it again; it is still read meanwhile.
    for second in 1..60 {
        assert_eq!(cpu.read(&source, at(t0, second)), None);
    }
    assert_eq!(meter.opens(), 1);
    assert_eq!(meter.reads(), 59);
    // A minute after the opening.
    assert_eq!(cpu.read(&source, at(t0, 60)), None);
    assert_eq!(meter.opens(), 2);
    // The same again: the next opening a minute after that one.
    for second in 61..120 {
        cpu.read(&source, at(t0, second));
    }
    assert_eq!(meter.opens(), 2);
    cpu.read(&source, at(t0, 120));
    assert_eq!(meter.opens(), 3);
}

#[test]
fn an_opening_that_fails_says_why_and_is_tried_again_a_minute_later() {
    let meter = FakeCpuMeter::reading(None);
    let source = metered(&meter);
    let t0 = Instant::now();
    let mut cpu = CpuPower::open(&source, t0);
    for second in 1..=60 {
        cpu.read(&source, at(t0, second));
    }
    // The meter was opened again at 60 s; from now on it cannot be.
    assert_eq!(meter.opens(), 2);
    meter.set_open_error(Some("the counters went away"));
    for second in 61..120 {
        cpu.read(&source, at(t0, second));
    }
    assert_eq!(cpu.status(), Ok(()));
    assert_eq!(cpu.read(&source, at(t0, 120)), None);
    assert_eq!(cpu.status(), Err("the counters went away".to_owned()));
    assert_eq!(meter.opens(), 2);
    let reads = meter.reads();
    // With no meter nothing is read, and no opening is tried for a minute.
    meter.set_open_error(None);
    meter.set_reading(Some(25_000));
    for second in 121..180 {
        assert_eq!(cpu.read(&source, at(t0, second)), None);
    }
    assert_eq!((meter.opens(), meter.reads()), (2, reads));
    assert!(cpu.status().is_err());
    // A minute after the failed attempt it opens, and reads from then on.
    assert_eq!(cpu.read(&source, at(t0, 180)), None);
    assert_eq!(cpu.status(), Ok(()));
    assert_eq!(meter.opens(), 3);
    assert_eq!(cpu.read(&source, at(t0, 181)), Some(25_000));
}

#[test]
fn a_meter_missing_at_the_start_is_looked_for_once_a_minute() {
    let meter = FakeCpuMeter::unopenable("not loaded yet");
    meter.set_reading(Some(20_000));
    let source = metered(&meter);
    let t0 = Instant::now();
    let mut cpu = CpuPower::open(&source, t0);
    meter.set_open_error(None);
    for second in 1..60 {
        assert_eq!(cpu.read(&source, at(t0, second)), None);
    }
    assert_eq!(meter.opens(), 0);
    assert_eq!(cpu.read(&source, at(t0, 60)), None);
    assert_eq!(meter.opens(), 1);
    assert_eq!(cpu.read(&source, at(t0, 61)), Some(20_000));
}
