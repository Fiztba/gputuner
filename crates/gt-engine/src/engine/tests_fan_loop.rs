//! The fan loop through the engine (brief P61-B): each sample through
//! [`Engine::fan_sample`], on a fake backend whose fans live in memory. The
//! guard, the checks before every write, letting go, the hand-back that is
//! owed, the watch's part, start-up, and the fan setting applied again after
//! a waking or an adapter's restart. No hardware is touched.

use std::sync::atomic::{AtomicU64, Ordering};

use gt_core::{
    FanSetting, GpuError, IncidentKind, ProfileDraft, ProfileState, TelemetrySample, TuningSource,
    TuningStatus, TuningValues,
};

use super::tests_fans::{curve, engine_in, fans, fixed, rig, rig_over, target, FanRig, DRIVER, MANUAL};
use super::tests_tuning::id;
use super::*;
use crate::testing::{FakeFans, FanDriver};
use crate::tuning::DROPPED_ON_TRIAL;

/// One second of the machine asleep, on the clock of the time suspended.
const SECOND: u64 = 10_000_000;

/// A sample of `g0` at `temp_c` (`None`: no temperature) taken at `at_s`.
fn sample(temp_c: Option<i32>, at_s: u64) -> TelemetrySample {
    let mut sample = TelemetrySample::empty(at_s * 1_000);
    sample.core_temp_mc = temp_c.map(|c| c * 1_000);
    sample.temp_limit_mc = Some(87_000);
    sample
}

impl FanRig {
    /// One sample at `temp_c`, `at_s`: the lines it comes to, with the
    /// sentence of each GPU found gone.
    fn step(&self, temp_c: Option<i32>, at_s: u64) -> Vec<String> {
        let step = self.engine.fan_sample(&id(), &sample(temp_c, at_s));
        let gone = step.dropped.iter().map(|state| state.last_incident.clone().unwrap().detail);
        gone.chain(step.lines).collect()
    }

    /// The time the machine has spent suspended, moved by the test.
    fn suspend_clock(&self) -> Arc<AtomicU64> {
        let clock = Arc::new(AtomicU64::new(0));
        let read = Arc::clone(&clock);
        self.engine.tuning.fan_loops.use_suspend_clock(Arc::new(move || read.load(Ordering::SeqCst)));
        clock
    }

    fn profile_state(&self, id_: &str) -> (ProfileState, Option<String>) {
        let found = self.engine.profiles().into_iter().find(|p| p.id == id_).unwrap();
        (found.state, found.state_detail)
    }

    /// A profile of `setting`, applied and kept.
    fn kept(&self, setting: FanSetting) -> gt_core::Profile {
        let profile = self.save("Kept fans", fans(setting)).unwrap();
        self.engine.apply_profile(&id(), &profile.id, crate::ApplyLevel::Tune).unwrap();
        let (kept, _) = self.engine.keep(&id()).unwrap();
        assert_eq!(kept.state, ProfileState::Kept);
        kept
    }
}

#[test]
fn the_loop_writes_only_when_the_speed_wanted_changes_and_says_nothing() {
    let rig = rig("loop-quiet");
    rig.apply(fans(curve())).unwrap();
    assert_eq!(rig.calls(), [(0, Some(49)), (1, Some(49))]);
    // The same temperature as the apply's sample: nothing to write.
    assert!(rig.step(Some(55), 1).is_empty());
    assert!(rig.fans.speed_writes().is_empty());
    // Up: written at once, every fan, and read back.
    assert!(rig.step(Some(60), 2).is_empty(), "a loop that works says nothing");
    assert_eq!(rig.fans.speed_writes(), [55]);
    assert_eq!(rig.fans.now(), [(MANUAL, 55), (MANUAL, 55)]);
    // Down by a degree: held, nothing written.
    assert!(rig.step(Some(59), 3).is_empty());
    assert_eq!(rig.fans.speed_writes(), [55]);
    // The watch finds the speed last commanded in place, and so do clients.
    assert!(rig.engine.check_applied().is_empty());
    let shown = rig.control().fans.unwrap();
    assert_eq!((shown.commanded_percent, shown.guard_holds, shown.guard_times), (Some(55), false, 0));
    assert_eq!(rig.state().status, TuningStatus::Applied);
    rig.finish();
}

