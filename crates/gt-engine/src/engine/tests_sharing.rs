//! The power limit the driver lets go of when the machine is unplugged or
//! plugged in, and on battery, through the engine: it is written again and
//! nothing is lost; and what is a loss all the same. On fake controls in
//! memory. No plug is pulled and no hardware is touched.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use gt_core::{GpuError, IncidentKind, TelemetrySample, TuningSource, TuningStatus, TuningValues};

use super::tests_ceiling_path::Machine;
use super::tests_switching::{clock, power, supply, Laptop};
use super::tests_target::{laptop as raised_laptop, power_limit};
use super::tests_tuning::id;
use super::*;
use crate::testing::FakeWrite::{Policy, Target};
use crate::testing::{FakePlatform, FakeSystem};
use crate::validation::Moment;
use crate::{ApplyLevel, Settle};

/// What the power limit of [`Laptop`] reads when the driver holds none.
const NONE_OF_ITS_OWN: i64 = 175_000;

fn lets_go(laptop: &Laptop) {
    laptop.controls.power_limit().set_current(NONE_OF_ITS_OWN);
}

fn limit(laptop: &Laptop) -> Option<i64> {
    laptop.controls.power_limit().current()
}

#[test]
fn a_limit_the_driver_lets_go_of_is_written_again_for_as_long_as_it_shares_out_anew() {
    let (laptop, ..) = Laptop::new("sharing-again");
    let both = TuningValues { power_limit_mw: Some(120_000), ..clock(75_000) };
    laptop.engine.apply(&id(), &both, ApplyLevel::Tune).unwrap();
    let before = laptop.state();
    laptop.on(false, 1);
    // Again and again on battery, and said once.
    let mut said = Vec::new();
    for _ in 0..4 {
        lets_go(&laptop);
        let (dropped, lines) = laptop.engine.check_applied_logged();
        assert!(dropped.is_empty(), "{dropped:?}");
        said.extend(lines);
        assert_eq!(limit(&laptop), Some(120_000));
        laptop.on(false, 2);
    }
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].starts_with("tuning: the driver let go of the power limit of 120.0 W on GPU g0"), "{said:?}");
    assert_eq!(laptop.state(), before, "it is the same apply, and nothing happened to it");

    // Plugged in: the same for half a minute, and then it is a loss.
    laptop.on(true, 1);
    lets_go(&laptop);
    let (dropped, lines) = laptop.engine.check_applied_logged();
    assert!(dropped.is_empty() && lines.len() == 1, "{dropped:?} {lines:?}");
    assert_eq!(limit(&laptop), Some(120_000));
    laptop.on(true, 30);
    assert_eq!(laptop.state(), before);
    lets_go(&laptop);
    assert_eq!(laptop.engine.check_applied_logged().1.len(), 1);
    let incident = laptop.state().last_incident.unwrap();
    assert_eq!(incident.kind, IncidentKind::Dropped);
    assert!(incident.detail.contains("the power limit reads 175.0 W where 120.0 W was applied"), "{incident:?}");
    assert_eq!(laptop.state().status, TuningStatus::None);
    assert_eq!(laptop.controls.mem_clock().current(), Some(0), "the clock applied with it is put back");
    laptop.finish();
}

#[test]
fn both_profiles_come_and_go_with_the_plug_though_the_driver_lets_go_each_time() {
    // What the laptop did on 2026-12-22, when the battery's profile was lost
    // three seconds after it was applied and refused from then on.
    let (laptop, fast, quiet) = Laptop::new("sharing-switch");
    for round in 0..3 {
        lets_go(&laptop);
        laptop.on(false, 11);
        for _ in 0..3 {
            lets_go(&laptop);
            assert!(laptop.engine.check_applied().is_empty(), "{round}");
            laptop.on(false, 5);
        }
        assert_eq!(laptop.applied(), (Some(quiet.id.clone()), Some(TuningSource::OnBattery), Some(power(110_000))));
        assert_eq!(limit(&laptop), Some(110_000));
        lets_go(&laptop);
        laptop.on(true, 11);
        assert_eq!(laptop.applied().0, Some(fast.id.clone()), "{round}");
        assert_eq!(limit(&laptop), Some(NONE_OF_ITS_OWN));
    }
    laptop.finish();
}

