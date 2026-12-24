//! The auto-tuner's search through the engine, against a simulated GPU: one
//! that fails at a set value, one that fails late, one whose driver is reset
//! while a value is written, one that does not answer again, and a machine
//! that goes down in each phase. No load runs and no hardware is touched.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use gt_core::search::{
    LoadWork, SearchFault, SearchGoal, SearchOutcome, SearchResult, SearchStage, SearchStep,
};
use gt_core::validation::{
    LoadEnd, Measured, PieceSpeeds, Side, TestKind, TestOutcome, COMPARISON_ORDER,
};
use gt_core::{
    FanSetting, Profile, ProfileDraft, ProfileState, SystemSample, TelemetrySample, TuningStatus,
    TuningValues, VfShapeSetting,
};

use super::tests::{discovery_of, gpu, temp_dir, test_trust};
use super::tests_fans::{curve as fan_curve, fans, MANUAL};
use super::tests_startup::{MONDAY, TUESDAY};
use super::tests_target::laptop as raised_laptop;
use super::tests_tuning::id;
use super::*;
use crate::baseline_store::BaselineStore;
use crate::search::file::{self, SearchFile};
use crate::search::{SearchChange, SearchError};
use crate::testing::{CurveDriver, Fake, FakeControls, FakeCurve, FakeFans, FakeSystem};
use crate::validation::{LoadNext, LoadSaid, Moment};
use crate::ApplyLevel;

mod memory;
mod quiet;
mod stopped;

const MHZ: i32 = 1000;

/// What the simulated GPU, or somebody around it, does in one second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Does {
    Works,
    /// Gives a wrong answer.
    Wrong,
    /// Has its driver reset, which the load says.
    Resets,
    /// The same, but the service sees it before the load says anything.
    ResetsUnsaid,
    /// The driver hangs for 18 s with everything that calls it, the service
    /// too, and is reset then; the load says so a moment after.
    HangsFirst,
    /// Has its power limit changed by another program.
    IsMeddledWith,
    /// The user stops the search.
    IsStopped,
    /// The program that runs the load ends, or the whole machine.
    EndsHere,
}

/// What it does under a test of this kind with the clock that is searched
/// raised by so many MHz, in this second of it.
type Gpu<'a> = &'a dyn Fn(TestKind, i32, u64) -> Does;

/// A GPU that fails at `limit` MHz and above after `second` seconds.
fn limited(limit: i32, second: u64, how: Does) -> impl Fn(TestKind, i32, u64) -> Does {
    move |_, offset, at| if offset >= limit && at == second { how } else { Does::Works }
}

#[derive(Clone)]
struct Hardware {
    dir: PathBuf,
    /// The id of the GPU that is found.
    found: &'static str,
    controls: FakeControls,
    curve: FakeCurve,
    fans: FakeFans,
    /// Whether the vendor's library answers.
    reads: Arc<AtomicBool>,
    system: Arc<FakeSystem>,
    seconds: Arc<AtomicU64>,
    /// Whether the service can change its curve.
    has_curve: bool,
}

impl Hardware {
    fn engine(&self, session: u64) -> Engine {
        let fake = Fake {
            name: "fake",
            controls: Some(self.controls.clone()),
            curve: self.has_curve.then(|| self.curve.clone()),
            fans: Some(self.fans.clone()),
            reads: Some(Arc::clone(&self.reads)),
            ..Fake::default()
        };
        let store = BaselineStore::Dir { dir: self.dir.clone(), trust: test_trust() };
        let (journal, config) = (JournalFinding::default(), SamplerConfig::new(200));
        let found = discovery_of(vec![gpu(self.found, fake)]);
        let system = Arc::clone(&self.system) as Arc<_>;
        let mut engine = Engine::start_with(found, store, journal, config, system).unwrap();
        engine.set_boot_session_source(Arc::new(move || Some(session)));
        let seconds = Arc::clone(&self.seconds);
        engine.use_test_clock(Arc::new(move || Moment {
            awake_ms: seconds.load(Ordering::SeqCst) * 1000,
            slept_ms: 0,
        }));
        engine
    }

    /// The driver is reset: its settings are its own again, and the vendor's
    /// library answers nothing until it is opened anew.
    fn is_reset(&self) {
        self.curve.reset();
        self.controls.mem_clock().set_current(0);
        // The driver's own default, below everything a test applies.
        self.controls.power_limit().set_current(140_000);
        self.reads.store(false, Ordering::SeqCst);
    }

    /// The offset of the curve's middle in MHz, and the power limit in watts.
    fn holds(&self) -> (i32, i64) {
        let middle = self.curve.offsets().points()[60].offset_khz;
        (middle / MHZ, self.controls.power_limit().current().unwrap() / 1000)
    }

    /// The offset of the memory clock in MHz.
    fn memory(&self) -> i32 {
        i32::try_from(self.controls.mem_clock().current().unwrap()).unwrap() / MHZ
    }
}

/// The voltage above which the simulated GPU does not go, in microvolts: its
/// own curve reaches 2400 MHz there.
const MOST_UV: u32 = 1_190_000;

impl Hardware {
    /// The clock in kHz and the power in milliwatts of a GPU under the full
    /// load that draws `free_w` watts at the end of its own curve. Its power
    /// follows the clock and the square of the voltage; it runs at the
    /// highest clock its curve and its power limit allow, and at the lowest
    /// voltage that has it.
    fn works_at(&self, free_w: u32) -> (u32, u32) {
        let limit = self.controls.power_limit().current().unwrap() as f64;
        let volts = |uv: u32| f64::from(uv) / f64::from(MOST_UV);
        let mut at: Option<(f64, f64)> = None;
        for point in self.curve.curve().points {
            let (Some(uv), Some(khz)) = (point.voltage_uv, point.effective_frequency_khz) else { continue };
            let khz = f64::from(khz);
            let power = f64::from(free_w) * 1000.0 * volts(uv) * volts(uv) * khz / 2_400_000.0;
            match at {
                _ if uv > MOST_UV => break,
                Some((before, _)) if khz <= before => {}
                Some((before, drawn)) if power > limit => {
                    let part = (limit - drawn) / (power - drawn);
                    return ((before + (khz - before) * part) as u32, limit as u32);
                }
                _ => at = Some((khz, power)),
            }
        }
        let (khz, power) = at.unwrap();
        (khz as u32, power as u32)
    }
}

