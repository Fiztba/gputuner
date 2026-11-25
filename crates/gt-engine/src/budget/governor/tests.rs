//! The governor alone, reading by reading: each rule of "The clamp" with
//! draws the test chooses. Nothing here touches a power plan.

use gt_core::budget::{ClampStatus, CLAMP_BAND_MW};
use gt_core::cpu_cap::CPU_CAP_FLOOR_MHZ;

use super::*;

/// The allowance of these tests: 330 W less a reserve of 31 W.
pub(super) const ALLOWANCE: u32 = 299_000;
/// The search's start on a processor whose nominal frequency is 2200 MHz.
pub(super) const START: u32 = 4_400;

/// A governor with a clock, and the cap the control holds for it, which
/// follows every action as a cap control that never fails would.
pub(super) struct Rig {
    pub gov: Governor,
    pub now_ms: u64,
    pub held: Option<u32>,
    pub highest: Option<u32>,
    pub allowance: Result<u32, String>,
    /// Every action other than `Leave`, with the second it was asked in.
    pub actions: Vec<(u64, Action)>,
    pub lines: Vec<String>,
}

pub(super) fn gpu(draw: u32, limit: u32) -> GpuDraw {
    GpuDraw { draw_mw: Some(draw), limit_mw: Some(limit) }
}

impl Rig {
    pub(super) fn new() -> Self {
        Self {
            gov: Governor::new(),
            now_ms: 1_764_050_000_000,
            held: None,
            highest: None,
            allowance: Ok(ALLOWANCE),
            actions: Vec::new(),
            lines: Vec::new(),
        }
    }

    pub(super) fn second(&self) -> u64 {
        (self.now_ms - 1_764_050_000_000) / 1_000
    }

    /// One reading on mains with the package drawing `cpu` and one GPU
    /// drawing `gpu` under a limit of 175 W; the action is carried out.
    pub(super) fn on_mains(&mut self, cpu: u32, gpu_mw: u32) -> Action {
        self.feed(Some(true), Some(cpu), vec![gpu(gpu_mw, 175_000)])
    }

    /// One reading as given; the action is carried out, and the clock moves
    /// on a second.
    pub(super) fn feed(&mut self, on_ac: Option<bool>, cpu: Option<u32>, gpus: Vec<GpuDraw>) -> Action {
        let reading = Reading {
            now_ms: self.now_ms,
            on_ac,
            cpu_mw: cpu,
            gpus,
            allowance_mw: self.allowance.clone(),
            held_mhz: self.held,
            highest_mhz: self.highest,
            start_mhz: start_mhz(Some(2_200)),
        };
        let decision = self.gov.decide(&reading);
        self.lines.extend(decision.lines);
        let done = match decision.action {
            Action::Leave => None,
            Action::Set(mhz) => {
                self.held = Some(mhz);
                Some(Done::Set(mhz))
            }
            Action::TakeAway => {
                self.held = None;
                Some(Done::TakenAway)
            }
        };
        if let Some(done) = done {
            self.actions.push((self.second(), decision.action));
            let lines = self.gov.done(self.now_ms, done);
            self.lines.extend(lines);
        }
        self.now_ms += 1_000;
        decision.action
    }

    pub(super) fn status(&self) -> ClampStatus {
        self.gov.state().status
    }
}

#[test]
fn nothing_over_the_allowance_sets_no_cap() {
    let mut rig = Rig::new();
    for _ in 0..60 {
        assert_eq!(rig.on_mains(100_000, 150_000), Action::Leave);
    }
    let state = rig.gov.state();
    assert_eq!(state.status, ClampStatus::Idle);
    assert_eq!((state.cap_mhz, state.cpu_mw, state.gpus_mw), (None, Some(100_000), Some(150_000)));
    assert_eq!(state.allowance_mw, Some(ALLOWANCE));
    // The allowance less the GPU's limit in force.
    assert_eq!(state.fitting_sustained_mw, Some(ALLOWANCE - 175_000));
    assert!(rig.actions.is_empty() && rig.lines.is_empty());
}