#[test]
fn a_limit_that_was_let_go_of_at_that_moment_does_not_cost_the_apply_its_two_minutes() {
    let (laptop, ..) = Laptop::new("sharing-survives");
    laptop.on(false, 11);
    lets_go(&laptop);
    let lines = laptop.engine.settle_start_up_apply(Settle::Survived);
    assert!(lines[0].contains("is recorded as survived"), "{lines:?}");
    laptop.finish();
}

#[test]
fn anything_else_that_reads_otherwise_is_a_loss_on_battery_too() {
    let (laptop, ..) = Laptop::new("sharing-loss");
    let both = TuningValues { power_limit_mw: Some(120_000), ..clock(75_000) };
    let losses: [(&str, fn(&Laptop)); 2] = [
        // A reset of the driver takes the clock as well.
        ("reset", |laptop| {
            lets_go(laptop);
            laptop.controls.mem_clock().set_current(0);
        }),
        // A lower limit was set by somebody.
        ("lower", |laptop| laptop.controls.power_limit().set_current(90_000)),
    ];
    for (name, happens) in losses {
        laptop.engine.apply(&id(), &both, ApplyLevel::Tune).unwrap();
        laptop.on(false, 1);
        happens(&laptop);
        let writes = laptop.controls.writes().len();
        let (dropped, lines) = laptop.engine.check_applied_logged();
        assert_eq!(dropped.len() + lines.len(), 1, "{name}");
        // The limit is not written; the clock that is still there is put back.
        let clocks = usize::from(name == "lower");
        assert_eq!(laptop.controls.writes().len(), writes + clocks, "{name}");
        assert_eq!(laptop.state().status, TuningStatus::None, "{name}");
        assert_eq!(laptop.state().last_incident.unwrap().kind, IncidentKind::Dropped, "{name}");
        laptop.on(true, 1);
    }
    laptop.finish();
}

#[test]
fn a_limit_that_cannot_be_written_three_times_in_a_row_is_lost() {
    let (laptop, ..) = Laptop::new("sharing-fails");
    laptop.engine.apply(&id(), &power(120_000), ApplyLevel::Tune).unwrap();
    laptop.on(false, 1);
    for count in 1..=2 {
        lets_go(&laptop);
        laptop.controls.power_limit().fail_next_writes(1, GpuError::other("busy"));
        let (dropped, lines) = laptop.engine.check_applied_logged();
        assert!(dropped.is_empty(), "{dropped:?}");
        assert!(lines[0].ends_with(&format!("(failure {count} of 3 in a row)")), "{lines:?}");
    }
    laptop.controls.power_limit().fail_next_writes(1, GpuError::other("busy"));
    assert_eq!(laptop.engine.check_applied().len(), 1);
    assert_eq!(laptop.state().status, TuningStatus::None);
    laptop.finish();
}

/// The raised laptop with 190 W applied above its factory maximum of 175 W,
/// its clock and what feeds it.
struct Raised {
    machine: Machine,
    platform: FakePlatform,
    system: Arc<FakeSystem>,
    seconds: Arc<AtomicU64>,
}

impl Raised {
    fn new(tag: &str) -> Self {
        let (mut machine, platform) = raised_laptop(tag);
        let system = Arc::new(FakeSystem::answering(Ok(supply(true))));
        machine.engine_mut().system_source = Arc::<FakeSystem>::clone(&system);
        let seconds = Arc::new(AtomicU64::new(100));
        let clock = Arc::clone(&seconds);
        machine.engine().use_test_clock(Arc::new(move || Moment {
            awake_ms: clock.load(Ordering::SeqCst) * 1_000,
            slept_ms: 0,
        }));
        let raised = Self { machine, platform, system, seconds };
        raised.on(true, 1, 60_000);
        raised.machine.engine().apply(&id(), &power_limit(190_000), ApplyLevel::Override).unwrap();
        raised.platform.forget_writes();
        raised
    }