struct Rig {
    hw: Hardware,
    engine: Engine,
    goal: SearchGoal,
    /// What the GPU draws at full load when no limit holds it, in watts: then
    /// its speed and its power are those of its curve and its power limit
    /// ([`Hardware::works_at`]). `None`: `speed`, and 150 W.
    free_w: Option<u32>,
    /// Whether it is heat that holds it at the limit of its own: its own
    /// settings are then a tenth faster, for a tenth more power, beside a tune
    /// that draws less.
    heats: bool,
    /// The GPU's clock never goes above that, in kHz.
    most_khz: u32,
    /// How fast a raised curve is at full load, in thousandths of its own.
    speed: u64,
    /// The speed of the memory in bytes a second at an offset of so many MHz,
    /// for a search of its clock; `None` is what the load could not measure.
    memory: fn(i32) -> Option<u64>,
    /// Whether the driver answers once it is opened anew.
    comes_back: bool,
    /// The steps that ran: the test, and the offset in MHz.
    steps: Vec<(TestKind, i32)>,
}

/// How far a client got.
enum Came {
    To(SearchResult),
    /// It ended before the search did.
    Away,
}

impl Rig {
    fn new(name: &str) -> Self {
        let hw = Hardware {
            dir: temp_dir(name),
            found: "g0",
            controls: FakeControls::laptop_with_mem_clock(),
            curve: FakeCurve::laptop(),
            fans: FakeFans::new(2),
            reads: Arc::new(AtomicBool::new(true)),
            system: Arc::new(FakeSystem::default()),
            seconds: Arc::default(),
            has_curve: true,
        };
        let engine = hw.engine(MONDAY);
        Self {
            hw,
            engine,
            goal: SearchGoal::Faster,
            free_w: None,
            heats: false,
            most_khz: 4_000_000,
            speed: 1_020,
            memory: memory::follows_its_clock,
            comes_back: true,
            steps: Vec::new(),
        }
    }

    /// The vendor's libraries are opened anew, as the service does it: the
    /// new engine is built while the old one is there, and takes over.
    fn open_anew(&mut self) {
        assert!(self.engine.search_wants_driver_anew());
        self.hw.reads.store(self.comes_back, Ordering::SeqCst);
        let anew = self.hw.engine(MONDAY);
        anew.recover_tuning_at_start();
        assert_eq!(anew.test_at_start(), Vec::<String>::new());
        assert!(!anew.search_wants_driver_anew());
        self.engine = anew;
    }

    /// The service starts again: after its own crash, or with another
    /// `session` after the machine's, which leaves the driver's settings.
    fn restarted(mut self, session: u64) -> (Self, Vec<String>) {
        self.steps.clear();
        let Self { hw, engine, goal, free_w, heats, most_khz, speed, memory, comes_back, steps } = self;
        drop(engine);
        if session != MONDAY {
            hw.is_reset();
            hw.controls.power_limit().set_current(175_000);
            hw.fans.write(FanSetting::Automatic).unwrap();
        }
        hw.reads.store(true, Ordering::SeqCst);
        let engine = hw.engine(session);
        let mut lines = engine.recover_tuning_at_start();
        lines.extend(engine.test_at_start());
        (Self { hw, engine, goal, free_w, heats, most_khz, speed, memory, comes_back, steps }, lines)
    }

    /// A lower power limit and a fan curve as the kept profile "Mine", with
    /// 45 MHz on the curve.
    fn with_a_profile(&self) -> Profile {
        let shape = VfShapeSetting { offset_khz: 45_000, limit_uv: None };
        let draft = ProfileDraft {
            id: None,
            name: "Mine".to_owned(),
            gpu: Some(id()),
            values: TuningValues {
                vf_curve: Some(shape.into()),
                power_limit_mw: Some(150_000),
                ..fans(fan_curve())
            },
            automatic: gt_core::Automatic::NONE,
        };
        let profile = self.engine.put_profile(&draft).unwrap();
        self.engine.apply_profile(&id(), &profile.id, ApplyLevel::Tune).unwrap();
        self.engine.keep(&id()).unwrap();
        self.profile("Mine")
    }

    fn profile(&self, name: &str) -> Profile {
        self.engine.profiles().into_iter().find(|profile| profile.name == name).expect(name)
    }

    fn try_begin(&self, resume: bool) -> Result<(u64, SearchChange), SearchError> {
        self.engine.start_search(&id(), self.goal, "0.1.0", resume)
    }

    fn begin(&self) -> u64 {
        self.try_begin(false).unwrap().0
    }

    fn on_disk(&self) -> SearchFile {
        file::load(&self.hw.dir, &test_trust()).unwrap()
    }

    /// One second passes, with the service's looks.
    fn second(&self) {
        self.hw.seconds.fetch_add(1, Ordering::SeqCst);
        self.engine.test_tick();
        if self.hw.reads.load(Ordering::SeqCst) {
            self.engine.check_applied();
        }
    }

    /// What the clock that is searched is raised by now, in MHz.
    fn raised(&self) -> i32 {
        if self.goal == SearchGoal::Memory { self.hw.memory() } else { self.hw.holds().0 }
    }

