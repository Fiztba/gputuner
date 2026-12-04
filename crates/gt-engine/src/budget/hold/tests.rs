//! The guard's hold, reading by reading (rules 14 to 19). A reading a
//! second; nothing here touches anything.

use super::*;

/// Where the steady clock stands at the first reading, in seconds.
const FROM_S: u64 = 10_000;

fn held(class: usize, mhz: u32) -> ClassHold {
    ClassHold { class, mhz, kind: None }
}

fn set(class: usize, mhz: u32) -> CpuLimit {
    CpuLimit { class, mhz: Some(mhz) }
}

fn go(class: usize) -> CpuLimit {
    CpuLimit { class, mhz: None }
}

fn begins(sign: DrainSign) -> SignNow {
    SignNow { begins: Some(sign), shows: true, lasts: true }
}

const SHOWS: SignNow = SignNow { begins: None, shows: true, lasts: true };
const LASTS_UNSHOWN: SignNow = SignNow { begins: None, shows: false, lasts: true };
const OVER: SignNow = SignNow { begins: None, shows: false, lasts: false };

/// A hold fed one reading a second: two groups (class 1 up to 5400 MHz,
/// class 0 up to 4000 MHz), no user limits, and speeds the test sets.
struct Rig {
    hold: Hold,
    second: u64,
    groups: Vec<Group>,
    limits: ClassLimits,
    speeds: Option<ClassSpeeds>,
}

impl Rig {
    fn new() -> Self {
        Self {
            hold: Hold::new(),
            second: 0,
            groups: vec![Group { class: 1, top_mhz: 5_400, kind: None }, Group { class: 0, top_mhz: 4_000, kind: None }],
            limits: [None; 3],
            speeds: Some([Some(3_412), Some(4_387), None]),
        }
    }

    fn steady_ms(&self) -> u64 {
        (FROM_S + self.second) * 1_000
    }

    fn feed_with(&mut self, sign: SignNow, proof: bool) -> HoldAnswer {
        self.second += 1;
        let groups = self.groups.clone();
        self.hold.feed(&HoldReading {
            steady_ms: self.steady_ms(),
            sign,
            proof,
            groups: &groups,
            limits: self.limits,
            speeds: self.speeds,
        })
    }

    fn feed(&mut self, sign: SignNow) -> HoldAnswer {
        self.feed_with(sign, false)
    }

    /// Quiet readings until (and with) the one that writes something.
    fn until_write(&mut self) -> (u64, HoldAnswer) {
        for _ in 0..2_000 {
            let answer = self.feed(OVER);
            if !answer.write.is_empty() || answer.ended {
                return (self.second, answer);
            }
        }
        panic!("nothing was written")
    }
}

#[test]
fn the_pinned_numbers() {
    assert_eq!(
        (HOLD_STEP_MHZ, HOLD_FLOOR_MHZ, HOLD_STAY_SECONDS, HOLD_RISE_MHZ, HOLD_RISE_SECONDS),
        (200, 1_000, 60, 100, 5)
    );
    assert_eq!((HOLD_FORGET_SECONDS, SPEED_SAMPLES), (600, 3));
    assert_eq!(doubled_stay_s(60), 120);
    assert_eq!(doubled_stay_s(960), 960, "the wait doubles to 960 s at most");
}