#[test]
fn a_target_moves_the_fans_with_the_temperature() {
    let rig = rig("loop-target");
    rig.apply(fans(target())).unwrap();
    // Driven to 40 % by the driver when it was applied: the target starts there.
    assert_eq!(rig.fans.now(), [(MANUAL, 40), (MANUAL, 40)]);
    for at in 1..=4 {
        assert!(rig.step(Some(80), at).is_empty());
    }
    // 10 C over: 0.75 % a second, written only when the whole percent
    // changes.
    assert_eq!(rig.fans.speed_writes(), [41, 42, 43]);
    rig.finish();
}

#[test]
fn fans_another_program_took_between_two_steps_are_dropped_and_nothing_is_written() {
    let rig = rig("loop-taken");
    let profile = rig.save("Curve", fans(curve())).unwrap();
    rig.engine.apply_profile(&id(), &profile.id, crate::ApplyLevel::Tune).unwrap();
    rig.calls();
    rig.fans.set_all(MANUAL, 80);
    let lines = rig.step(Some(60), 1);
    assert_eq!(
        lines,
        ["fan control reads fixed 80 % where curve 40 C 30 %, 60 C 55 %, 80 C 100 % was applied: \
          the driver was reset or another program changed it"]
    );
    assert!(rig.fans.speed_writes().is_empty() && rig.calls().is_empty(), "nothing is written");
    assert_eq!(rig.fans.now(), [(MANUAL, 80), (MANUAL, 80)]);
    assert_eq!(rig.state().status, TuningStatus::None);
    assert_eq!(rig.state().last_incident.unwrap().kind, IncidentKind::Dropped);
    assert_eq!(rig.profile_state(&profile.id), (ProfileState::Failed, Some(DROPPED_ON_TRIAL.to_owned())));
    // The loop is over.
    assert!(rig.step(Some(80), 2).is_empty());
    assert!(rig.fans.speed_writes().is_empty());
    rig.finish();
}

#[test]
fn three_samples_without_a_temperature_let_the_loop_go_to_the_driver() {
    let rig = rig("loop-misses");
    rig.apply(fans(fixed(45))).unwrap();
    rig.calls();
    assert!(rig.step(None, 1).is_empty());
    assert!(rig.step(None, 2).is_empty());
    // A sample with a temperature starts the count again.
    assert!(rig.step(Some(55), 3).is_empty());
    assert!(rig.step(None, 4).is_empty());
    assert!(rig.step(None, 5).is_empty());
    let lines = rig.step(None, 6);
    let said = "fans of GPU g0: fan control set to fixed 45 % was let go of, because the GPU's \
                temperature could not be read in 3 samples in a row, and a speed this app holds \
                has to be watched against it: the fans were given back to the driver's own control";
    assert_eq!(lines, [said]);
    assert_eq!(rig.calls(), [(0, None), (1, None)]);
    assert_eq!(rig.fans.now(), [(DRIVER, 45), (DRIVER, 45)]);
    let state = rig.state();
    assert_eq!(state.status, TuningStatus::None);
    let incident = state.last_incident.unwrap();
    assert_eq!(incident.kind, IncidentKind::Dropped);
    assert_eq!(format!("fans of GPU g0: {}", incident.detail), said);
    assert!(rig.journal().entries.is_empty());
    rig.finish();
}

