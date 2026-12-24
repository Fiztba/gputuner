//! A search the user stops, and goes on with below the value it was at.

use super::*;

/// What is kept of the last search: the value, and whether it was stopped.
fn left(rig: &Rig) -> Option<(i32, bool)> {
    rig.engine.search_state().left.map(|left| (left.offset_khz / MHZ, left.stopped))
}

/// Works, until the user stops it in the first step for which `when` holds.
fn stopped_when(when: impl Fn(TestKind, i32, u64) -> bool) -> impl Fn(TestKind, i32, u64) -> Does {
    let limit = limited(150, 20, Does::Resets);
    move |kind, offset, at| if when(kind, offset, at) { Does::IsStopped } else { limit(kind, offset, at) }
}

/// Works, but for the 30th second with the clock raised by `value`.
fn once(value: i32, does: Does) -> impl Fn(TestKind, i32, u64) -> Does {
    move |_, offset, at| if (offset, at) == (value, 30) { does } else { Does::Works }
}

#[test]
fn one_stopped_at_a_value_can_be_gone_on_with_below_it() {
    type When = fn(TestKind, i32, u64) -> bool;
    let cases: [(&str, When, i32, i32); 4] = [
        ("climbing", |kind, offset, at| (kind, offset, at) == (TestKind::Check, 120, 30), 120, 60),
        ("proving", |kind, _, at| kind == TestKind::Stability && at == 900, 90, 60),
        ("comparing", |kind, offset, at| kind == TestKind::Comparison && offset == 90 && at > 60, 90, 60),
        ("comparing-own", |kind, offset, at| kind == TestKind::Comparison && offset == 0 && at > 60, 90, 60),
    ];
    for (name, when, at, below) in cases {
        let mut rig = Rig::new(&format!("search-stopped-{name}"));
        let mine = rig.with_a_profile();
        let result = rig.search(&stopped_when(when));
        assert_eq!(result.outcome, SearchOutcome::Stopped, "{name}: {}", result.detail);
        // Everything is as it was, and nothing is held against the value yet.
        assert_eq!(rig.hw.holds(), (45, 150), "{name}");
        assert_eq!(rig.engine.tuning_state(&id()).profile, Some(mine.id), "{name}");
        assert!(result.failures.iter().all(|failure| failure.fault != SearchFault::Stopped), "{name}");
        assert_eq!((left(&rig), rig.engine.search_state().last), (Some((at, true)), None), "{name}");

        // The service starts again meanwhile, and so does Windows.
        let (rig, _) = rig.restarted(MONDAY);
        assert_eq!(left(&rig), Some((at, true)), "{name}");
        let (mut rig, _) = rig.restarted(TUESDAY);
        assert_eq!(left(&rig), Some((at, true)), "{name}");

        // On, below it: warm first, then the proof.
        let (search, _) = rig.try_begin(true).unwrap();
        assert_eq!(left(&rig), None, "{name}");
        let result = rig.went(search, &|_, _, _| Does::Works);
        assert_eq!(result.offset_khz, Some(below * MHZ), "{name}: {}", result.detail);
        assert_eq!(rig.tried(TestKind::Check), [0], "{name}");
        let failure = result.failures.last().unwrap();
        assert_eq!((failure.offset_khz, failure.fault), (at * MHZ, SearchFault::Stopped), "{name}");
        // Now it counts for later searches too.
        rig.engine.revert(&id()).unwrap();
        let again = rig.search(&limited(210, 5, Does::Wrong));
        assert_eq!(again.offset_khz, Some(150 * MHZ), "{name}: {}", again.detail);
        assert_eq!(again.failed_before.map(|one| one.offset_khz), Some(at * MHZ), "{name}");
        rig.finish();
    }
}

#[test]
fn nothing_is_kept_where_nothing_lower_could_be_tried() {
    let cases = [("own", 0), ("first", 30), ("second", 60)];
    for (name, at) in cases {
        let mut rig = Rig::new(&format!("search-stopped-low-{name}"));
        let result = rig.search(&stopped_when(|_, offset, second| (offset, second) == (at, 30)));
        assert_eq!(result.outcome, SearchOutcome::Stopped);
        assert_eq!(rig.engine.search_state(), Default::default(), "{name}");
        assert!(matches!(rig.try_begin(true), Err(SearchError::NotAvailable(_))), "{name}");
        rig.finish();
    }
}

#[test]
fn what_is_discarded_after_a_stop_is_held_against_nothing() {
    let mut rig = Rig::new("search-stopped-discarded");
    rig.search(&stopped_when(|_, offset, second| (offset, second) == (90, 30)));
    assert_eq!(left(&rig), Some((90, true)));
    rig.engine.discard_search().unwrap();
    assert_eq!(rig.engine.search_state(), Default::default());
    let result = rig.search(&limited(150, 20, Does::Wrong));
    assert_eq!((result.offset_khz, result.failed_before), (Some(90 * MHZ), None));
    // A new search takes the place of one that was stopped.
    rig.engine.revert(&id()).unwrap();
    rig.search(&stopped_when(|_, offset, second| (offset, second) == (120, 30)));
    assert_eq!(left(&rig), Some((120, true)));
    rig.begin();
    assert_eq!(left(&rig), None);
    rig.finish();
}