    /// How fast the load says the memory is.
    fn memory_speed(&self) -> Option<u64> {
        (self.memory)(self.hw.memory()).filter(|_| self.goal == SearchGoal::Memory)
    }

    /// Has the client say that its load ended. The lines for the log.
    fn end(&self, test: u64, end: LoadEnd, measured: Option<Measured>) -> Vec<String> {
        let memory_bytes_per_s = self.memory_speed();
        let said =
            LoadSaid { end, detail: None, every_kind_checked: true, checks: 9, measured, memory_bytes_per_s };
        self.engine.end_test(test, said).unwrap().1.lines
    }

    /// Runs the search `search` as its client does, on `gpu`.
    fn run(&mut self, search: u64, gpu: Gpu<'_>) -> Came {
        for _ in 0..200 {
            match self.engine.next_search_step(search).unwrap().0 {
                SearchStep::Done { result } => return Came::To(result),
                SearchStep::Wait => {
                    self.second();
                    if self.engine.search_wants_driver_anew() {
                        self.open_anew();
                    }
                }
                SearchStep::Test { id, kind, work, seconds } => {
                    self.steps.push((kind, self.raised()));
                    let expected = match kind {
                        TestKind::Check | TestKind::Stability if self.goal == SearchGoal::Memory => {
                            LoadWork::Memory
                        }
                        TestKind::Check => LoadWork::Hard,
                        TestKind::Stability => LoadWork::Cycle,
                        TestKind::Comparison => LoadWork::Compare,
                    };
                    assert_eq!(work, expected);
                    if !self.test(id, kind, u64::from(seconds), gpu) {
                        return Came::Away;
                    }
                }
            }
        }
        panic!("it goes on and on: {:?}", self.steps);
    }

    /// Runs one test to its end; false when the client went away.
    fn test(&mut self, test: u64, kind: TestKind, seconds: u64, gpu: Gpu<'_>) -> bool {
        let mut pieces = Vec::new();
        let cooled = self.heats && self.hw.holds().1 < 175;
        let mut warmer = 10;
        for at in 0..seconds {
            if kind == TestKind::Comparison && at >= 60 {
                let (piece, into) = ((at - 60) / 18, (at - 60) % 18);
                let Some(side) = COMPARISON_ORDER.get(piece as usize) else { break };
                if into == 0 {
                    let number = u32::try_from(piece).unwrap() + 1;
                    if self.engine.switch_test(test, number, *side).unwrap().0 {
                        break;
                    }
                    let full = match self.free_w {
                        Some(free_w) => u64::from(self.hw.works_at(free_w).0),
                        None if *side == Side::Tune => self.speed,
                        None => 1_000,
                    };
                    warmer = if cooled && *side == Side::Own { 11 } else { 10 };
                    let full = full * warmer / 10;
                    let memory = self.memory_speed().unwrap_or(90);
                    pieces.push(PieceSpeeds { side: *side, full, narrow: 50, memory });
                }
            }
            let does = gpu(kind, self.raised(), at);
            match does {
                Does::Works => {}
                Does::Wrong => {
                    self.end(test, LoadEnd::Wrong, None);
                    return true;
                }
                Does::Resets | Does::ResetsUnsaid => {
                    self.hw.is_reset();
                    if does == Does::ResetsUnsaid {
                        // The driver itself answers, so the watch sees it.
                        self.engine.check_applied();
                        self.engine.test_tick();
                        assert!(self.engine.search_wants_driver_anew(), "seen at once");
                    }
                    self.end(test, LoadEnd::Lost, None);
                    return true;
                }
                Does::HangsFirst => {
                    self.hw.is_reset();
                    self.hw.seconds.fetch_add(18, Ordering::SeqCst);
                    self.engine.test_tick();
                    assert!(self.engine.test_under_way(), "the client is waited for");
                    self.end(test, LoadEnd::Lost, None);
                    return true;
                }
                Does::IsMeddledWith => self.hw.controls.power_limit().set_current(160_000),
                Does::IsStopped => drop(self.engine.cancel_search("me").unwrap()),
                Does::EndsHere => return false,
            }
            self.second();
            let phase = match at % 60 {
                _ if kind == TestKind::Comparison => "full",
                0..10 => "heavy",
                35..45 => "narrow",
                _ => "middle",
            };
            let next = match self.engine.report_test(test, phase, at, None) {
                Ok(next) => next,
                Err(error) => panic!("{error}"),
            };
            let raised = u32::try_from(2_400_000 + self.hw.holds().0 * MHZ).unwrap();
            let clock = if phase == "narrow" { raised.min(self.most_khz) } else { 1_800_000 };
            let power_mw = self.free_w.map_or(150_000, |free_w| self.hw.works_at(free_w).1);
            let hot = self.heats && self.hw.holds().1 == 175;
            let sample = TelemetrySample {
                gpu_util_percent: Some(100),
                core_clock_khz: Some(clock),
                core_voltage_uv: Some(800_000),
                power_mw: Some(power_mw * warmer as u32 / 10),
                limiter: hot.then(|| gt_core::LimiterReasons::new([gt_core::LimiterReason::Thermal], 1)),
                core_temp_mc: Some(80_000),
                ..TelemetrySample::empty(0)
            };
            self.engine.test_sample(&SampleEvent::Gpu { gpu: id(), sample });
            match next {
                LoadNext::GoOn => {}
                LoadNext::Finish => break,
                LoadNext::Stop => {
                    self.end(test, LoadEnd::Stopped, None);
                    return true;
                }
            }
        }
        let measured = Measured { warm_up_ms: 60_000, settled: true, pieces };
        self.end(test, LoadEnd::Clean, (kind == TestKind::Comparison).then_some(measured));
        true
    }

    /// A whole search on `gpu`.
    fn search(&mut self, gpu: Gpu<'_>) -> SearchResult {
        let search = self.begin();
        self.went(search, gpu)
    }