#[test]
fn over_for_less_than_the_time_does_nothing_and_over_for_the_time_starts_the_search() {
    let mut rig = Rig::new();
    // Two seconds over, then back within: nothing.
    for (cpu, gpu) in [(152_000, 172_000), (152_000, 172_000), (60_000, 100_000)] {
        assert_eq!(rig.on_mains(cpu, gpu), Action::Leave);
    }
    for _ in 0..5 {
        rig.on_mains(100_000, 150_000);
    }
    assert!(rig.actions.is_empty());
    // The first reading over is outweighed in the average of three; then
    // three seconds over: the first move comes down from no cap to twice
    // the nominal frequency.
    assert_eq!(rig.on_mains(152_000, 172_000), Action::Leave, "the average is not over yet");
    assert_eq!(rig.on_mains(152_000, 172_000), Action::Leave);
    assert_eq!(rig.on_mains(152_000, 172_000), Action::Leave);
    assert_eq!(rig.on_mains(152_000, 172_000), Action::Set(START));
    assert_eq!(rig.status(), ClampStatus::Holding);
    let line = rig.lines.last().unwrap();
    assert!(line.contains("over the allowance of 299.0 W") && line.contains("CPU package 152.0 W"), "{line}");
    assert!(line.contains("from no cap to 4400 MHz"), "{line}");
}

#[test]
fn the_search_comes_down_ten_steps_at_a_time_until_the_draw_answers() {
    let mut rig = Rig::new();
    // A cap above what the cores reach does nothing: 152 W until 3900 MHz.
    let mut seconds = 0;
    while rig.actions.len() < 3 && seconds < 60 {
        let cap = rig.held.unwrap_or(u32::MAX);
        let cpu = if cap >= 3_900 { 152_000 } else { 120_000 };
        rig.on_mains(cpu, 172_000);
        seconds += 1;
    }
    let caps: Vec<_> = rig.actions.iter().map(|(_, action)| *action).collect();
    // 4400 does nothing; 3400 answers with 32 W; the move after it is sized.
    assert_eq!(caps[0], Action::Set(4_400));
    assert_eq!(caps[1], Action::Set(3_400));
    assert!(rig.lines.iter().any(|line| line.contains("search comes down 1000 MHz")), "{:?}", rig.lines);
    // 120 + 172 = 292 W is within the band: no third move.
    assert_eq!(caps.len(), 2, "{caps:?}");
    // Each move waits three seconds for the answer and three to judge.
    let gap = rig.actions[1].0 - rig.actions[0].0;
    assert_eq!(gap, 5, "{:?}", rig.actions);
}

#[test]
fn a_move_is_sized_from_what_the_move_before_bought() {
    let mut rig = Rig::new();
    // Over until a cap is set; then 6.5 W per 100 MHz below 4000 MHz.
    let draw = |cap: Option<u32>| match cap {
        None => 152_000,
        Some(cap) if cap >= 4_000 => 152_000,
        Some(cap) => 152_000 - (4_000 - cap) * 65,
    };
    for _ in 0..40 {
        let cpu = draw(rig.held);
        rig.on_mains(cpu, 172_000);
    }
    // 4400 (nothing), 3400 (113 W: answered, but 285 W is under the band
    // by more than 8 W) ... the clamp ends within the band.
    let total = draw(rig.held) + 172_000;
    assert!(total <= ALLOWANCE && total + CLAMP_BAND_MW >= ALLOWANCE, "{total} at {:?}", rig.held);
    let sized = rig.lines.iter().any(|line| line.contains("so ") && line.contains("comes off with about"));
    let raised = rig.lines.iter().any(|line| line.contains("under the allowance"));
    assert!(sized || raised, "{:?}", rig.lines);
}

