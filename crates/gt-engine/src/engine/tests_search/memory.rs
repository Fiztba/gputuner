//! A search for the memory clock, on a simulated GPU whose memory follows its
//! clock, or corrects its errors from some clock on.

use super::*;

/// 534 GB/s at the GPU's own clock of 9000 MHz.
pub(super) fn follows_its_clock(offset: i32) -> Option<u64> {
    Some((534e9 * (1.0 + f64::from(offset) / 9_000.0)) as u64)
}

/// The same, but from 500 MHz on ever more of it arrives wrong and is sent
/// again.
fn corrects_its_errors(offset: i32) -> Option<u64> {
    let twice = 0.001 * 2f64.powf(f64::from(offset - 500) / 50.0);
    follows_its_clock(offset).map(|speed| (speed as f64 * (1.0 - twice)) as u64)
}

fn rig(name: &str) -> Rig {
    let mut rig = Rig::new(name);
    // Not a full percent faster, and slower with more for the memory.
    (rig.goal, rig.speed) = (SearchGoal::Memory, 1_000);
    rig
}

#[test]
fn the_memory_is_searched_beside_a_core_clock_that_stays() {
    let mut rig = rig("memory-found");
    let mine = rig.with_a_profile();
    rig.speed = 994;
    let result = rig.search(&limited(700, 20, Does::Resets));
    assert_eq!(result.outcome, SearchOutcome::Found, "{}", result.detail);
    assert_eq!((result.goal, result.offset_khz), (SearchGoal::Memory, Some(500 * MHZ)));
    assert_eq!(
        result.detail,
        "+500 MHz held for 20 min; its memory is 5.6 % faster than at the GPU's own settings; at full \
         load it is 0.6 % slower"
    );
    assert_eq!(rig.tried(TestKind::Check), [0, 100, 200, 300, 400, 500, 600, 700, 0]);
    assert_eq!((rig.tried(TestKind::Stability), rig.tried(TestKind::Comparison)), (vec![500], vec![500]));
    let [failure] = &result.failures[..] else { panic!("{:?}", result.failures) };
    assert_eq!((failure.offset_khz, failure.fault), (700 * MHZ, SearchFault::Reset));

    // Everything beside it is as it was, and in the profile.
    assert_eq!((rig.hw.memory(), rig.hw.holds()), (500, (45, 150)));
    let tuned = rig.profile("Auto-tuned memory");
    assert_eq!((result.profile.as_ref(), tuned.state), (Some(&tuned.id), ProfileState::OnTrial));
    assert_eq!(tuned.values, TuningValues { memory_clock_offset_khz: Some(500 * MHZ), ..mine.values });
    let passed = tuned.tests.stability.clone().unwrap();
    assert_eq!((passed.outcome, passed.figures.lasted_s), (TestOutcome::Passed, 1200));
    assert!(tuned.tests.comparison.clone().unwrap().comparison.unwrap().memory.clear);
    assert_eq!(rig.profile("Mine").state, ProfileState::Kept);
    rig.engine.keep(&id()).unwrap();

    // From there the core clock can be searched, and the memory stays.
    (rig.goal, rig.speed) = (SearchGoal::Faster, 1_020);
    let core = rig.search(&limited(150, 20, Does::Resets));
    assert_eq!(core.offset_khz, Some(90 * MHZ), "{}", core.detail);
    assert_eq!((rig.hw.memory(), rig.hw.holds()), (500, (90, 150)));
    rig.finish();
}

#[test]
fn a_memory_that_corrects_its_errors_is_searched_without_a_failure() {
    let mut rig = rig("memory-corrects");
    rig.memory = corrects_its_errors;
    let result = rig.search(&limited(900, 20, Does::Resets));
    assert_eq!((result.outcome, result.offset_khz), (SearchOutcome::Found, Some(500 * MHZ)), "{}", result.detail);
    assert_eq!(rig.tried(TestKind::Check).last(), Some(&800), "it is slower there than at 600");
    assert!(result.failures.is_empty());
    let values = rig.profile("Auto-tuned memory").values;
    assert_eq!(values, TuningValues { memory_clock_offset_khz: Some(500 * MHZ), ..TuningValues::default() });
    rig.finish();
}