    fn went(&mut self, search: u64, gpu: Gpu<'_>) -> SearchResult {
        match self.run(search, gpu) {
            Came::To(result) => {
                assert!(!self.engine.search_under_way() && !self.engine.test_under_way());
                assert_eq!(self.on_disk().under_way, None);
                result
            }
            Came::Away => panic!("the client went away"),
        }
    }

    /// The offsets that were tried in the stage of `kind`, in MHz.
    fn tried(&self, kind: TestKind) -> Vec<i32> {
        self.steps.iter().filter(|(one, _)| *one == kind).map(|(_, offset)| *offset).collect()
    }

    fn finish(self) {
        drop(self.engine);
        std::fs::remove_dir_all(&self.hw.dir).unwrap();
    }
}

#[test]
fn a_search_ends_with_a_profile_that_holds_everything_and_has_passed_everything() {
    let mut rig = Rig::new("search-found");
    let mine = rig.with_a_profile();
    let result = rig.search(&limited(150, 20, Does::Resets));
    assert_eq!(result.outcome, SearchOutcome::Found, "{}", result.detail);
    assert_eq!(result.offset_khz, Some(90 * MHZ));
    assert_eq!(
        result.detail,
        "+90 MHz held for 20 min; at full load it is 2.0 % faster than the GPU's own settings"
    );
    // At its own curve, up, at its own again after the reset, then the two.
    assert_eq!(rig.tried(TestKind::Check), [0, 30, 60, 90, 120, 150, 0]);
    assert_eq!((rig.tried(TestKind::Stability), rig.tried(TestKind::Comparison)), (vec![90], vec![90]));
    let [failure] = &result.failures[..] else { panic!("{:?}", result.failures) };
    assert_eq!((failure.offset_khz, failure.stage), (150 * MHZ, SearchStage::Climbing));
    assert_eq!((failure.after_s, failure.fault), (20, SearchFault::Reset));

    // The curve that came out, and the rest as it was.
    assert_eq!(rig.hw.holds(), (90, 150));
    assert!(rig.hw.fans.now().iter().all(|(mode, _)| *mode == MANUAL));
    let tuned = rig.profile("Auto-tuned");
    assert_eq!(result.profile.as_ref(), Some(&tuned.id));
    assert_eq!((tuned.state, tuned.values.power_limit_mw), (ProfileState::OnTrial, Some(150_000)));
    assert_eq!(tuned.values.fans, mine.values.fans);
    let passed = tuned.tests.stability.clone().unwrap();
    assert_eq!((passed.outcome, passed.figures.lasted_s), (TestOutcome::Passed, 1200));
    assert_eq!(tuned.tests.comparison.clone().unwrap().outcome, TestOutcome::Measured);
    // The one from before keeps its state, and no failure is anybody's news.
    assert_eq!(rig.profile("Mine").state, ProfileState::Kept);
    let state = rig.engine.tuning_state(&id());
    assert_eq!((state.profile, state.last_incident), (Some(tuned.id.clone()), None));
    assert_eq!(rig.engine.search_state().last, Some(result.clone()));
    let kept = rig.engine.test_state().results;
    assert_eq!(kept.len(), 2);
    assert!(kept.iter().all(|test| test.profile.as_ref() == Some(&tuned.id)));
    // It is an ordinary profile from here on.
    rig.engine.keep(&id()).unwrap();

    // Again with the same end: the same profile, not a second one.
    let again = rig.search(&limited(150, 20, Does::Wrong));
    assert_eq!((again.profile, rig.engine.profiles().len()), (Some(tuned.id), 2));
    assert_eq!(again.failures[0].fault, SearchFault::Wrong);
    // With another end it gets a number.
    let other = rig.search(&limited(120, 20, Does::Wrong));
    assert_eq!(other.offset_khz, Some(60 * MHZ));
    assert_eq!(other.profile, Some(rig.profile("Auto-tuned 2").id));
    rig.finish();
}

#[test]
fn a_gpu_that_fails_late_is_proved_lower_until_it_holds() {
    let mut rig = Rig::new("search-late");
    // Short tries hold to 180. The proof fails after eleven minutes at 120,
    // and after two at 90.
    let gpu = |kind, offset, at| match (kind, offset, at) {
        (TestKind::Check, 180, 30) => Does::Resets,
        (TestKind::Stability, 120, 700) => Does::ResetsUnsaid,
        (TestKind::Stability, 90, 100) => Does::Wrong,
        _ => Does::Works,
    };
    let result = rig.search(&gpu);
    assert_eq!((result.outcome, result.offset_khz), (SearchOutcome::Found, Some(30 * MHZ)), "{}", result.detail);
    assert_eq!(rig.tried(TestKind::Stability), [120, 90, 30]);
    let faults: Vec<_> = result.failures.iter().map(|f| (f.offset_khz / MHZ, f.after_s, f.fault)).collect();
    assert_eq!(
        faults,
        [(180, 30, SearchFault::Reset), (120, 700, SearchFault::Reset), (90, 100, SearchFault::Wrong)]
    );
    rig.finish();
}

#[test]
fn a_driver_that_hangs_before_it_is_reset_fails_the_value_and_not_the_search() {
    // As seen on hardware.
    let mut rig = Rig::new("search-hangs");
    let hw = rig.hw.clone();
    let gpu = |kind, offset, at| {
        // Every step runs below the power limit the GPU had, also after the
        // reset, which lowered it.
        assert_eq!(hw.holds().1, 175, "{kind:?} {offset}");
        match (kind, offset, at) {
            (TestKind::Check, 90, 25) => Does::HangsFirst,
            _ => Does::Works,
        }
    };
    let result = rig.search(&gpu);
    assert_eq!((result.outcome, result.offset_khz), (SearchOutcome::Found, Some(30 * MHZ)), "{}", result.detail);
    let failures: Vec<_> = result.failures.iter().map(|f| (f.offset_khz / MHZ, f.fault)).collect();
    assert_eq!(failures, [(90, SearchFault::Reset)]);
    // The limit is the GPU's own and no part of what was found.
    assert_eq!(rig.hw.holds(), (30, 175));
    assert_eq!(rig.profile("Auto-tuned").values.power_limit_mw, None);
    rig.finish();
}

