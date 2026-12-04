//! A power plan in memory for the cap on the processor's frequency. Nothing
//! here reads or writes a real power plan.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gt_core::cpu_cap::{
    ClassCaps, ClassPresence, CoreGroup, LogicalProcessor, PlanCaps, CPU_CAP_CLASSES,
    EVERY_CLASS_PRESENT,
};

use crate::cpu_cap::PowerPlan;

/// Windows' own id of the plan "Balanced".
pub const BALANCED: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";
/// Windows' own id of the plan "High performance".
pub const HIGH_PERFORMANCE: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";
/// Windows' own id of the plan "Power saver".
pub const POWER_SAVER: &str = "a1841308-3541-4fab-bc81-f71556f20b4a";

/// What one write of a [`FakePowerPlan`] does, in the order a test scripts
/// them; once the script is used up every write is [`FakePlanWrite::Taken`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FakePlanWrite {
    /// The values are written.
    Taken,
    /// Windows refuses the write; nothing changes.
    Refused(String),
    /// The call succeeds and nothing changes.
    Ignored,
    /// The first this many classes are written, then the call fails.
    Partly(usize),
    /// The call succeeds and the plan holds these values instead.
    Becomes(ClassCaps),
}

/// The machine's power plans as a test chooses them: the plans with their
/// caps on mains, the active one, the nominal frequency, and faults on
/// request. It records every write. Clones share one state, so a test keeps
/// one to look at and to change things behind the engine's back.
#[derive(Clone)]
pub struct FakePowerPlan {
    state: Arc<Mutex<PlanState>>,
}

struct PlanState {
    plans: Vec<(String, ClassCaps)>,
    /// Which classes this Windows has the setting for (every plan alike).
    present: ClassPresence,
    /// Every write asked for a class that is absent: (plan, class).
    absent_writes: Vec<(String, usize)>,
    active: String,
    nominal: Option<u32>,
    active_error: Option<String>,
    read_error: Option<String>,
    script: Vec<FakePlanWrite>,
    writes: Vec<(String, ClassCaps)>,
    /// Every class written, in order: (plan, class, value).
    class_writes: Vec<(String, usize, u32)>,
    reads: u32,
    hook: Option<Arc<WriteHook>>,
    /// The machine's groups of cores, or why they cannot be read.
    groups: Result<Vec<CoreGroup>, String>,
    /// The top the processor names for each class.
    tops: [Option<u32>; CPU_CAP_CLASSES],
}

/// A group of `cores` cores of `class`, one logical processor each,
/// numbered from `first`.
pub fn group(class: usize, cores: u32, first: u8) -> CoreGroup {
    let logical_processors =
        (0..cores).map(|core| LogicalProcessor { group: 0, number: first + core as u8 }).collect();
    CoreGroup { class, cores, logical_processors }
}

/// The groups a fake machine has unless a test says otherwise: cores in
/// each of the three classes, so that a cap for every group writes every
/// class, as one cap did before there were groups.
pub fn three_groups() -> Vec<CoreGroup> {
    vec![group(2, 2, 0), group(1, 2, 2), group(0, 4, 4)]
}

/// The development laptop's groups as measured: eight performance cores
/// of class 1 with two threads each (logical processors 0 to 15) and
/// sixteen efficiency cores of class 0 (16 to 31); none of class 2.
pub fn laptop_groups() -> Vec<CoreGroup> {
    let threads = (0..16).map(|number| LogicalProcessor { group: 0, number }).collect();
    vec![CoreGroup { class: 1, cores: 8, logical_processors: threads }, group(0, 16, 16)]
}

/// What a test runs at the start of every write, before anything changes.
type WriteHook = dyn Fn(&str, &ClassCaps) + Send + Sync;

impl FakePowerPlan {
    /// The development laptop's: "Balanced" active, "High performance"
    /// beside it, no cap in either, a nominal frequency of 2200 MHz.
    pub fn laptop() -> Self {
        Self::with(vec![(BALANCED, [0; 3]), (HIGH_PERFORMANCE, [0; 3])], BALANCED, Some(2_200))
    }