#[test]
fn three_failed_writes_let_go_and_a_hand_back_that_fails_is_owed_and_tried_again() {
    let rig = rig("loop-failed-writes");
    let other = rig.apply(TuningValues { power_limit_mw: Some(100_000), ..fans(curve()) }).unwrap();
    assert_eq!(other.state.status, TuningStatus::Applied);
    rig.calls();
    let refused = GpuError::InvalidArgument { what: "the driver refused it".into() };
    rig.fans.fail_fan(0, refused.clone());
    rig.fans.fail_give_back(1, refused);
    assert!(rig.step(Some(60), 1).is_empty());
    // A write that failed is tried again at every sample.
    assert!(rig.step(Some(60), 2).is_empty());
    let lines = rig.step(Some(60), 3);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with(
            "fans of GPU g0: fan control set to curve 40 C 30 %, 60 C 55 %, 80 C 100 % was let go \
             of, because 3 writes of the fans in a row failed or did not read back, the last \
             because the driver did not accept 55 % (setting fan 0 to 55 % failed"
        ),
        "{}",
        lines[0]
    );
    assert!(
        lines[0].ends_with(
            "the fans could not be given back to the driver's own control yet (giving fan 1 back \
             to the driver failed: invalid argument: the driver refused it); that is tried again \
             every few seconds"
        ),
        "{}",
        lines[0]
    );
    assert_eq!(rig.fans.speed_writes(), [55, 55, 55]);
    // The power limit stays applied and watched; the fans left the entry.
    let entry = rig.journal().entry(&id()).cloned().expect("the entry goes on");
    assert_eq!((entry.applied.fans, entry.applied.power_limit_mw), (None, Some(100_000)));
    assert_eq!(entry.before.fans, None);
    let shown = rig.control().fans.unwrap();
    assert!(shown.not_given_back.is_some(), "clients are shown it");
    // Tried again at every look of the watch, until it works.
    rig.calls();
    let (_, lines) = rig.engine.check_applied_logged();
    assert!(lines.is_empty(), "{lines:?}");
    assert_eq!(rig.calls(), [(0, None), (1, None)]);
    rig.fans.clear_faults();
    let (_, lines) = rig.engine.check_applied_logged();
    assert_eq!(
        lines,
        ["fans of GPU g0: the fans were given back to the driver's own control at a later try"]
    );
    assert_eq!(rig.fans.now()[1].0, DRIVER);
    assert_eq!(rig.control().fans.unwrap().not_given_back, None);
    let (_, lines) = rig.engine.check_applied_logged();
    assert!(lines.is_empty());
    rig.finish();
}

#[test]
fn fans_that_cannot_be_read_before_a_write_count_as_a_failed_write() {
    let rig = rig("loop-unread");
    rig.apply(fans(curve())).unwrap();
    rig.fans.fail_reads(Some(GpuError::other("the fans did not answer")));
    // At 60 C the curve wants 55 %: the read before the write fails.
    for at in 1..=2 {
        assert!(rig.step(Some(60), at).is_empty());
    }
    let lines = rig.step(Some(60), 3);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("the last because the fans could not be read before the write"), "{}", lines[0]);
    assert!(rig.fans.speed_writes().is_empty(), "nothing is written over fans nobody read");
    // The hand-back was written, but cannot be read back: it is owed.
    assert!(lines[0].contains("could not be given back to the driver's own control yet"), "{}", lines[0]);
    assert_eq!(rig.fans.now(), [(DRIVER, 49), (DRIVER, 49)]);
    rig.fans.fail_reads(None);
    let (_, lines) = rig.engine.check_applied_logged();
    assert_eq!(
        lines,
        ["fans of GPU g0: the fans were given back to the driver's own control at a later try"]
    );
    rig.finish();
}

#[test]
fn the_guard_takes_hold_at_maximum_says_so_once_and_lets_go_after_ten_cool_samples() {
    let rig = rig("loop-guard");
    rig.apply(fans(fixed(40))).unwrap();
    assert!(rig.step(Some(81), 1).is_empty(), "82 C is the mark under a limit of 87 C");
    let lines = rig.step(Some(82), 2);
    assert_eq!(
        lines,
        ["fans of GPU g0: the GPU reached 82 C, within 5 C of its temperature limit of 87 C, so \
          the guard sent every fan to its maximum of 100 %"]
    );
    assert_eq!(rig.fans.speed_writes(), [100]);
    let shown = rig.control().fans.unwrap();
    assert!(shown.guard_holds);
    assert_eq!((shown.commanded_percent, shown.guard_times), (Some(100), 1));
    assert!(shown.guard_last_at_unix_s.is_some());
    // A fixed speed held at maximum by the guard is in place.
    assert!(rig.engine.check_applied().is_empty());
    assert!(rig.step(Some(84), 3).is_empty(), "said once");
    for at in 4..13 {
        assert!(rig.step(Some(77), at).is_empty());
    }
    let lines = rig.step(Some(77), 13);
    assert_eq!(
        lines,
        ["fans of GPU g0: the GPU has been at or below 77 C for 10 samples (77 C now), so the \
          guard let go and fixed 40 % goes on"]
    );
    assert_eq!(rig.fans.speed_writes(), [100, 40]);
    let shown = rig.control().fans.unwrap();
    assert_eq!((shown.guard_holds, shown.guard_times, shown.commanded_percent), (false, 1, Some(40)));
    rig.finish();
}