    /// `seconds` of samples on what feeds it, the GPU drawing `power_mw`.
    fn on(&self, mains: bool, seconds: u64, power_mw: u32) {
        self.system.set(Ok(supply(mains)));
        for _ in 0..seconds {
            self.seconds.fetch_add(1, Ordering::SeqCst);
            let sample = TelemetrySample { power_mw: Some(power_mw), ..TelemetrySample::empty(0) };
            self.machine.engine().supply_sample(&SampleEvent::Gpu { gpu: id(), sample });
            self.machine.engine().supply_sample(&SampleEvent::System { sample: supply(mains) });
        }
    }
}

#[test]
fn a_raised_limit_is_left_on_battery_and_comes_back_with_the_target_on_mains() {
    let raised = Raised::new("sharing-raised");
    let engine = raised.machine.engine();
    raised.on(false, 1, 40_000);
    let mut said = Vec::new();
    for _ in 0..3 {
        raised.machine.limit.drop_own_limit();
        let (dropped, lines) = engine.check_applied_logged();
        assert!(dropped.is_empty(), "{dropped:?}");
        said.extend(lines);
        raised.on(false, 60, 40_000);
    }
    assert!(raised.platform.order().is_empty(), "nothing is written on battery");
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("the limit is written again on mains"), "{said:?}");
    assert_eq!(engine.tuning_state(&id()).applied, Some(power_limit(190_000)));

    // Long after it was plugged in: it is owed.
    raised.on(true, 60, 40_000);
    raised.platform.set_target(155_000);
    let (dropped, lines) = engine.check_applied_logged();
    assert!(dropped.is_empty() && lines.len() == 1, "{dropped:?} {lines:?}");
    assert_eq!(raised.platform.order(), [Target(190_000), Policy(190_000)]);
    assert_eq!(raised.machine.limit.current(), Some(190_000));
    // From then on it is watched as before.
    raised.on(true, 60, 40_000);
    raised.machine.limit.drop_own_limit();
    assert_eq!(engine.check_applied().len(), 1);
    assert_eq!(engine.tuning_state(&id()).last_incident.unwrap().kind, IncidentKind::SetAside);
}

#[test]
fn a_raised_limit_under_which_the_adapter_may_have_cut_out_is_set_aside() {
    let raised = Raised::new("sharing-cut-out");
    raised.on(true, 3, 188_000);
    raised.on(false, 1, 40_000);
    raised.machine.limit.drop_own_limit();
    let engine = raised.machine.engine();
    assert_eq!(engine.check_applied().len(), 1);
    let incident = engine.tuning_state(&id()).last_incident.unwrap();
    assert_eq!(incident.kind, IncidentKind::SetAside);
    let why = "the machine went on battery while the GPU drew 188.0 W, more than the power limit's \
               factory maximum of 175.0 W, as it does when the adapter cuts out under the load";
    assert!(incident.detail.contains(why), "{incident:?}");
    assert_eq!(engine.tuning_state(&id()).status, TuningStatus::None);
}

#[test]
fn a_limit_that_was_gone_after_the_gpu_slept_is_written_again_on_mains() {
    let (laptop, ..) = Laptop::new("sharing-slept");
    laptop.engine.apply(&id(), &power(120_000), ApplyLevel::Tune).unwrap();
    laptop.on(true, 60);
    lets_go(&laptop);
    laptop.engine.tuning.sharing.woke(&id(), laptop.engine.tuning.awake_ms());
    let (dropped, lines) = laptop.engine.check_applied_logged();
    assert!(dropped.is_empty() && lines.len() == 1, "{dropped:?} {lines:?}");
    assert_eq!(limit(&laptop), Some(120_000));
    laptop.finish();
}

#[test]
fn what_goes_back_is_never_the_raised_maximum() {
    let raised = Raised::new("sharing-before");
    let engine = raised.machine.engine();
    engine.revert(&id()).unwrap();
    // The driver holds no limit, which reads as the raised maximum of 200 W.
    raised.machine.limit.drop_own_limit();
    assert_eq!(raised.machine.limit.current(), Some(200_000));
    let applied = engine.apply(&id(), &power_limit(120_000), ApplyLevel::Tune).unwrap();
    assert_eq!(applied.state.before, Some(power_limit(175_000)));
    engine.revert(&id()).unwrap();
    assert_eq!(raised.machine.limit.current(), Some(175_000));
}