#[test]
fn what_the_way_up_has_shown_is_said() {
    let rig = rig("memory-says");
    let search = rig.begin();
    let (mut gains, mut speeds) = (Vec::new(), Vec::new());
    for _ in 0..3 {
        let SearchStep::Test { id, work, seconds, .. } = rig.engine.next_search_step(search).unwrap().0 else {
            panic!("a test");
        };
        assert_eq!(work, LoadWork::Memory);
        for at in 0..u64::from(seconds.min(301)) {
            rig.second();
            rig.engine.report_test(id, "memory", at, None).unwrap();
            let sample = TelemetrySample { gpu_util_percent: Some(100), ..TelemetrySample::empty(0) };
            rig.engine.test_sample(&SampleEvent::Gpu { gpu: super::id(), sample });
        }
        speeds.extend(rig.end(id, LoadEnd::Clean, None).into_iter().filter(|line| line.contains("GB/s")));
        let run = rig.engine.search_state().run.unwrap();
        gains.push((run.held_khz, run.memory_gain_hundredths));
    }
    assert_eq!(gains, [(None, None), (Some(100 * MHZ), Some(111)), (Some(200 * MHZ), Some(222))]);
    let says = [("534.0", 0), ("539.9", 100), ("545.9", 200)];
    let says = says.map(|(speed, offset)| format!("search: the memory ran at {speed} GB/s with +{offset} MHz"));
    assert_eq!(speeds, says);
    rig.engine.cancel_search("me").unwrap();
    rig.finish();
}

#[test]
fn a_reset_that_only_the_service_sees_fails_the_value() {
    let mut rig = rig("memory-unsaid");
    // The curve was never touched: that the memory clock is gone tells it.
    let result = rig.search(&limited(400, 20, Does::ResetsUnsaid));
    assert_eq!((result.outcome, result.offset_khz), (SearchOutcome::Found, Some(200 * MHZ)), "{}", result.detail);
    assert_eq!(result.failures[0].fault, SearchFault::Reset);
    assert_eq!((rig.hw.memory(), rig.hw.holds()), (200, (0, 175)));
    rig.finish();
}

#[test]
fn a_gpu_whose_curve_cannot_be_changed_has_its_memory_searched_all_the_same() {
    let mut rig = rig("memory-no-curve");
    rig.hw.has_curve = false;
    rig.engine = rig.hw.engine(MONDAY);
    let result = rig.search(&limited(400, 20, Does::Resets));
    assert_eq!((result.outcome, result.offset_khz), (SearchOutcome::Found, Some(200 * MHZ)), "{}", result.detail);
    rig.goal = SearchGoal::Faster;
    let refused = rig.try_begin(false).unwrap_err().to_string();
    assert!(refused.starts_with("the core clock of this GPU cannot be changed"), "{refused}");
    rig.finish();
}

#[test]
fn what_makes_the_memory_no_faster_is_not_offered() {
    let mut rig = rig("memory-nothing");
    let mine = rig.with_a_profile();
    rig.memory = |_| Some(534_000_000_000);
    let result = rig.search(&|_, _, _| Does::Works);
    assert_eq!(result.outcome, SearchOutcome::Nothing);
    assert_eq!(result.detail, "a higher memory clock does not make this GPU's memory faster");
    assert_eq!(rig.tried(TestKind::Check), [0, 100, 200]);
    assert_eq!((rig.hw.memory(), rig.hw.holds()), (0, (45, 150)));
    assert_eq!(rig.engine.tuning_state(&id()).profile, Some(mine.id));

    rig.memory = |_| None;
    let result = rig.search(&|_, _, _| Does::Works);
    assert_eq!(result.outcome, SearchOutcome::Ended);
    assert_eq!(result.detail, "how fast this GPU's memory is could not be measured");
    rig.finish();
}

#[test]
fn what_is_applied_already_has_to_hold_by_itself() {
    let mut rig = rig("memory-core-fails");
    let mine = rig.with_a_profile();
    let result = rig.search(&limited(0, 200, Does::Resets));
    assert_eq!(result.outcome, SearchOutcome::Ended);
    let says = "what was applied already failed, before the memory clock was raised: the GPU stopped answering";
    assert!(result.detail.starts_with(says), "{}", result.detail);
    assert_eq!(rig.engine.tuning_state(&id()).profile, Some(mine.id));
    // With nothing applied it is the GPU.
    rig.engine.revert(&id()).unwrap();
    let result = rig.search(&limited(0, 200, Does::Wrong));
    assert_eq!(result.outcome, SearchOutcome::OwnErrors);
    rig.finish();
}