#[test]
fn a_limit_read_lower_by_the_watch_moves_the_guard() {
    let rig = rig("loop-limit");
    rig.apply(fans(fixed(40))).unwrap();
    assert!(rig.step(Some(78), 1).is_empty());
    rig.controls.temp_limit().set_current(83_000);
    assert!(rig.engine.check_applied().is_empty());
    let lines = rig.step(Some(78), 2);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("within 5 C of its temperature limit of 83 C"), "{}", lines[0]);
    rig.finish();
}

#[test]
fn a_step_while_an_operation_runs_or_on_a_closed_engine_writes_nothing() {
    let rig = rig("loop-skipped");
    rig.apply(fans(fixed(40))).unwrap();
    {
        let _apply = rig.engine.tuning.begin();
        assert!(rig.step(Some(85), 1).is_empty());
    }
    assert!(rig.fans.speed_writes().is_empty(), "skipped while an apply runs");
    rig.engine.close_hardware(Duration::from_secs(1));
    assert!(rig.step(Some(85), 2).is_empty());
    assert!(rig.fans.speed_writes().is_empty(), "a closed engine does nothing");
    rig.finish();
}

#[test]
fn a_revert_or_an_apply_of_max_or_automatic_ends_the_loop() {
    let rig = rig("loop-ended");
    rig.apply(fans(fixed(40))).unwrap();
    rig.engine.revert(&id()).unwrap();
    assert!(rig.step(Some(85), 1).is_empty());
    rig.apply(fans(fixed(40))).unwrap();
    rig.apply(fans(FanSetting::Max)).unwrap();
    assert!(rig.step(Some(85), 2).is_empty());
    rig.apply(fans(FanSetting::Automatic)).unwrap();
    assert!(rig.step(Some(85), 3).is_empty());
    assert!(rig.fans.speed_writes().is_empty());
    assert_eq!(rig.control().fans.unwrap().commanded_percent, None);
    rig.finish();
}

#[test]
fn a_fan_setting_no_loop_runs_is_let_go_of_by_the_watch() {
    let rig = rig("loop-none");
    rig.apply(fans(fixed(40))).unwrap();
    rig.calls();
    rig.engine.tuning.fan_loops.stop(&id());
    let (dropped, lines) = rig.engine.check_applied_logged();
    assert!(dropped.is_empty());
    assert_eq!(
        lines,
        ["fans of GPU g0: fan control set to fixed 40 % was let go of, because nothing in this run \
          of the service watches it: the fans were given back to the driver's own control"]
    );
    assert_eq!(rig.calls(), [(0, None), (1, None)]);
    assert_eq!(rig.state().status, TuningStatus::None);
    rig.finish();
}

#[test]
fn fans_applied_by_hand_are_given_back_when_part_of_their_apply_is_gone() {
    let rig = rig("loop-rest-dropped");
    rig.apply(TuningValues { power_limit_mw: Some(100_000), ..fans(fixed(60)) }).unwrap();
    rig.calls();
    rig.controls.power_limit().set_current(175_000);
    let (dropped, lines) = rig.engine.check_applied_logged();
    assert!(dropped.is_empty(), "not the drop's line, which says nothing was written");
    let detail = rig.state().last_incident.unwrap().detail;
    assert_eq!(
        detail,
        "the power limit reads 175.0 W where 100.0 W was applied: the driver was reset or another \
         program changed it; fan control set to fixed 60 %, applied with it, was put back to automatic"
    );
    assert_eq!(lines, [format!("tuning: part of what was applied to GPU g0 is gone: {detail}")]);
    assert_eq!(rig.calls(), [(0, None), (1, None)]);
    assert_eq!(rig.state().status, TuningStatus::None);
    assert!(rig.step(Some(83), 1).is_empty(), "the loop is over");
    rig.finish();
}