#[test]
fn a_whole_hold_steps_down_stays_and_rises_back_bullet_by_bullet() {
    let mut rig = Rig::new();
    assert!(rig.feed(OVER).write.is_empty(), "no sign, nothing written");
    assert_eq!(rig.hold.status(), None);

    // The first sign: each group at its speed rounded down, less 200.
    let answer = rig.feed(begins(DrainSign::Sag));
    assert_eq!(answer.began, Some(DrainSign::Sag));
    assert_eq!(rig.hold.holds(), [held(1, 4_100), held(0, 3_200)]);
    assert_eq!(answer.write, [set(0, 3_200), set(1, 4_100)]);
    assert_eq!(rig.hold.status(), Some(GuardStatus::SteppingDown));

    // A reading that shows the sign steps every hold down by 200.
    let answer = rig.feed(SHOWS);
    assert_eq!(answer.write, [set(0, 3_000), set(1, 3_900)]);
    // One that does not show it, while it lasts, steps nothing.
    assert!(rig.feed(LASTS_UNSHOWN).write.is_empty());
    assert_eq!(rig.hold.lowest(), [held(1, 3_900), held(0, 3_000)]);

    // The sign ended: the hold stays 60 s.
    let answer = rig.feed(OVER);
    assert!(answer.write.is_empty());
    assert_eq!(answer.lines, ["the sign has ended: the hold stays 60 s, then rises."]);
    assert_eq!(rig.hold.status(), Some(GuardStatus::Holding));
    let ended_at = rig.second;
    let view = rig.hold.view(rig.steady_ms(), 1_762_790_000_000).unwrap();
    assert_eq!((view.stay_s, view.rises_at_unix_s), (60, Some(1_762_790_060)));

    // The first rise comes at the end of the stay, then one every 5 s.
    let (second, answer) = rig.until_write();
    assert_eq!(second, ended_at + 60);
    assert_eq!(answer.write, [set(0, 3_100), set(1, 4_000)]);
    assert_eq!(rig.hold.status(), Some(GuardStatus::Rising));
    assert_eq!(rig.hold.view(rig.steady_ms(), 0).unwrap().rises_at_unix_s, None);
    let (second, answer) = rig.until_write();
    assert_eq!(second, ended_at + 65);
    assert_eq!(answer.write, [set(0, 3_200), set(1, 4_100)]);

    // Class 0 reaches its top (no user limit) at 4000 MHz and is let go.
    let mut let_go_at = None;
    while let_go_at.is_none() {
        let (second, answer) = rig.until_write();
        if answer.write.contains(&go(0)) {
            let_go_at = Some(second);
        }
    }
    assert_eq!(let_go_at, Some(ended_at + 60 + 9 * 5));
    // Class 1 at 5400 MHz, and the hold ends with it.
    let (second, answer) = loop {
        let (second, answer) = rig.until_write();
        if answer.ended {
            break (second, answer);
        }
    };
    assert_eq!(second, ended_at + 60 + 14 * 5);
    assert_eq!(answer.write, [go(1)]);
    assert_eq!(answer.lines, ["the hold has risen back to the user's limits and ends."]);
    assert!(!rig.hold.active());
    assert_eq!(rig.hold.status(), None);
}

#[test]
fn the_hold_begins_below_the_lower_of_the_users_limit_and_the_speed() {
    let start = |limit: Option<u32>, speeds: Option<ClassSpeeds>| {
        let mut rig = Rig::new();
        rig.groups = vec![Group { class: 0, top_mhz: 4_000, kind: None }];
        rig.limits = [limit, None, None];
        rig.speeds = speeds;
        rig.feed(begins(DrainSign::Discharging));
        rig.hold.holds().to_vec()
    };
    let speed = Some([Some(3_400), None, None]);
    assert_eq!(start(Some(3_000), speed), [held(0, 2_800)], "the limit below the speed");
    assert_eq!(start(Some(3_400), speed), [held(0, 3_200)], "the limit at the speed");
    assert_eq!(start(Some(5_000), speed), [held(0, 3_200)], "the limit above the speed");
    assert_eq!(start(None, None), [held(0, 3_800)], "no speed reading: the group's top");
    assert_eq!(start(Some(3_000), None), [held(0, 2_800)], "no speed: the limit");
    let slow = Some([Some(1_150), None, None]);
    assert_eq!(start(None, slow), [held(0, 1_000)], "never under the floor");
}

#[test]
fn the_speed_is_the_highest_of_the_last_three_readings() {
    let mut rig = Rig::new();
    rig.groups = vec![Group { class: 0, top_mhz: 4_000, kind: None }];
    for mhz in [3_900, 2_000, 2_500, 2_100] {
        rig.speeds = Some([Some(mhz), None, None]);
        rig.feed(OVER);
    }
    rig.speeds = Some([Some(1_500), None, None]);
    rig.feed(begins(DrainSign::Sag));
    // 3900 is four readings back: 2500 of the last three, less 200.
    assert_eq!(rig.hold.holds(), [held(0, 2_300)]);
}

#[test]
fn one_group_three_groups_and_none() {
    let mut rig = Rig::new();
    rig.groups = vec![Group { class: 0, top_mhz: 4_000, kind: None }];
    let answer = rig.feed(begins(DrainSign::Sag));
    assert_eq!(answer.write, [set(0, 3_200)]);

    let mut rig = Rig::new();
    rig.groups = vec![
        Group { class: 2, top_mhz: 5_800, kind: None },
        Group { class: 1, top_mhz: 5_400, kind: None },
        Group { class: 0, top_mhz: 4_000, kind: None },
    ];
    rig.speeds = Some([Some(3_400), Some(4_400), Some(5_100)]);
    let answer = rig.feed(begins(DrainSign::Sag));
    assert_eq!(answer.write, [set(0, 3_200), set(1, 4_200), set(2, 4_900)]);
    assert_eq!(rig.hold.holds(), [held(2, 4_900), held(1, 4_200), held(0, 3_200)]);

    // No group to hold: the drain is said, but no hold begins.
    let mut rig = Rig::new();
    rig.groups = Vec::new();
    let answer = rig.feed(begins(DrainSign::Sag));
    assert_eq!(answer.began, Some(DrainSign::Sag));
    assert!(answer.write.is_empty() && !answer.ended);
    assert!(!rig.hold.active());
}