#[test]
fn stopped_while_it_warms_up_again_it_stays_as_it_was() {
    let mut rig = Rig::new("search-stopped-warming");
    rig.search(&stopped_when(|_, offset, second| (offset, second) == (120, 30)));
    for _ in 0..2 {
        let (search, _) = rig.try_begin(true).unwrap();
        let result = rig.went(search, &|_, _, at| if at == 100 { Does::IsStopped } else { Does::Works });
        assert_eq!((result.outcome, left(&rig)), (SearchOutcome::Stopped, Some((120, true))));
    }
    // Before its first step as well.
    let (search, _) = rig.try_begin(true).unwrap();
    rig.engine.cancel_search("me").unwrap();
    assert!(matches!(rig.engine.next_search_step(search).unwrap().0, SearchStep::Done { .. }));
    assert_eq!(left(&rig), Some((120, true)));
    // Stopped again further down, it is about that value.
    let (search, _) = rig.try_begin(true).unwrap();
    let result = rig.went(search, &stopped_when(|_, offset, at| (offset, at) == (60, 900)));
    assert_eq!((result.outcome, left(&rig)), (SearchOutcome::Stopped, Some((60, true))));
    let (search, _) = rig.try_begin(true).unwrap();
    let result = rig.went(search, &|_, _, _| Does::Works);
    assert_eq!((result.offset_khz, result.failures.len()), (Some(30 * MHZ), 2), "{}", result.detail);
    rig.finish();
}

#[test]
fn one_the_machine_went_down_under_is_still_that_when_it_is_stopped_in_the_warm_up() {
    let mut rig = Rig::new("search-stopped-down");
    down(&mut rig, |kind, offset, _| kind == TestKind::Check && offset == 120);
    let (mut rig, _) = rig.restarted(TUESDAY);
    assert_eq!(left(&rig), Some((120, false)));
    let (search, _) = rig.try_begin(true).unwrap();
    let result = rig.went(search, &|_, _, at| if at == 100 { Does::IsStopped } else { Does::Works });
    assert_eq!((result.outcome, left(&rig)), (SearchOutcome::Stopped, Some((120, false))));
    rig.finish();
}

#[test]
fn stopped_between_two_steps_it_is_about_the_last_value_that_was_tried() {
    // The value held, and the next was not begun.
    let mut rig = Rig::new("search-stopped-between");
    let search = rig.begin();
    for expected in [0, 30, 60, 90] {
        let SearchStep::Test { id, kind, seconds, .. } = rig.engine.next_search_step(search).unwrap().0 else {
            panic!("a test")
        };
        assert_eq!(rig.raised(), expected);
        assert!(rig.test(id, kind, u64::from(seconds), &|_, _, _| Does::Works));
    }
    rig.engine.cancel_search("me").unwrap();
    assert_eq!((left(&rig), rig.raised()), (Some((90, true)), 0));
    rig.finish();

    // It failed by itself, and the driver is waited for.
    let mut rig = Rig::new("search-stopped-waiting");
    let search = rig.begin();
    loop {
        let SearchStep::Test { id, kind, seconds, .. } = rig.engine.next_search_step(search).unwrap().0 else {
            panic!("a test")
        };
        let value = rig.raised();
        assert!(rig.test(id, kind, u64::from(seconds), &limited(120, 20, Does::Resets)));
        if value == 120 {
            break;
        }
    }
    rig.engine.cancel_search("me").unwrap();
    assert!(rig.engine.search_wants_driver_anew());
    rig.open_anew();
    let result = rig.went(search, &|_, _, _| Does::Works);
    assert_eq!((result.outcome, result.failures.len()), (SearchOutcome::Stopped, 1));
    assert_eq!(left(&rig), Some((120, true)));
    let (search, _) = rig.try_begin(true).unwrap();
    let result = rig.went(search, &|_, _, _| Does::Works);
    // It failed once, not twice.
    assert_eq!((result.offset_khz, result.failures.len()), (Some(60 * MHZ), 1), "{}", result.detail);
    rig.finish();
}

#[test]
fn a_put_back_and_any_other_end_keep_nothing() {
    let mut rig = Rig::new("search-stopped-put-back");
    rig.with_a_profile();
    let meddled = rig.search(&once(120, Does::IsMeddledWith));
    assert_eq!((meddled.outcome, left(&rig)), (SearchOutcome::Ended, None));

    let search = rig.begin();
    let came = rig.run(search, &once(120, Does::EndsHere));
    assert!(matches!(came, Came::Away));
    assert_eq!(rig.hw.holds().0, 120);
    rig.engine.revert(&id()).unwrap();
    assert_eq!((rig.engine.search_under_way(), rig.engine.search_state()), (false, Default::default()));
    rig.finish();
}

#[test]
fn the_other_goals_go_on_as_what_they_were() {
    let mut rig = Rig::new("search-stopped-memory");
    (rig.goal, rig.speed) = (SearchGoal::Memory, 1_000);
    rig.search(&once(500, Does::IsStopped));
    let kept = rig.engine.search_state().left.unwrap();
    assert_eq!((kept.goal, kept.offset_khz, kept.stopped), (SearchGoal::Memory, 500 * MHZ, true));
    assert_eq!(rig.hw.memory(), 0);
    // Not as a search for something else.
    rig.goal = SearchGoal::Faster;
    assert!(matches!(rig.try_begin(true), Err(SearchError::NotAvailable(_))));
    rig.goal = SearchGoal::Memory;
    let (search, _) = rig.try_begin(true).unwrap();
    let result = rig.went(search, &|_, _, _| Does::Works);
    assert_eq!(result.offset_khz, Some(300 * MHZ), "{}", result.detail);
    rig.finish();
}