#[test]
fn at_the_floor_and_still_over_nothing_more_is_lowered() {
    let mut rig = Rig::new();
    // The GPU alone nearly fills the allowance; the CPU draws 26 W at the
    // floor, more above it.
    let draw = |cap: Option<u32>| match cap {
        Some(cap) if cap <= CPU_CAP_FLOOR_MHZ => 26_000,
        Some(cap) => 26_000 + (cap - CPU_CAP_FLOOR_MHZ) * 30,
        None => 150_000,
    };
    for _ in 0..200 {
        let cpu = draw(rig.held);
        rig.on_mains(cpu, 285_000);
    }
    assert_eq!(rig.held, Some(CPU_CAP_FLOOR_MHZ));
    let state = rig.gov.state();
    assert_eq!(state.status, ClampStatus::AtFloor);
    assert_eq!(state.over_by_mw, Some(26_000 + 285_000 - ALLOWANCE));
    assert_eq!(rig.gov.floor_seen_mw(), Some(26_000));
    // Nothing below the floor was ever asked for.
    assert!(rig.actions.iter().all(|(_, action)| match action {
        Action::Set(mhz) => *mhz >= CPU_CAP_FLOOR_MHZ,
        _ => true,
    }));
    let moves = rig.actions.len();
    // A busier load at the floor raises the highest draw seen there.
    for _ in 0..10 {
        rig.on_mains(28_400, 285_000);
    }
    assert_eq!(rig.gov.floor_seen_mw(), Some(28_400));
    assert_eq!(rig.actions.len(), moves, "nothing more is lowered at the floor");
}

#[test]
fn under_by_more_than_the_band_raises_by_half_and_two_raises_that_change_nothing_let_go() {
    let mut rig = Rig::new();
    // Bring the cap to 3400 MHz with a draw that is over, then let the
    // load fall to 60 W whatever the cap.
    for _ in 0..12 {
        let cpu = if rig.held == Some(3_400) { 120_000 } else { 152_000 };
        rig.on_mains(cpu, 172_000);
    }
    assert_eq!(rig.held, Some(3_400));
    let lowered = rig.actions.len();
    let mut raises = Vec::new();
    for _ in 0..60 {
        let before = rig.held;
        rig.on_mains(60_000, 172_000);
        if rig.held != before {
            raises.push(rig.held);
        }
    }
    // Raised by half of the last lowering (1000 MHz): 3900; then by half
    // of it again, as the last lowering is still the 1000 MHz: 4400; both
    // changed nothing, so the cap is taken away.
    assert_eq!(raises, [Some(3_900), Some(4_400), None], "{:?}", rig.lines);
    assert_eq!(rig.actions.len(), lowered + 3);
    assert!(rig.lines.iter().any(|line| line.contains("no longer binds")), "{:?}", rig.lines);
    assert_eq!(rig.status(), ClampStatus::Idle);
}

#[test]
fn a_raise_that_reaches_the_plans_own_cap_takes_the_cap_away() {
    let mut rig = Rig::new();
    rig.highest = Some(3_600);
    for _ in 0..12 {
        let cpu = if rig.held.is_some_and(|cap| cap <= 3_400) { 120_000 } else { 152_000 };
        rig.on_mains(cpu, 172_000);
    }
    // The search starts at the plan's own cap, not above it.
    assert_eq!(rig.actions[0].1, Action::Set(3_600));
    for _ in 0..40 {
        rig.on_mains(60_000, 172_000);
    }
    assert_eq!(rig.held, None);
    assert!(rig.lines.iter().any(|line| line.contains("reaches the cap the power plan held before")));
}

#[test]
fn on_battery_nothing_changes_and_mains_steers_again() {
    let mut rig = Rig::new();
    for _ in 0..4 {
        rig.on_mains(152_000, 172_000);
    }
    assert_eq!(rig.held, Some(START));
    for _ in 0..30 {
        assert_eq!(rig.feed(Some(false), Some(152_000), vec![gpu(172_000, 175_000)]), Action::Leave);
    }
    assert_eq!(rig.status(), ClampStatus::OnBattery);
    assert_eq!(rig.held, Some(START), "the cap stays in the plan's mains value");
    // Back on mains, steered again: over for three seconds, the search goes on.
    for _ in 0..3 {
        rig.on_mains(152_000, 172_000);
    }
    assert_eq!(rig.held, Some(3_400));
    assert_eq!(rig.status(), ClampStatus::Holding);
}