#[test]
fn the_fans_of_a_kept_profile_go_on_when_another_value_of_it_is_gone() {
    let rig = rig("loop-rest-kept");
    let values = TuningValues { power_limit_mw: Some(100_000), ..fans(fixed(60)) };
    let kept = rig.save("Kept", values).unwrap();
    rig.engine.apply_profile(&id(), &kept.id, crate::ApplyLevel::Tune).unwrap();
    rig.engine.keep(&id()).unwrap();
    rig.calls();
    rig.controls.power_limit().set_current(175_000);
    let (_, lines) = rig.engine.check_applied_logged();
    assert!(lines[0].ends_with("fan control set to fixed 60 %, applied with it, stays applied"), "{lines:?}");
    assert_eq!(rig.state().applied, Some(fans(fixed(60))));
    assert!(rig.calls().is_empty(), "nothing is written");
    // The loop runs on, and its guard takes hold.
    assert_eq!(rig.step(Some(83), 1).len(), 1);
    assert_eq!(rig.fans.speed_writes(), [100]);
    rig.finish();
}

#[test]
fn a_kept_fan_setting_applied_again_leaves_the_rest_of_its_profile_applied() {
    let rig = rig("again-rest");
    let clock = rig.suspend_clock();
    let values = TuningValues { power_limit_mw: Some(100_000), ..fans(fixed(60)) };
    let kept = rig.save("Kept", values).unwrap();
    rig.engine.apply_profile(&id(), &kept.id, crate::ApplyLevel::Tune).unwrap();
    rig.engine.keep(&id()).unwrap();
    let before = rig.state().before;
    clock.fetch_add(60 * SECOND, Ordering::SeqCst);
    rig.fans.set_all(DRIVER, 40);
    let (dropped, lines) = rig.engine.check_applied_logged();
    assert!(dropped.is_empty());
    assert!(lines.len() == 1 && lines[0].ends_with("and was applied again"), "{lines:?}");
    let state = rig.state();
    assert_eq!((state.applied, state.before), (Some(values), before), "all of the profile");
    assert_eq!(state.profile.as_deref(), Some(kept.id.as_str()));
    // The other value gone with them is dropped, and only that.
    clock.fetch_add(60 * SECOND, Ordering::SeqCst);
    rig.fans.set_all(DRIVER, 40);
    rig.controls.power_limit().set_current(175_000);
    let (_, lines) = rig.engine.check_applied_logged();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].contains("the power limit reads 175.0 W where 100.0 W was applied"), "{lines:?}");
    assert_eq!(rig.state().applied, Some(fans(fixed(60))));
    rig.engine.revert(&id()).unwrap();
    rig.finish();
}

#[test]
fn a_kept_profile_with_a_fan_setting_is_applied_at_start_and_its_loop_runs() {
    let first = rig("loop-start");
    let kept = first.kept(fixed(45));
    let marked = ProfileDraft {
        id: Some(kept.id.clone()),
        name: kept.name.clone(),
        gpu: None,
        values: kept.values,
        automatic: gt_core::Automatic::BOTH,
    };
    first.engine.put_profile(&marked).unwrap();
    first.engine.revert(&id()).unwrap();
    let FanRig { dir, controls, fans: fan_handle, engine, .. } = first;
    drop(engine);
    let mut engine = engine_in(&dir, &controls, &fan_handle);
    engine.set_boot_session_source(Arc::new(|| Some(134_072_352_000_000_123)));
    engine.recover_tuning_at_start();
    let lines = engine.start_up_apply();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("was applied: fan control set to fixed 45 %"), "{}", lines[0]);
    let state = engine.tuning_state(&id());
    assert_eq!((state.status, state.source), (TuningStatus::Applied, Some(TuningSource::StartUp)));
    assert_eq!(fan_handle.now(), [(MANUAL, 45), (MANUAL, 45)]);
    // The loop runs for it: the guard takes hold.
    let step = engine.fan_sample(&id(), &sample(Some(83), 1));
    assert_eq!(step.lines.len(), 1, "{:?}", step.lines);
    assert_eq!(fan_handle.speed_writes(), [100]);
    engine.revert(&id()).unwrap();
    drop(engine);
    std::fs::remove_dir_all(&dir).unwrap();
}

// The owner's decision of 2026-12-08: a kept fan setting found gone after a
// waking or an adapter's restart is applied again, once.