    /// The plans `plans`, of which `active` is active, and the nominal
    /// frequency `nominal`.
    pub fn with(plans: Vec<(&str, ClassCaps)>, active: &str, nominal: Option<u32>) -> Self {
        let plans = plans.into_iter().map(|(id, caps)| (id.to_owned(), caps)).collect();
        let state = PlanState {
            plans,
            present: EVERY_CLASS_PRESENT,
            absent_writes: Vec::new(),
            active: active.to_owned(),
            nominal,
            active_error: None,
            read_error: None,
            script: Vec::new(),
            writes: Vec::new(),
            class_writes: Vec::new(),
            reads: 0,
            hook: None,
            groups: Ok(three_groups()),
            tops: [None; CPU_CAP_CLASSES],
        };
        Self { state: Arc::new(Mutex::new(state)) }
    }

    fn state(&self) -> MutexGuard<'_, PlanState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The development laptop's plans on a Windows that has the setting for
    /// the classes in `present` only (Windows 10 is listed with the first
    /// two).
    pub fn laptop_with_classes(present: ClassPresence) -> Self {
        let plan = Self::laptop();
        plan.set_present(present);
        plan
    }

    /// Which classes this Windows has the setting for, from now on. A class
    /// that is absent reads as `0` and refuses a write as Windows does.
    pub fn set_present(&self, present: ClassPresence) {
        self.state().present = present;
    }

    /// Every write that was asked for a class this Windows has no setting
    /// for: the plan and the class. Empty when the engine never tried.
    pub fn absent_writes(&self) -> Vec<(String, usize)> {
        self.state().absent_writes.clone()
    }

    /// What `plan` holds on mains now; `None` when there is no such plan.
    pub fn caps(&self, plan: &str) -> Option<ClassCaps> {
        self.state().plans.iter().find(|(id, _)| id == plan).map(|(_, caps)| *caps)
    }

    /// Changes what `plan` holds, as somebody else would.
    pub fn set_caps(&self, plan: &str, caps: ClassCaps) {
        let mut state = self.state();
        match state.plans.iter_mut().find(|(id, _)| id == plan) {
            Some(held) => held.1 = caps,
            None => state.plans.push((plan.to_owned(), caps)),
        }
    }

    /// Makes `plan` the active one, as the user or Windows' power mode would.
    pub fn set_active(&self, plan: &str) {
        self.state().active = plan.to_owned();
    }

    /// The active plan's id.
    pub fn active(&self) -> String {
        self.state().active.clone()
    }

    /// Changes the nominal frequency Windows reports.
    pub fn set_nominal(&self, nominal: Option<u32>) {
        self.state().nominal = nominal;
    }

    /// Makes reading the active plan fail for `reason`, or work with `None`.
    pub fn fail_active(&self, reason: Option<&str>) {
        self.state().active_error = reason.map(str::to_owned);
    }

    /// Makes reading any plan's caps fail for `reason`, or work with `None`.
    pub fn fail_reads(&self, reason: Option<&str>) {
        self.state().read_error = reason.map(str::to_owned);
    }

    /// What the next writes do, in order.
    pub fn script_writes(&self, script: Vec<FakePlanWrite>) {
        self.state().script = script;
    }

    /// Runs `hook` at the start of every write, with the plan and the
    /// values, before anything changes: to see what else was true then.
    pub fn before_each_write(&self, hook: impl Fn(&str, &ClassCaps) + Send + Sync + 'static) {
        self.state().hook = Some(Arc::new(hook));
    }

    /// Every write asked for, in order, whatever came of it: the plan and
    /// the values.
    pub fn writes(&self) -> Vec<(String, ClassCaps)> {
        self.state().writes.clone()
    }

    /// How many times a plan's caps were read.
    pub fn reads(&self) -> u32 {
        self.state().reads
    }

    /// Every class written, in order, whatever came of it: the plan, the
    /// class and the value.
    pub fn class_writes(&self) -> Vec<(String, usize, u32)> {
        self.state().class_writes.clone()
    }