#[test]
fn the_package_draw_missing_for_ten_seconds_lets_go_until_it_is_back() {
    let mut rig = Rig::new();
    for _ in 0..4 {
        rig.on_mains(152_000, 172_000);
    }
    assert_eq!(rig.held, Some(START));
    let gpus = || vec![gpu(172_000, 175_000)];
    for second in 0..9 {
        assert_eq!(rig.feed(Some(true), None, gpus()), Action::Leave, "second {second}");
    }
    assert_eq!(rig.status(), ClampStatus::Holding, "less than ten seconds changes nothing");
    assert_eq!(rig.feed(Some(true), None, gpus()), Action::TakeAway);
    assert_eq!(rig.held, None);
    let state = rig.gov.state();
    assert_eq!(state.status, ClampStatus::LetGo);
    assert!(state.reason.as_deref().unwrap().contains("CPU package's draw"), "{state:?}");
    for _ in 0..20 {
        assert_eq!(rig.feed(Some(true), None, gpus()), Action::Leave);
    }
    assert_eq!(rig.status(), ClampStatus::LetGo);
    // Back: idle, from no cap, and the search starts over when over.
    rig.on_mains(100_000, 150_000);
    assert_eq!(rig.status(), ClampStatus::Idle);
    assert!(rig.lines.iter().any(|line| line.contains("readings are back")));
    for _ in 0..4 {
        rig.on_mains(152_000, 172_000);
    }
    assert_eq!(rig.held, Some(START));
}

#[test]
fn no_pass_at_all_for_ten_seconds_lets_go_on_the_tick() {
    let mut rig = Rig::new();
    for _ in 0..4 {
        rig.on_mains(152_000, 172_000);
    }
    let last = rig.now_ms - 1_000;
    assert_eq!(rig.gov.tick(last + 9_000, rig.held).action, Action::Leave);
    let decision = rig.gov.tick(last + 10_000, rig.held);
    assert_eq!(decision.action, Action::TakeAway);
    rig.gov.done(last + 10_000, Done::TakenAway);
    assert_eq!(rig.status(), ClampStatus::LetGo);
    assert_eq!(rig.gov.tick(last + 11_000, None).action, Action::Leave);
}

#[test]
fn a_gpu_that_cannot_be_read_counts_at_its_limit_in_force() {
    let mut rig = Rig::new();
    let unread = GpuDraw { draw_mw: None, limit_mw: Some(175_000) };
    for _ in 0..10 {
        rig.feed(Some(true), Some(100_000), vec![unread, gpu(20_000, 60_000)]);
    }
    let state = rig.gov.state();
    assert_eq!(state.gpus_mw, Some(195_000));
    assert_eq!(state.fitting_sustained_mw, Some(ALLOWANCE - 235_000));
    // 100 + 195 = 295 W: within the band, no cap.
    assert_eq!(state.status, ClampStatus::Idle);
    // A GPU with neither its draw nor its limit is a reading missing.
    let blind = GpuDraw { draw_mw: None, limit_mw: None };
    for _ in 0..10 {
        rig.feed(Some(true), Some(100_000), vec![blind]);
    }
    let state = rig.gov.state();
    assert_eq!(state.status, ClampStatus::LetGo);
    assert!(state.reason.as_deref().unwrap().contains("GPU"), "{state:?}");
    assert_eq!(state.fitting_sustained_mw, None);
}