#[test]
fn a_kept_fan_setting_found_gone_after_a_waking_is_applied_again_once() {
    let rig = rig("again-woke");
    let clock = rig.suspend_clock();
    let kept = rig.kept(fixed(60));
    assert!(rig.engine.check_applied().is_empty(), "seen in place");
    // The machine sleeps for a minute, and the driver forgets the fans.
    clock.fetch_add(60 * SECOND, Ordering::SeqCst);
    rig.fans.set_all(DRIVER, 40);
    rig.calls();
    let (dropped, lines) = rig.engine.check_applied_logged();
    assert!(dropped.is_empty());
    assert_eq!(
        lines,
        ["fans of GPU g0: fan control set to fixed 60 % was found gone after the machine woke from \
          sleep, and was applied again"]
    );
    assert_eq!(rig.calls(), [(0, Some(60)), (1, Some(60))]);
    let state = rig.state();
    assert_eq!(state.status, TuningStatus::Applied);
    assert_eq!(state.profile.as_deref(), Some(kept.id.as_str()));
    assert_eq!(state.applied, Some(fans(fixed(60))));
    assert_eq!(rig.profile_state(&kept.id).0, ProfileState::Kept);
    // Gone again with neither a waking nor a restart since: dropped.
    rig.fans.set_all(DRIVER, 40);
    let dropped = rig.engine.check_applied();
    assert_eq!(dropped.len(), 1);
    assert_eq!(dropped[0].last_incident.clone().unwrap().kind, IncidentKind::Dropped);
    assert!(rig.calls().is_empty());
    assert_eq!(rig.profile_state(&kept.id).0, ProfileState::Kept, "a kept profile stays kept");
    rig.finish();
}

#[test]
fn a_kept_fan_setting_the_loop_finds_gone_after_a_waking_is_applied_again() {
    let rig = rig("again-loop");
    let clock = rig.suspend_clock();
    rig.kept(curve());
    clock.fetch_add(5 * SECOND, Ordering::SeqCst);
    rig.fans.set_all(DRIVER, 40);
    let lines = rig.step(Some(60), 1);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].ends_with("was found gone after the machine woke from sleep, and was applied again"));
    // Applied again at the curve's speed for the apply's sample (55 C).
    assert_eq!(rig.fans.now(), [(MANUAL, 49), (MANUAL, 49)]);
    rig.finish();
}

#[test]
fn a_fan_setting_applied_by_hand_is_never_applied_again() {
    let rig = rig("again-by-hand");
    let clock = rig.suspend_clock();
    rig.apply(fans(fixed(60))).unwrap();
    clock.fetch_add(60 * SECOND, Ordering::SeqCst);
    rig.fans.set_all(DRIVER, 40);
    rig.calls();
    let dropped = rig.engine.check_applied();
    assert_eq!(dropped.len(), 1);
    assert!(rig.calls().is_empty());
    assert_eq!(rig.state().status, TuningStatus::None);
    rig.finish();
}

#[test]
fn a_profile_on_trial_is_not_applied_again_and_has_failed() {
    let rig = rig("again-on-trial");
    let clock = rig.suspend_clock();
    let profile = rig.save("Trial", fans(fixed(60))).unwrap();
    rig.engine.apply_profile(&id(), &profile.id, crate::ApplyLevel::Tune).unwrap();
    clock.fetch_add(60 * SECOND, Ordering::SeqCst);
    rig.fans.set_all(DRIVER, 40);
    rig.calls();
    assert_eq!(rig.engine.check_applied().len(), 1);
    assert!(rig.calls().is_empty());
    assert_eq!(rig.profile_state(&profile.id), (ProfileState::Failed, Some(DROPPED_ON_TRIAL.to_owned())));
    rig.finish();
}

#[test]
fn a_fan_setting_gone_without_a_waking_or_a_restart_is_dropped_even_when_kept() {
    let rig = rig("again-neither");
    let clock = rig.suspend_clock();
    rig.kept(fixed(60));
    // Less than a second: the two clocks' jitter, no waking.
    clock.fetch_add(SECOND / 2, Ordering::SeqCst);
    rig.fans.set_all(DRIVER, 40);
    rig.calls();
    assert_eq!(rig.engine.check_applied().len(), 1);
    assert!(rig.calls().is_empty());
    rig.finish();
}