#[test]
fn a_search_that_finds_nothing_gives_the_power_limit_back_too() {
    let mut rig = Rig::new("search-nothing-limit");
    let result = rig.search(&limited(60, 5, Does::Resets));
    assert_eq!(result.outcome, SearchOutcome::Nothing, "{}", result.detail);
    assert_eq!(rig.hw.holds(), (0, 175));
    rig.finish();
}

#[test]
fn a_power_limit_that_cannot_be_given_back_ends_it() {
    let cannot = "the reset of the driver lowered the power limit from 175.0 W to 140.0 W, and it \
                  could not be set back";
    for (limit, outcome) in [(90, SearchOutcome::Ended), (60, SearchOutcome::Nothing)] {
        let mut rig = Rig::new(&format!("search-limit-stays-{limit}"));
        let error = GpuError::not_supported("this write");
        rig.hw.controls.power_limit().fail_next_writes(9, error);
        let result = rig.search(&limited(limit, 5, Does::Resets));
        assert_eq!(result.outcome, outcome, "{}", result.detail);
        assert!(result.detail.contains(cannot), "{}", result.detail);
        // No value is tried below a limit that is not the one it began with.
        assert_eq!(rig.tried(TestKind::Check).last(), Some(&limit));
        assert_eq!(rig.hw.holds(), (0, 140));
        rig.finish();
    }
}

#[test]
fn a_reset_while_a_value_is_written_is_a_failure_of_that_value() {
    let mut rig = Rig::new("search-write");
    rig.with_a_profile();
    let search = rig.begin();
    // Up to 60, and then the driver takes nothing any more.
    let hw = rig.hw.clone();
    let gpu = move |kind, offset, at| {
        if kind == TestKind::Check && offset == 60 && at == 59 {
            hw.curve.set_driver(CurveDriver::Refuses);
        }
        Does::Works
    };
    // Until the write of 90 has failed.
    let came = loop {
        match rig.engine.next_search_step(search).unwrap().0 {
            SearchStep::Test { id, kind, seconds, .. } => {
                rig.steps.push((kind, rig.hw.holds().0));
                assert!(rig.test(id, kind, u64::from(seconds), &gpu));
            }
            step => break step,
        }
    };
    assert_eq!(came, SearchStep::Wait);
    let run = rig.engine.search_state().run.unwrap();
    assert_eq!((run.stage, run.offset_khz, run.failures.len()), (SearchStage::Recovering, 0, 1));
    assert_eq!((run.failures[0].offset_khz, run.failures[0].after_s), (90 * MHZ, 0));
    // The driver is opened anew and takes values again, and so does the
    // control: it was not the control's fault.
    rig.hw.curve.set_driver(CurveDriver::Takes);
    let result = rig.went(search, &|_, _, _| Does::Works);
    assert_eq!((result.outcome, result.offset_khz), (SearchOutcome::Found, Some(30 * MHZ)), "{}", result.detail);
    assert_eq!(rig.engine.tuning_state(&id()).last_incident, None);
    rig.finish();
}

#[test]
fn a_driver_that_does_not_answer_again_ends_it() {
    // With values left to try, and with none: then it is known what came of
    // it, but it waits for the driver all the same before it puts back.
    let gone = "the GPU did not answer again after its driver was reset";
    let cases = [
        (90, 120, SearchOutcome::Ended, gone),
        (60, 60, SearchOutcome::Nothing, "no higher core clock held on this GPU: +60 MHz failed"),
    ];
    for (limit, climbed, outcome, detail) in cases {
        let mut rig = Rig::new(&format!("search-silent-driver-{limit}"));
        rig.with_a_profile();
        rig.comes_back = false;
        let from = rig.hw.seconds.load(Ordering::SeqCst);
        let result = rig.search(&limited(limit, 5, Does::Resets));
        assert_eq!((result.outcome, result.detail.as_str()), (outcome, detail));
        // 300 s of its own, the values, and a minute and a half.
        assert_eq!(rig.hw.seconds.load(Ordering::SeqCst) - from, 300 + climbed + 5 + 90);
        assert_eq!(rig.engine.search_state().last, Some(result));
        // What was applied before is applied again: this driver takes values.
        assert_eq!(rig.hw.holds(), (45, 150));
        assert_eq!(rig.profile("Mine").state, ProfileState::Kept);
        rig.finish();
    }
}

#[test]
fn a_gpu_that_is_gone_for_good_ends_it_too() {
    let mut rig = Rig::new("search-gone");
    let search = rig.begin();
    while let SearchStep::Test { id, kind, seconds, .. } =
        rig.engine.next_search_step(search).unwrap().0
    {
        rig.test(id, kind, u64::from(seconds), &limited(90, 5, Does::Resets));
    }
    rig.hw.found = "another";
    rig.open_anew();
    (0..90).for_each(|_| rig.second());
    assert_eq!(rig.engine.next_search_step(search).unwrap().0, SearchStep::Wait);
    rig.second();
    assert!(!rig.engine.search_under_way());
    let last = rig.engine.search_state().last.unwrap();
    assert_eq!((last.outcome, last.failures.len()), (SearchOutcome::Ended, 1));
    assert_eq!(last.detail, "the GPU was not there any more");
    assert_eq!(rig.on_disk().under_way, None);
    rig.finish();
}