#[test]
fn a_memory_clock_that_is_applied_is_searched_anew_and_another_programs_refused() {
    let mut rig = rig("memory-before");
    let mine = TuningValues { memory_clock_offset_khz: Some(300 * MHZ), ..TuningValues::default() };
    rig.engine.apply(&id(), &mine, ApplyLevel::Tune).unwrap();
    let stopped = rig.search(&|kind, _, at| {
        if kind == TestKind::Stability && at == 30 { Does::IsStopped } else { Does::Works }
    });
    assert_eq!((stopped.outcome, rig.hw.memory()), (SearchOutcome::Stopped, 300));
    // The whole range, and nothing failed.
    assert_eq!((rig.tried(TestKind::Check)[0], rig.tried(TestKind::Stability)), (0, vec![3000]));

    rig.engine.revert(&id()).unwrap();
    rig.hw.controls.mem_clock().set_current(500_000);
    let refused = rig.try_begin(false).unwrap_err().to_string();
    assert!(refused.starts_with("another program has changed the memory clock by +500 MHz"), "{refused}");
    // Also below one of this app's own.
    rig.engine.apply(&id(), &mine, ApplyLevel::Tune).unwrap();
    assert_eq!(rig.try_begin(false).unwrap_err().to_string(), refused);
    // It is nothing to a search for the core clock.
    rig.goal = SearchGoal::Faster;
    rig.try_begin(false).unwrap();
    rig.engine.cancel_search("me").unwrap();
    rig.finish();
}

#[test]
fn a_machine_that_went_down_under_a_memory_clock_can_be_gone_on_with() {
    let mut rig = rig("memory-down");
    down(&mut rig, |_, offset, at| offset == 400 && at == 30);
    let (mut rig, _) = rig.restarted(TUESDAY);
    let left = rig.engine.search_state().left.unwrap();
    assert_eq!((left.goal, left.offset_khz), (SearchGoal::Memory, 400 * MHZ));
    assert_eq!(rig.hw.memory(), 0);
    let search = rig.try_begin(true).unwrap().0;
    let result = rig.went(search, &|_, _, _| Does::Works);
    assert_eq!((result.outcome, result.offset_khz), (SearchOutcome::Found, Some(200 * MHZ)), "{}", result.detail);
    // It is named when a later search finds more than that.
    rig.engine.revert(&id()).unwrap();
    let again = rig.search(&limited(700, 5, Does::Wrong));
    let before = again.failed_before.expect("a caution");
    assert_eq!((again.offset_khz, before.offset_khz), (Some(500 * MHZ), 400 * MHZ));
    rig.finish();
}

#[test]
fn a_search_an_earlier_build_stored_is_read_in_the_scale_of_the_clock() {
    // The file as it is, had its values been written by a build of version 1.
    let earlier = |rig: &Rig| {
        let mut stored = serde_json::to_value(rig.on_disk()).unwrap();
        assert_eq!(stored["version"], 2);
        stored["version"] = serde_json::json!(1);
        std::fs::write(rig.hw.dir.join(file::SEARCH_FILE), stored.to_string()).unwrap();
    };
    let mut rig = rig("memory-earlier");
    rig.search(&limited(700, 20, Does::Resets));
    earlier(&rig);
    let (mut rig, _) = rig.restarted(TUESDAY);
    let last = rig.engine.search_state().last.unwrap();
    assert_eq!((last.offset_khz, last.failures[0].offset_khz), (Some(250 * MHZ), 350 * MHZ));
    assert!(last.detail.starts_with("+250 MHz held for 20 min"), "{}", last.detail);

    // One that was stopped, and is gone on with below that.
    rig.search(&|_, offset, at| if (offset, at) == (600, 30) { Does::IsStopped } else { Does::Works });
    assert_eq!(rig.engine.search_state().left.unwrap().offset_khz, 600 * MHZ);
    earlier(&rig);
    let (mut rig, _) = rig.restarted(MONDAY);
    assert_eq!(rig.engine.search_state().left.unwrap().offset_khz, 300 * MHZ);
    let search = rig.try_begin(true).unwrap().0;
    let result = rig.went(search, &|_, _, _| Does::Works);
    // In steps that are half as wide too.
    assert_eq!(result.offset_khz, Some(200 * MHZ), "{}", result.detail);
    assert_eq!(result.failures[0].offset_khz, 300 * MHZ);

    // One for the core clock is left as it is.
    rig.engine.revert(&id()).unwrap();
    (rig.goal, rig.speed) = (SearchGoal::Faster, 1_020);
    let core = rig.search(&limited(150, 20, Does::Resets));
    earlier(&rig);
    let (rig, _) = rig.restarted(TUESDAY);
    assert_eq!(rig.engine.search_state().last, Some(core));
    rig.finish();
}