#[test]
fn every_hold_stops_at_the_floor() {
    let mut rig = Rig::new();
    rig.speeds = Some([Some(1_500), Some(1_700), None]);
    rig.feed(begins(DrainSign::Sag));
    assert_eq!(rig.hold.holds(), [held(1, 1_500), held(0, 1_300)]);
    assert_eq!(rig.feed(SHOWS).write, [set(0, 1_100), set(1, 1_300)]);
    assert_eq!(rig.feed(SHOWS).write, [set(0, 1_000), set(1, 1_100)]);
    assert_eq!(rig.feed(SHOWS).write, [set(1, 1_000)]);
    assert!(rig.feed(SHOWS).write.is_empty(), "both at the floor: nothing more");
}

#[test]
fn a_change_of_the_users_limit_during_a_hold_is_where_it_rises_to() {
    let mut rig = Rig::new();
    rig.groups = vec![Group { class: 0, top_mhz: 4_000, kind: None }];
    rig.speeds = Some([Some(3_400), None, None]);
    rig.feed(begins(DrainSign::Sag));
    rig.feed(OVER);
    // The user lowers the limit to 3300 MHz while the hold stays at 3200.
    rig.limits = [Some(3_300), None, None];
    let (_, answer) = rig.until_write();
    assert_eq!(answer.write, [go(0)], "3300 reached: the group is let go to the user's limit");
    assert!(answer.ended);

    // Raised to 3500 MHz, it rises to the new limit.
    let mut rig = Rig::new();
    rig.groups = vec![Group { class: 0, top_mhz: 4_000, kind: None }];
    rig.speeds = Some([Some(3_400), None, None]);
    rig.feed(begins(DrainSign::Sag));
    rig.feed(OVER);
    rig.limits = [Some(3_500), None, None];
    let (_, answer) = rig.until_write();
    assert_eq!(answer.write, [set(0, 3_300)]);
    let (_, answer) = rig.until_write();
    assert_eq!(answer.write, [set(0, 3_400)]);
    let (_, answer) = rig.until_write();
    assert_eq!(answer.write, [go(0)]);
}

#[test]
fn the_watch_lets_classes_go_and_the_hold_ends_with_the_last() {
    let mut rig = Rig::new();
    rig.feed(begins(DrainSign::Sag));
    assert!(!rig.hold.drop_classes(&[1], rig.steady_ms()));
    assert_eq!(rig.hold.holds(), [held(0, 3_200)]);
    // A step after it holds only what is left.
    assert_eq!(rig.feed(SHOWS).write, [set(0, 3_000)]);
    assert!(rig.hold.drop_classes(&[0], rig.steady_ms()));
    assert!(!rig.hold.active());
    assert!(rig.feed(SHOWS).write.is_empty(), "nothing is written for classes the watch let go");
    // Without a hold, nothing to drop.
    assert!(!Hold::new().drop_classes(&[0], 0));
}

#[test]
fn ending_at_once_lets_every_held_class_go() {
    let mut rig = Rig::new();
    rig.feed(begins(DrainSign::Discharging));
    assert_eq!(rig.hold.end(rig.steady_ms()), [go(1), go(0)]);
    assert!(!rig.hold.active());
    assert!(rig.hold.end(rig.steady_ms()).is_empty(), "a second end writes nothing");
}

#[test]
fn a_proof_with_every_group_at_the_floor_asks_once_for_a_setting_aside() {
    let mut rig = Rig::new();
    rig.speeds = Some([Some(1_100), Some(1_300), None]);
    rig.feed(begins(DrainSign::Discharging));
    assert_eq!(rig.hold.holds(), [held(1, 1_100), held(0, 1_000)]);
    // One group above the floor: no.
    assert!(!rig.feed_with(LASTS_UNSHOWN, true).set_aside, "class 1 at 1100: not every group");
    rig.feed(SHOWS);
    assert!(rig.feed_with(SHOWS, true).set_aside, "every group at the floor, with a proof");
    assert!(!rig.feed_with(SHOWS, true).set_aside, "once for a hold");
    // At the floor without a proof: no.
    let mut rig = Rig::new();
    rig.speeds = Some([Some(1_100), Some(1_100), None]);
    rig.feed(begins(DrainSign::Sag));
    assert!(!rig.feed(SHOWS).set_aside);
    // A new hold may ask again.
    let mut rig = Rig::new();
    rig.speeds = Some([Some(1_100), Some(1_100), None]);
    rig.feed(begins(DrainSign::Discharging));
    assert!(rig.feed_with(SHOWS, true).set_aside);
    rig.hold.end(rig.steady_ms());
    rig.feed(begins(DrainSign::Discharging));
    assert!(rig.feed_with(SHOWS, true).set_aside);
}