/// The machine goes down in the first step for which `when` holds.
fn down(rig: &mut Rig, when: impl Fn(TestKind, i32, u64) -> bool) {
    let search = rig.begin();
    let limit = limited(if rig.goal == SearchGoal::Memory { 700 } else { 150 }, 20, Does::Resets);
    let came = rig.run(search, &|kind, offset, at| {
        if when(kind, offset, at) { Does::EndsHere } else { limit(kind, offset, at) }
    });
    assert!(matches!(came, Came::Away), "{:?}", rig.steps);
    assert!(rig.on_disk().under_way.is_some());
}

#[test]
fn a_machine_that_goes_down_is_a_failure_of_the_value_and_can_be_gone_on_with_once() {
    type When = fn(TestKind, i32, u64) -> bool;
    let cases: [(&str, When, i32, i32); 4] = [
        ("climbing", |kind, offset, _| kind == TestKind::Check && offset == 120, 120, 60),
        ("proving", |kind, _, at| kind == TestKind::Stability && at == 900, 90, 30),
        ("comparing", |kind, offset, at| kind == TestKind::Comparison && offset == 90 && at > 60, 90, 60),
        ("comparing-own", |kind, offset, at| kind == TestKind::Comparison && offset == 0 && at > 60, 90, 60),
    ];
    for (name, when, at, below) in cases {
        let mut rig = Rig::new(&format!("search-down-{name}"));
        rig.with_a_profile();
        down(&mut rig, when);
        let (mut rig, lines) = rig.restarted(TUESDAY);
        let said = format!("+{at} MHz was tried");
        assert!(lines.iter().any(|line| line.contains(&said)), "{name}: {lines:?}");
        // Nothing of it is applied, nobody else is blamed.
        assert_eq!(rig.hw.holds(), (0, 175), "{name}");
        let state = rig.engine.tuning_state(&id());
        assert_eq!((state.status, state.last_incident), (TuningStatus::None, None), "{name}");
        assert_eq!(rig.profile("Mine").state, ProfileState::Kept, "{name}");
        let search = rig.engine.search_state();
        assert_eq!((search.run, search.last), (None, None), "{name}");
        assert_eq!(search.left.unwrap().offset_khz, at * MHZ, "{name}");

        // On, below it: warm first, then the proof.
        let (id, _) = rig.try_begin(true).unwrap();
        assert_eq!(rig.engine.search_state().left, None);
        let result = rig.went(id, &|_, _, _| Does::Works);
        assert_eq!(result.offset_khz, Some(below * MHZ), "{name}: {}", result.detail);
        assert_eq!(rig.tried(TestKind::Check), [0], "{name}");
        assert!(result.failures.iter().any(|f| f.fault == SearchFault::WentDown), "{name}");
        rig.finish();
    }
}

#[test]
fn a_second_time_it_is_over_and_at_its_own_settings_at_once() {
    let mut rig = Rig::new("search-down-twice");
    down(&mut rig, |kind, offset, _| kind == TestKind::Check && offset == 120);
    let (mut rig, _) = rig.restarted(TUESDAY);
    let (search, _) = rig.try_begin(true).unwrap();
    let came = rig.run(search, &|kind, _, _| {
        if kind == TestKind::Stability { Does::EndsHere } else { Does::Works }
    });
    assert!(matches!(came, Came::Away));
    let (rig, _) = rig.restarted(TUESDAY + 1);
    let state = rig.engine.search_state();
    let last = state.last.unwrap();
    assert_eq!((state.left, last.outcome), (None, SearchOutcome::Nothing));
    assert_eq!((last.detail.as_str(), last.failures.len()), ("the machine went down a second time", 2));
    assert!(matches!(rig.try_begin(true), Err(SearchError::NotAvailable(_))));

    let mut rig = Rig::new("search-down-own");
    down(&mut rig, |kind, _, at| kind == TestKind::Check && at == 100);
    let (rig, _) = rig.restarted(TUESDAY);
    let state = rig.engine.search_state();
    assert_eq!((state.left, state.last.clone().unwrap().outcome), (None, SearchOutcome::OwnErrors));
    // Read once, it can be put away.
    rig.engine.discard_search().unwrap();
    assert_eq!(rig.engine.search_state(), Default::default());
    rig.finish();
}

#[test]
fn a_service_that_crashed_blames_no_value() {
    let mut rig = Rig::new("search-service-died");
    down(&mut rig, |kind, offset, _| kind == TestKind::Check && offset == 120);
    assert_eq!(rig.hw.holds().0, 120);
    let (rig, _) = rig.restarted(MONDAY);
    // The recovery at start put it back.
    assert_eq!(rig.hw.holds(), (0, 175));
    let last = rig.engine.search_state().last.unwrap();
    assert_eq!((last.outcome, last.failures.len()), (SearchOutcome::Ended, 0));
    assert_eq!(rig.engine.search_state().left, None);
    rig.finish();
}