    /// How many writes asked for `class`.
    pub fn writes_of(&self, class: usize) -> usize {
        self.state().class_writes.iter().filter(|(_, written, _)| *written == class).count()
    }

    /// The machine's groups of cores from now on.
    pub fn set_groups(&self, groups: Vec<CoreGroup>) {
        self.state().groups = Ok(groups);
    }

    /// Makes reading the groups fail for `reason`.
    pub fn fail_groups(&self, reason: &str) {
        self.state().groups = Err(reason.to_owned());
    }

    /// The top the processor names for `class`.
    pub fn set_top(&self, class: usize, mhz: Option<u32>) {
        self.state().tops[class] = mhz;
    }

    /// The development laptop: its plans, Windows' three settings, and its
    /// two groups of cores (classes 1 and 0; none of class 2).
    pub fn laptop_groups() -> Self {
        let plan = Self::laptop();
        plan.set_groups(laptop_groups());
        plan
    }
}

impl PowerPlan for FakePowerPlan {
    fn active_plan(&self) -> Result<String, String> {
        let state = self.state();
        match &state.active_error {
            Some(reason) => Err(reason.clone()),
            None => Ok(state.active.clone()),
        }
    }

    fn mains_caps(&self, plan: &str) -> Result<PlanCaps, String> {
        let mut state = self.state();
        state.reads += 1;
        if let Some(reason) = &state.read_error {
            return Err(reason.clone());
        }
        let present = state.present;
        let found = state.plans.iter().find(|(id, _)| id == plan).map(|(_, caps)| *caps);
        found
            .map(|caps| PlanCaps::new(caps, present))
            .ok_or_else(|| format!("there is no power plan {plan}"))
    }

    fn write_mains_caps(&self, plan: &str, caps: &PlanCaps) -> Result<(), String> {
        let mhz = &caps.mhz;
        // Run without the state held, so that the hook may look at it.
        let hook = self.state().hook.clone();
        if let Some(hook) = hook {
            hook(plan, mhz);
        }
        let mut state = self.state();
        state.writes.push((plan.to_owned(), *mhz));
        for class in (0..CPU_CAP_CLASSES).filter(|&class| caps.present[class]) {
            state.class_writes.push((plan.to_owned(), class, mhz[class]));
        }
        // A class Windows has no setting for refuses a write, as Windows'
        // own call does; every such attempt is kept for the tests.
        let present = state.present;
        let asked_absent: Vec<usize> =
            (0..CPU_CAP_CLASSES).filter(|&class| caps.present[class] && !present[class]).collect();
        if !asked_absent.is_empty() {
            for class in &asked_absent {
                state.absent_writes.push((plan.to_owned(), *class));
            }
            return Err(format!("Windows has no setting for the classes {asked_absent:?}"));
        }
        let next =
            if state.script.is_empty() { FakePlanWrite::Taken } else { state.script.remove(0) };
        let Some(held) = state.plans.iter_mut().find(|(id, _)| id == plan) else {
            return Err(format!("there is no power plan {plan}"));
        };
        let written: Vec<usize> = (0..CPU_CAP_CLASSES).filter(|&class| caps.present[class]).collect();
        match next {
            FakePlanWrite::Taken => {
                for &class in &written {
                    held.1[class] = mhz[class];
                }
            }
            FakePlanWrite::Refused(reason) => return Err(reason),
            FakePlanWrite::Ignored => {}
            FakePlanWrite::Partly(classes) => {
                for &class in written.iter().take(classes) {
                    held.1[class] = mhz[class];
                }
                return Err(format!("the write failed after {classes} classes"));
            }
            FakePlanWrite::Becomes(caps) => held.1 = caps,
        }
        Ok(())
    }

    fn nominal_mhz(&self) -> Option<u32> {
        self.state().nominal
    }

    fn core_groups(&self) -> Result<Vec<CoreGroup>, String> {
        self.state().groups.clone()
    }

    fn top_mhz(&self, class: usize) -> Option<u32> {
        self.state().tops.get(class).copied().flatten()
    }
}