#[test]
fn a_sign_that_returns_steps_down_from_where_it_is_and_doubles_the_wait() {
    let mut rig = Rig::new();
    rig.feed(begins(DrainSign::Sag));
    rig.feed(OVER);
    let (_, answer) = rig.until_write();
    assert_eq!(answer.write, [set(0, 3_300), set(1, 4_200)], "the first rise");
    // It returns while the hold rises.
    let answer = rig.feed(begins(DrainSign::Sag));
    assert!(answer.returned && answer.began.is_none());
    assert_eq!(answer.write, [set(0, 3_100), set(1, 4_000)]);
    assert_eq!(rig.hold.stay_s(), 120);
    assert_eq!(rig.hold.status(), Some(GuardStatus::SteppingDown));
    assert_eq!(
        answer.lines,
        ["the sign returned: the guard steps the CPU down again from where it was, and the wait is 120 s now."]
    );
    // The next stay is 120 s.
    rig.feed(OVER);
    let ended_at = rig.second;
    let (second, _) = rig.until_write();
    assert_eq!(second, ended_at + 120);
}

#[test]
fn a_group_let_go_while_rising_is_held_again_from_where_it_runs() {
    let mut rig = Rig::new();
    rig.groups = vec![Group { class: 1, top_mhz: 5_400, kind: None }, Group { class: 0, top_mhz: 3_400, kind: None }];
    rig.speeds = Some([Some(3_300), Some(4_300), None]);
    rig.feed(begins(DrainSign::Sag));
    rig.feed(OVER);
    // Class 0 from 3100: let go at 3400 after three rises.
    for _ in 0..3 {
        rig.until_write();
    }
    assert_eq!(rig.hold.holds(), [held(1, 4_400)]);
    let answer = rig.feed(begins(DrainSign::Sag));
    assert_eq!(answer.write, [set(0, 3_100), set(1, 4_200)]);
    assert_eq!(rig.hold.holds(), [held(1, 4_200), held(0, 3_100)]);
}

#[test]
fn the_doubled_wait_is_kept_inside_ten_minutes_and_forgotten_after() {
    // A hold whose sign returned once (120 s), then rose back and ended.
    let hold_then_end = |rig: &mut Rig| {
        rig.feed(begins(DrainSign::Sag));
        rig.feed(OVER);
        rig.feed(begins(DrainSign::Sag));
        assert_eq!(rig.hold.stay_s(), 120);
        rig.hold.end(rig.steady_ms());
    };
    let mut rig = Rig::new();
    hold_then_end(&mut rig);
    rig.second += 598;
    rig.feed(begins(DrainSign::Sag));
    assert_eq!(rig.hold.stay_s(), 120, "599 s after: kept");

    let mut rig = Rig::new();
    hold_then_end(&mut rig);
    rig.second += 599;
    rig.feed(begins(DrainSign::Sag));
    assert_eq!(rig.hold.stay_s(), 60, "600 s after: forgotten");
}

#[test]
fn a_hold_and_its_lowest_carry_what_each_group_is_called() {
    use gt_core::cpu_cap::CoreGroupKind::{Efficiency, Performance};
    let mut rig = Rig::new();
    rig.groups = vec![
        Group { class: 1, top_mhz: 5_400, kind: Some(Performance) },
        Group { class: 0, top_mhz: 3_400, kind: Some(Efficiency) },
    ];
    rig.speeds = Some([Some(3_300), Some(4_300), None]);
    rig.feed(begins(DrainSign::Sag));
    let both = [
        ClassHold { class: 1, mhz: 4_100, kind: Some(Performance) },
        ClassHold { class: 0, mhz: 3_100, kind: Some(Efficiency) },
    ];
    assert_eq!(rig.hold.holds(), both);
    assert_eq!(rig.hold.lowest(), both);

    // Class 0 is let go while rising, and held again by the next sign: still by its name.
    rig.feed(OVER);
    for _ in 0..3 {
        rig.until_write();
    }
    assert_eq!(rig.hold.holds().len(), 1);
    rig.feed(begins(DrainSign::Sag));
    assert_eq!(rig.hold.holds()[1], ClassHold { class: 0, mhz: 3_100, kind: Some(Efficiency) });
}