#[test]
fn whatever_ends_it_on_the_way_what_was_applied_before_is_applied_again() {
    type Ends = fn(TestKind, i32, u64) -> Does;
    let cases: [(&str, Ends, SearchOutcome, &str); 4] = [
        ("stopped", |_, o, at| if o == 90 && at == 30 { Does::IsStopped } else { Does::Works },
            SearchOutcome::Stopped, "it was stopped after"),
        ("meddled", |_, o, at| if o == 90 && at == 30 { Does::IsMeddledWith } else { Does::Works },
            SearchOutcome::Ended, "something else changed what was applied"),
        ("own", |_, o, at| if o == 0 && at == 100 { Does::Resets } else { Does::Works },
            SearchOutcome::OwnErrors, "this GPU makes errors at its own settings"),
        ("own-compared", |kind, o, at| {
            if kind == TestKind::Comparison && o == 0 && at > 60 { Does::Wrong } else { Does::Works }
        }, SearchOutcome::OwnErrors, "this GPU makes errors at its own settings"),
    ];
    for (name, gpu, outcome, words) in cases {
        let mut rig = Rig::new(&format!("search-{name}"));
        rig.most_khz = 2_520_000;
        rig.with_a_profile();
        let result = rig.search(&gpu);
        assert_eq!(result.outcome, outcome, "{name}: {}", result.detail);
        assert!(result.detail.contains(words), "{name}: {}", result.detail);
        assert_eq!((result.offset_khz, result.profile), (None, None));
        assert_eq!(rig.hw.holds(), (45, 150), "{name}");
        let state = rig.engine.tuning_state(&id());
        assert_eq!(state.profile, Some(rig.profile("Mine").id), "{name}");
        assert_eq!(rig.profile("Mine").state, ProfileState::Kept);
        // One the user stopped is over and done with.
        let last = rig.engine.search_state().last;
        assert_eq!(last.is_some(), outcome != SearchOutcome::Stopped, "{name}");
        rig.finish();
    }
}

#[test]
fn without_a_client_it_ends_by_itself() {
    let mut rig = Rig::new("search-no-client");
    let search = rig.begin();
    // Between two steps.
    (0..14).for_each(|_| rig.second());
    assert!(rig.engine.search_under_way());
    rig.second();
    assert!(!rig.engine.search_under_way());
    let last = rig.engine.search_state().last.unwrap();
    assert_eq!(last.detail, "the program that ran it was not heard of any more");
    // A client that comes back later is told.
    assert_eq!(rig.engine.next_search_step(search).unwrap().0, SearchStep::Done { result: last });
    assert!(matches!(rig.engine.next_search_step(7), Err(SearchError::NoSuchSearch(7))));
    // During one.
    let search = rig.begin();
    let came = rig.run(search, &|_, offset, _| if offset == 60 { Does::EndsHere } else { Does::Works });
    assert!(matches!(came, Came::Away));
    assert_eq!(rig.hw.holds().0, 60);
    (0..11).for_each(|_| rig.second());
    assert!(!rig.engine.search_under_way());
    assert_eq!(rig.hw.holds().0, 0);
    // While the driver is awaited.
    let search = rig.begin();
    while let SearchStep::Test { id, kind, seconds, .. } =
        rig.engine.next_search_step(search).unwrap().0
    {
        rig.test(id, kind, u64::from(seconds), &limited(90, 5, Does::Resets));
    }
    rig.open_anew();
    (0..90).for_each(|_| rig.second());
    assert!(!rig.engine.search_under_way());
    rig.finish();
}

#[test]
fn a_search_is_one_operation() {
    let mut rig = Rig::new("search-alone");
    let mine = rig.with_a_profile();
    let search = rig.begin();
    let SearchStep::Test { id: test, .. } = rig.engine.next_search_step(search).unwrap().0 else {
        panic!("a test")
    };
    let run = rig.engine.search_state().run.unwrap();
    assert_eq!((run.id, run.stage, run.offset_khz, run.held_khz), (search, SearchStage::Settling, 0, None));
    assert_eq!(run.left_s, 300 + 6 * 60 + 1200 + 210);
    // The test of a step is no profile's.
    let seen = rig.engine.test_state().run.unwrap();
    assert_eq!((seen.kind, seen.profile, seen.seconds, seen.left_s), (TestKind::Check, None, 540, 300));
    let refused = |error: String| assert!(error.contains("auto-tuner is at work"), "{error}");
    refused(rig.engine.apply(&id(), &mine.values, ApplyLevel::Tune).unwrap_err().to_string());
    refused(rig.engine.apply_profile(&id(), &mine.id, ApplyLevel::Tune).unwrap_err().to_string());
    refused(rig.engine.start_test(&id(), TestKind::Stability, "0.1.0").unwrap_err().to_string());
    assert!(rig.try_begin(false).unwrap_err().to_string().contains("under way already"));
    assert!(rig.engine.discard_search().is_err());
    // A step has to end before the next.
    assert!(rig.engine.next_search_step(search).is_err());

    // A put-back is always possible, and ends it: nothing is applied again.
    rig.engine.revert(&id()).unwrap();
    assert!(!rig.engine.search_under_way());
    assert_eq!(rig.hw.holds(), (0, 175));
    assert_eq!(rig.engine.search_state().last, None, "it was asked for");
    rig.second();
    assert!(!rig.engine.test_under_way());
    assert_eq!(rig.engine.report_test(test, "heavy", 1, None).unwrap(), LoadNext::Stop);
    assert_eq!(rig.hw.holds(), (0, 175));

    // A stop of the service ends it with files only.
    rig.begin();
    let writes = rig.hw.curve.writes().len();
    let lines = rig.engine.end_test_for_stop("as the service stops");
    assert!(lines[0].contains("it ended as the service stops"), "{lines:?}");
    assert_eq!((rig.hw.curve.writes().len(), rig.on_disk().under_way), (writes, None));
    rig.steps.clear();
    rig.finish();
}