#[test]
fn after_an_adapter_restart_the_next_engine_applies_a_kept_fan_setting_again() {
    let rig = rig("again-restart");
    let kept = rig.kept(fixed(60));
    // The adapter restarts: the engine closes, and the next one is built
    // while it still serves, over the same folder: it shares the journal.
    rig.engine.close_hardware(Duration::from_secs(1));
    let next = engine_in(&rig.dir, &rig.controls, &rig.fans);
    assert_eq!(next.tuning_state(&id()).status, TuningStatus::Applied, "the same entry");
    rig.fans.set_all(DRIVER, 40);
    rig.calls();
    assert!(rig.engine.check_applied().is_empty(), "the closed engine reads nothing");
    let (dropped, lines) = next.check_applied_logged();
    assert!(dropped.is_empty());
    assert_eq!(
        lines,
        ["fans of GPU g0: fan control set to fixed 60 % was found gone after the graphics adapter \
          came back from a restart, and was applied again"]
    );
    assert_eq!(rig.calls(), [(0, Some(60)), (1, Some(60))]);
    assert_eq!(next.tuning_state(&id()).profile.as_deref(), Some(kept.id.as_str()));
    // The loop goes on in the next engine.
    assert_eq!(next.fan_sample(&id(), &sample(Some(83), 1)).lines.len(), 1);
    assert_eq!(rig.fans.speed_writes(), [100]);
    next.revert(&id()).unwrap();
    drop(next);
    rig.finish();
}

#[test]
fn a_fan_setting_applied_again_that_fails_is_dropped_with_both_reasons() {
    let rig = rig("again-fails");
    let clock = rig.suspend_clock();
    let kept = rig.kept(fixed(60));
    clock.fetch_add(60 * SECOND, Ordering::SeqCst);
    rig.fans.set_all(DRIVER, 40);
    let _ = rig.fans.clone().with_driver(FanDriver::Ignores);
    let (dropped, lines) = rig.engine.check_applied_logged();
    assert!(dropped.is_empty());
    let incident = rig.state().last_incident.unwrap();
    assert_eq!(lines, [format!("tuning: what was applied to GPU g0 is gone: {}", incident.detail)]);
    assert_eq!(incident.kind, IncidentKind::Dropped);
    assert!(
        incident.detail.starts_with(
            "fan control reads automatic where fixed 60 % was applied: the driver was reset or \
             another program changed it; it was applied again because the machine woke from \
             sleep, and that failed: fan control was written as fixed 60 % but reads back as \
             automatic"
        ),
        "{}",
        incident.detail
    );
    assert_eq!(rig.state().status, TuningStatus::None);
    assert_eq!(rig.profile_state(&kept.id).0, ProfileState::Kept);
    rig.finish();
}

#[test]
fn the_fake_fans_fail_as_a_test_asks() {
    // A count that cannot be read: the control is unavailable, and the
    // loop's write is refused before any fan is touched.
    let rig = rig_over("fake-count", FakeFans::new(2).count_fails(GpuError::other("no count")));
    assert!(matches!(rig.control().state, gt_core::CapabilityState::Unavailable { .. }));
    assert_eq!(rig.fans.set_speed(50).unwrap_err().to_string(), GpuError::other("no count").to_string());
    assert!(rig.fans.calls().is_empty());
    rig.finish();
    // A give-back that fails for one fan still reaches the other.
    let handle = FakeFans::new(2);
    handle.set_all(MANUAL, 60);
    handle.fail_give_back(0, GpuError::other("refused"));
    let error = handle.write(FanSetting::Automatic).unwrap_err();
    assert!(error.to_string().contains("giving fan 0 back to the driver failed"), "{error}");
    assert_eq!(handle.now(), [(MANUAL, 60), (DRIVER, 60)]);
    // A read that fails, until it is cleared.
    handle.fail_reads(Some(GpuError::other("unread")));
    assert!(handle.read().is_err());
    handle.fail_reads(None);
    assert!(handle.read().is_ok());
    // Outside the range: refused, nothing touched.
    assert!(handle.set_speed(101).is_err());
    assert_eq!(handle.calls().len(), 2);
}