#[test]
fn no_allowance_is_unavailable_and_takes_the_cap_away() {
    let mut rig = Rig::new();
    for _ in 0..4 {
        rig.on_mains(152_000, 172_000);
    }
    assert_eq!(rig.held, Some(START));
    rig.allowance = Err("no system reserve is stored".to_owned());
    assert_eq!(rig.on_mains(152_000, 172_000), Action::TakeAway);
    let state = rig.gov.state();
    assert_eq!(state.status, ClampStatus::Unavailable);
    assert_eq!(state.reason.as_deref(), Some("no system reserve is stored"));
    assert_eq!(state.cap_mhz, None);
    assert_eq!(rig.on_mains(152_000, 172_000), Action::Leave);
    rig.allowance = Ok(ALLOWANCE);
    rig.on_mains(100_000, 150_000);
    assert_eq!(rig.status(), ClampStatus::Idle);
}

#[test]
fn a_cap_somebody_else_replaced_starts_the_search_again_and_a_second_stops_it() {
    let mut rig = Rig::new();
    for _ in 0..4 {
        rig.on_mains(152_000, 172_000);
    }
    assert_eq!(rig.held, Some(START));
    // The control dropped the cap: somebody else wrote the setting.
    rig.held = None;
    rig.on_mains(152_000, 172_000);
    assert_eq!(rig.gov.cap_mhz(), None);
    assert!(rig.lines.iter().any(|line| line.contains("somebody else") && line.contains("starts again")));
    // Its next judgement starts from no cap.
    for _ in 0..3 {
        rig.on_mains(152_000, 172_000);
    }
    assert_eq!(rig.held, Some(START));
    // Dropped again within ten minutes: it stops rather than fight.
    rig.held = None;
    rig.on_mains(152_000, 172_000);
    let state = rig.gov.state();
    assert_eq!(state.status, ClampStatus::LetGo);
    assert!(state.reason.as_deref().unwrap().contains("rather than fight"), "{state:?}");
    let moves = rig.actions.len();
    for _ in 0..120 {
        rig.on_mains(152_000, 172_000);
    }
    assert_eq!(rig.actions.len(), moves, "no move once it has stopped");
    assert_eq!(rig.held, None);
}

#[test]
fn a_move_that_failed_is_not_asked_again_for_a_minute() {
    let mut rig = Rig::new();
    let mut failures = 0;
    for _ in 0..200 {
        let reading = Reading {
            now_ms: rig.now_ms,
            on_ac: Some(true),
            cpu_mw: Some(152_000),
            gpus: vec![gpu(172_000, 175_000)],
            allowance_mw: Ok(ALLOWANCE),
            held_mhz: None,
            highest_mhz: None,
            start_mhz: Some(START),
        };
        if let Action::Set(_) = rig.gov.decide(&reading).action {
            failures += 1;
            let failed = Done::Failed { why: "Windows refused".to_owned(), held: None };
            rig.lines.extend(rig.gov.done(rig.now_ms, failed));
        }
        rig.now_ms += 1_000;
    }
    // Once, and once more a minute later, which stops it.
    assert_eq!(failures, 2, "{:?}", rig.lines);
    assert_eq!(rig.status(), ClampStatus::LetGo);
}

#[test]
fn the_start_is_twice_the_nominal_frequency_rounded_down_to_a_step() {
    assert_eq!(start_mhz(Some(2_200)), Some(4_400));
    assert_eq!(start_mhz(Some(2_419)), Some(4_800));
    assert_eq!(start_mhz(Some(400)), Some(CPU_CAP_FLOOR_MHZ));
    assert_eq!(start_mhz(None), None);
    assert_eq!(steps_for(6_500, Slope { mw: 65_000, mhz: 1_000 }), 1);
    assert_eq!(steps_for(6_501, Slope { mw: 65_000, mhz: 1_000 }), 1);
    assert_eq!(steps_for(9_800, Slope { mw: 65_000, mhz: 1_000 }), 2);
    assert_eq!(steps_for(500_000, Slope { mw: 65_000, mhz: 1_000 }), MOST_STEPS);
    assert_eq!(steps_for(1, Slope { mw: 65_000, mhz: 1_000 }), 1);
}