#[test]
fn a_search_needs_a_gpu_of_its_own_on_mains() {
    let refused = |rig: &Rig| match rig.try_begin(false) {
        Err(SearchError::NotAvailable(why)) => why,
        other => panic!("{:?}", other.map(|(id, _)| id)),
    };
    let rig = Rig::new("search-refused");
    assert!(matches!(
        rig.engine.start_search(&gt_core::GpuId::new("g9"), SearchGoal::Faster, "0.1.0", false),
        Err(SearchError::UnknownGpu(_))
    ));
    assert!(rig.try_begin(true).unwrap_err().to_string().contains("no search to go on with"));
    let test = rig.engine.start_test(&id(), TestKind::Stability, "0.1.0").unwrap().id;
    assert!(refused(&rig).contains("a test is under way"));
    rig.end(test, LoadEnd::Stopped, None);
    // Unplugged, seen by the sampler.
    let battery = SystemSample { on_ac: Some(false), ..SystemSample::empty(0) };
    rig.hw.system.set(Ok(battery));
    for _ in 0..100 {
        if rig.engine.latest_system().is_some_and(|sample| sample.on_ac == Some(false)) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(refused(&rig).contains("needs the power adapter"));
    rig.finish();

    // How busy it is cannot be read: known after a few samples.
    let rig = Rig::new("search-unread");
    rig.hw.reads.store(false, Ordering::SeqCst);
    let unread = |rig: &Rig| {
        let newest = rig.engine.history(&id(), None, 10);
        newest.len() == 10 && newest.iter().all(|sample| sample.gpu_util_percent.is_none())
    };
    for _ in 0..200 {
        if unread(&rig) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(refused(&rig).contains("how busy this GPU is cannot be read"));
    // A curve that can only be read as well: what lasts is said first.
    let mut rig = Rig { engine: rig.hw.engine(MONDAY), ..rig };
    rig.hw.curve = FakeCurve::laptop().read_only();
    rig.engine = rig.hw.engine(MONDAY);
    assert!(refused(&rig).contains("cannot be changed"));
    rig.finish();

    // A limit above the factory maximum.
    let (machine, _) = raised_laptop("search-raised");
    let raised = TuningValues { power_limit_mw: Some(190_000), ..TuningValues::default() };
    machine.engine().apply(&id(), &raised, ApplyLevel::Override).unwrap();
    let error = machine.engine().start_search(&id(), SearchGoal::Faster, "0.1.0", false).unwrap_err();
    assert!(error.to_string().contains("above the factory maximum is applied"), "{error}");
}

#[test]
fn what_gains_nothing_is_not_offered() {
    // The clock stops rising at 90 above its own.
    let mut rig = Rig::new("search-flat");
    (rig.most_khz, rig.speed) = (2_490_000, 1_000);
    let result = rig.search(&|_, _, _| Does::Works);
    assert_eq!(rig.tried(TestKind::Stability), [90]);
    assert_eq!(result.outcome, SearchOutcome::Nothing);
    assert_eq!(result.detail, "+90 MHz holds, but makes this GPU no faster");
    assert_eq!((rig.hw.holds(), rig.engine.profiles().len()), ((0, 175), 0));
    assert_eq!(rig.engine.tuning_state(&id()).status, TuningStatus::None);
    rig.finish();
}

#[test]
fn a_value_that_failed_in_an_earlier_search_is_named_with_what_is_found() {
    let mut rig = Rig::new("search-failed-before");
    // The first search fails at 60, so nothing is left to prove.
    let first = rig.search(&limited(60, 20, Does::Resets));
    assert_eq!((first.outcome, first.failed_before), (SearchOutcome::Nothing, None));

    // The second gets past it, after the service has started again.
    let (mut rig, _) = rig.restarted(TUESDAY);
    let second = rig.search(&limited(150, 20, Does::Wrong));
    assert_eq!((second.outcome, second.offset_khz), (SearchOutcome::Found, Some(90 * MHZ)));
    let before = second.failed_before.expect("60 had failed");
    assert_eq!((before.offset_khz, before.after_s), (60 * MHZ, 20));
    assert_eq!(rig.engine.search_state().last, Some(second));

    // What failed above what is found says nothing of it.
    rig.engine.revert(&id()).unwrap();
    let third = rig.search(&limited(60, 20, Does::Wrong));
    assert_eq!((third.outcome, third.failed_before), (SearchOutcome::Nothing, None));
    rig.finish();
}

#[test]
fn a_profile_that_failed_its_test_is_named_too_though_it_passes_now() {
    let mut rig = Rig::new("search-failed-profile");
    let found = rig.search(&limited(150, 20, Does::Wrong));
    assert_eq!((found.offset_khz, found.failed_before), (Some(90 * MHZ), None));
    // An ordinary test of it fails, and it is put back.
    let test = rig.engine.start_test(&id(), TestKind::Stability, "0.1.0").unwrap().id;
    assert!(rig.test(test, TestKind::Stability, 1200, &|_, _, at| if at == 511 { Does::Wrong } else { Does::Works }));
    assert_eq!((rig.hw.holds().0, rig.profile("Auto-tuned").state), (0, ProfileState::Failed));

    let before = |result: &SearchResult| result.failed_before.map(|one| (one.offset_khz, one.after_s));
    // The profile alone says it as well.
    let file = rig.hw.dir.join(crate::validation::file::VALIDATION_FILE);
    let kept = std::fs::read(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    let (mut rig, _) = rig.restarted(TUESDAY);
    let again = rig.search(&limited(150, 20, Does::Wrong));
    assert_eq!(before(&again), Some((90 * MHZ, 511)));
    // Now the profile has passed, and what was noted says it.
    rig.engine.revert(&id()).unwrap();
    std::fs::write(&file, kept).unwrap();
    let (mut rig, _) = rig.restarted(MONDAY);
    let again = rig.search(&limited(150, 20, Does::Wrong));
    assert_eq!(before(&again), Some((90 * MHZ, 511)));
    rig.finish();
}

#[test]
fn a_machine_that_went_down_under_a_value_is_remembered_after_the_search_is_discarded() {
    let mut rig = Rig::new("search-down-before");
    down(&mut rig, |kind, offset, at| (kind, offset, at) == (TestKind::Check, 60, 30));
    let (mut rig, _) = rig.restarted(TUESDAY);
    rig.engine.discard_search().unwrap();
    let result = rig.search(&limited(150, 20, Does::Wrong));
    let before = result.failed_before.expect("60 had failed");
    assert_eq!((before.offset_khz, before.after_s), (60 * MHZ, 0));
    rig.finish();
}
