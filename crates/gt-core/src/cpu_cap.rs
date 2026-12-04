//! The cap on the processor's frequency: the CPU's lever of the adapter power
//! budget (`docs/ARCHITECTURE.md`, "The CPU's lever"), and since 2026-12-03
//! one limit for each group of cores ("The adapter budget without its rule,
//! and CPU limits for each group of cores").
//!
//! The cap is the mains value of Windows' power setting "Maximum processor
//! frequency" in the active power plan, one value for each efficiency class
//! of the processor's cores. A *group* is a class that has cores on the
//! machine. This module holds what every crate agrees on: the state on the
//! wire, the groups and their names, the range this app offers, and the rule
//! that a request only ever lowers. It reads and writes nothing.

use serde::{Deserialize, Serialize};

/// How many efficiency classes Windows has the setting for.
pub const CPU_CAP_CLASSES: usize = 3;
/// The lowest cap this app sets, in megahertz. This app's choice, not a
/// hardware value: the lowest that was tried on the development laptop.
pub const CPU_CAP_FLOOR_MHZ: u32 = 1_000;
/// The distance between two caps this app offers, in megahertz. This app's
/// choice.
pub const CPU_CAP_STEP_MHZ: u32 = 100;
/// The largest number taken for a cap at all, in megahertz: an input sanity
/// bound far above any processor's frequency, not a hardware value. A cap
/// above what the cores reach does nothing.
pub const CPU_CAP_SANITY_MHZ: u32 = 20_000;

/// The caps of one power plan on mains, one per efficiency class, in
/// megahertz. `0` is Windows' own way of saying "no cap".
pub type ClassCaps = [u32; CPU_CAP_CLASSES];

/// Which efficiency classes this Windows has the setting for, in the order
/// of the classes. Windows 10 is listed with the first two only. A class
/// that is absent is never written and never expected to hold a value; it
/// reads as `0` in every [`ClassCaps`].
pub type ClassPresence = [bool; CPU_CAP_CLASSES];

/// Every class there: what a Windows with all three settings has.
pub const EVERY_CLASS_PRESENT: ClassPresence = [true; CPU_CAP_CLASSES];

/// What one plan holds on mains, with the classes it holds them for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanCaps {
    /// One value per class, in megahertz (`0`: no cap); `0` for a class
    /// that is absent.
    pub mhz: ClassCaps,
    /// Which classes this Windows has the setting for.
    pub present: ClassPresence,
}

impl PlanCaps {
    /// `mhz` on the classes in `present`; every absent class is set to `0`
    /// whatever `mhz` says of it, so that two reads compare equal on what
    /// is there only.
    pub fn new(mhz: ClassCaps, present: ClassPresence) -> Self {
        Self { mhz: only_present(&mhz, &present), present }
    }

    /// `mhz` on every class in `present`.
    pub fn every(mhz: u32, present: ClassPresence) -> Self {
        Self::new([mhz; CPU_CAP_CLASSES], present)
    }

    /// The classes Windows has no setting for, by number.
    pub fn absent(&self) -> Vec<usize> {
        absent_classes(&self.present)
    }
}

/// `caps` with every class that is not in `present` set to `0`. Pure.
pub fn only_present(caps: &ClassCaps, present: &ClassPresence) -> ClassCaps {
    std::array::from_fn(|class| if present[class] { caps[class] } else { 0 })
}

/// The numbers of the classes that are not in `present`. Pure.
pub fn absent_classes(present: &ClassPresence) -> Vec<usize> {
    (0..CPU_CAP_CLASSES).filter(|&class| !present[class]).collect()
}

/// Why the cap cannot be set on a Windows that has no setting for class 0.
pub const NO_CLASS_ZERO: &str = "Windows has no setting \"maximum processor frequency\" for the \
     processor's first efficiency class here, so the cap on the processor's frequency cannot be \
     set on this Windows";

/// Whether this app has a cap applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CpuCapStatus {
    /// The cap cannot be set on this machine; the state's `reason` says why.
    Unavailable,
    /// This app has no cap applied.
    None,
    /// This app has a cap applied and is watching it.
    Applied,
}

/// Why a cap of this app's went away, or could not be set, by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CpuCapIncidentKind {
    /// The value in the active plan was no longer what this app wrote:
    /// somebody else changed it. Nothing was put back over their value.
    Dropped,
    /// The active plan became another one that already holds a lower cap.
    /// The cap was put back in the plan that was left, and the new plan was
    /// left as it is.
    PlanChanged,
    /// A cap a run of the service left behind was found at start and put
    /// back, or found gone and its entry closed.
    PutBackAtStart,
    /// An apply failed: the write was refused or did not read back. What had
    /// been written was put back.
    ApplyFailed,
    /// The values could not be put back. The detail says what the plan holds.
    PutBackFailed,
}

/// The newest thing that happened to a cap without the user asking for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuCapIncident {
    /// When, in seconds since 1970.
    pub at_unix_s: u64,
    /// What happened.
    pub kind: CpuCapIncidentKind,
    /// What was found, as a plain sentence.
    pub detail: String,
}

/// The cap as the service sees it now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuCapState {
    /// Whether this app has a cap applied, or cannot set one here.
    pub status: CpuCapStatus,
    /// Why the cap cannot be set; `None` unless the status is `unavailable`.
    pub reason: Option<String>,
    /// The active power plan's id, as Windows writes it; `None` when it
    /// could not be read.
    pub plan: Option<String>,
    /// The active plan's caps on mains now, one per efficiency class, in
    /// megahertz (`0`: no cap); `None` when they could not be read.
    pub mains_mhz: Option<ClassCaps>,
    /// The cap this app applied, in megahertz; `None` when it applied none.
    pub applied_mhz: Option<u32>,
    /// What the plan held for each class before this app's first change,
    /// which is what a put-back writes; `None` when nothing is applied.
    pub before_mhz: Option<ClassCaps>,
    /// When the cap was applied, in seconds since 1970.
    pub applied_at_unix_s: Option<u64>,
    /// The lowest cap a request may name, in megahertz.
    pub floor_mhz: u32,
    /// The distance between two caps a request may name, in megahertz.
    pub step_mhz: u32,
    /// The highest cap a request may name: the lowest cap the plan already
    /// holds on mains, because this app only lowers. `None` when the plan
    /// holds none, and then there is no upper end.
    pub highest_mhz: Option<u32>,
    /// The newest incident, if any.
    pub last_incident: Option<CpuCapIncident>,
    /// The efficiency classes this Windows has no setting for, by number
    /// (`0`, `1`, `2`). Their places in `mains_mhz` and `before_mhz` hold
    /// `0`, which then means "not on this Windows", never "no cap". Empty
    /// when every class is there, and when the plan could not be read; an
    /// older service never sends it, and every class was there for it.
    #[serde(default)]
    pub absent_classes: Vec<usize>,
    /// The groups of cores, one for each efficiency class that has cores on
    /// the machine, from the highest class down. `None` when they could not
    /// be read, and from an older service, which never sends them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups: Option<Vec<CpuGroupState>>,
}

/// A logical processor as Windows numbers it: its processor group and its
/// number within that group (the counters name it `<group>,<number>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct LogicalProcessor {
    /// The processor group.
    pub group: u16,
    /// The number within the group.
    pub number: u8,
}

/// One efficiency class of the processor's cores, as Windows reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreGroup {
    /// The efficiency class (`0` is the most efficient).
    pub class: usize,
    /// How many cores are of this class.
    pub cores: u32,
    /// Their logical processors, in order.
    pub logical_processors: Vec<LogicalProcessor>,
}

/// What this app calls a group of cores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoreGroupKind {
    /// The only class there is.
    All,
    /// The highest class that has cores.
    Performance,
    /// The lowest class that has cores.
    Efficiency,
    /// A class between the two.
    Middle,
}

impl CoreGroupKind {
    /// The word a user types for it on the command line.
    pub fn word(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Performance => "performance",
            Self::Efficiency => "efficiency",
            Self::Middle => "middle",
        }
    }

    /// The kind a word names, in any letter case.
    pub fn from_word(word: &str) -> Option<Self> {
        [Self::All, Self::Performance, Self::Efficiency, Self::Middle]
            .into_iter()
            .find(|kind| kind.word().eq_ignore_ascii_case(word))
    }

    /// The group's name for people: "Performance cores".
    pub fn name(self) -> &'static str {
        match self {
            Self::All => "All cores",
            Self::Performance => "Performance cores",
            Self::Efficiency => "Efficiency cores",
            Self::Middle => "Middle cores",
        }
    }
}

/// The kind of the group of `class` among the classes that have cores,
/// `classes`: `all` where there is one; otherwise the highest is
/// `performance`, the lowest `efficiency`, one between `middle`. Pure.
pub fn group_kind(class: usize, classes: &[usize]) -> CoreGroupKind {
    let (Some(&low), Some(&high)) = (classes.iter().min(), classes.iter().max()) else {
        return CoreGroupKind::All;
    };
    if low == high {
        CoreGroupKind::All
    } else if class >= high {
        CoreGroupKind::Performance
    } else if class <= low {
        CoreGroupKind::Efficiency
    } else {
        CoreGroupKind::Middle
    }
}

/// One group of cores as the service sees it now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuGroupState {
    /// The efficiency class.
    pub class: usize,
    /// What this app calls the group.
    pub kind: CoreGroupKind,
    /// How many cores it has.
    pub cores: u32,
    /// Its logical processors.
    pub logical_processors: Vec<LogicalProcessor>,
    /// The user's limit, in megahertz; `None`: no limit.
    pub limit_mhz: Option<u32>,
    /// The battery guard's hold, in megahertz; `None`: no hold.
    pub guard_mhz: Option<u32>,
    /// What the plan holds from this app for the class, the lower of the
    /// two; `None`: nothing of this app's.
    pub written_mhz: Option<u32>,
    /// What the plan held for the class before this app's first change
    /// (`0`: no limit); while nothing is applied, what it holds now. `None`
    /// when the plan could not be read.
    pub before_mhz: Option<u32>,
    /// The top of the clients' sliders: the highest frequency the processor
    /// names for a core of the group, rounded up to 100 MHz, else
    /// [`CPU_TOP_DEFAULT_MHZ`].
    pub top_mhz: u32,
}

/// One class's limit in a request: `mhz` `None` takes the limit away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuLimit {
    /// The efficiency class.
    pub class: usize,
    /// The limit in megahertz; `None`: no limit.
    pub mhz: Option<u32>,
}

/// A limit, or none, for each efficiency class Windows has the setting for.
pub type ClassLimits = [Option<u32>; CPU_CAP_CLASSES];

/// The top of a group's range where the processor names none, in megahertz.
pub const CPU_TOP_DEFAULT_MHZ: u32 = 6_000;

/// A group's top from the highest frequency the processor names for it
/// (CPUID leaf 16h's maximum, in megahertz): rounded up to a whole
/// [`CPU_CAP_STEP_MHZ`]; [`CPU_TOP_DEFAULT_MHZ`] for none or `0`. Pure.
pub fn group_top(named_mhz: Option<u32>) -> u32 {
    match named_mhz {
        Some(mhz) if mhz > 0 && mhz <= CPU_CAP_SANITY_MHZ => mhz.div_ceil(CPU_CAP_STEP_MHZ) * CPU_CAP_STEP_MHZ,
        _ => CPU_TOP_DEFAULT_MHZ,
    }
}

/// The highest speed each efficiency class's cores ran at in one reading,
/// in megahertz: one place per class; `None` where none was read.
pub type ClassSpeeds = [Option<u32>; CPU_CAP_CLASSES];

/// The highest speed of each class among `speeds` (one reading of each
/// logical processor, in megahertz), with the classes from `groups`. A
/// logical processor of no group, or of a class Windows has no setting
/// for, is left out. Pure.
pub fn class_speeds(groups: &[CoreGroup], speeds: &[(LogicalProcessor, u32)]) -> ClassSpeeds {
    let mut out: ClassSpeeds = [None; CPU_CAP_CLASSES];
    for (processor, mhz) in speeds {
        let Some(group) = groups.iter().find(|group| group.logical_processors.contains(processor)) else {
            continue;
        };
        if let Some(slot) = out.get_mut(group.class) {
            *slot = Some(slot.map_or(*mhz, |known| known.max(*mhz)));
        }
    }
    out
}

/// Checks a limit of `asked` MHz for one class against the range and
/// against `before`, what the plan held for that class before this app's
/// first change (`0`: no limit). Pure.
pub fn check_class_limit(asked: u32, before: u32) -> Result<(), CpuCapRefusal> {
    check_cpu_cap(asked, &[before, 0, 0])
}

/// Classes as words: `class 2`, `classes 0 and 1`. Pure.
pub fn classes_words(classes: &[usize]) -> String {
    let numbers = classes.iter().map(usize::to_string).collect::<Vec<_>>().join(" and ");
    if classes.len() == 1 {
        format!("class {numbers}")
    } else {
        format!("classes {numbers}")
    }
}

/// Why a cap is refused before anything is written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CpuCapRefusal {
    /// Below the floor.
    #[error("a cap of {asked} MHz is below {floor} MHz, the lowest this app sets")]
    BelowFloor {
        /// The cap asked for.
        asked: u32,
        /// The floor.
        floor: u32,
    },
    /// Not a whole step.
    #[error("a cap of {asked} MHz is not a whole step: caps are set in steps of {step} MHz")]
    OffGrid {
        /// The cap asked for.
        asked: u32,
        /// The step.
        step: u32,
    },
    /// Above the sanity bound.
    #[error("a cap of {asked} MHz is no processor frequency: the largest number taken is {bound} MHz")]
    Absurd {
        /// The cap asked for.
        asked: u32,
        /// The bound.
        bound: u32,
    },
    /// Above a cap the plan already holds.
    #[error(
        "a cap of {asked} MHz is above the {existing} MHz the power plan already holds on mains; \
         this app only lowers what is there"
    )]
    WouldRaise {
        /// The cap asked for.
        asked: u32,
        /// The lowest cap the plan holds.
        existing: u32,
    },
    /// A class that has no cores on this machine.
    #[error("this processor has no cores of efficiency class {class}; it has {has}")]
    NoSuchGroup {
        /// The class asked for.
        class: usize,
        /// The classes it has, in words.
        has: String,
    },
    /// The same class named twice in one request.
    #[error("efficiency class {class} is named twice")]
    Repeated {
        /// The class.
        class: usize,
    },
}

/// The lowest cap among `caps` that is a cap at all (`0` is none).
pub fn lowest_cap(caps: &ClassCaps) -> Option<u32> {
    caps.iter().copied().filter(|&mhz| mhz != 0).min()
}

/// Checks a cap of `asked` MHz against the range this app offers and against
/// `before`, what the plan held on mains before this app's first change.
/// Pure. `Ok` means the request only lowers and may be written.
pub fn check_cpu_cap(asked: u32, before: &ClassCaps) -> Result<(), CpuCapRefusal> {
    if asked > CPU_CAP_SANITY_MHZ {
        return Err(CpuCapRefusal::Absurd { asked, bound: CPU_CAP_SANITY_MHZ });
    }
    if asked < CPU_CAP_FLOOR_MHZ {
        return Err(CpuCapRefusal::BelowFloor { asked, floor: CPU_CAP_FLOOR_MHZ });
    }
    if asked % CPU_CAP_STEP_MHZ != 0 {
        return Err(CpuCapRefusal::OffGrid { asked, step: CPU_CAP_STEP_MHZ });
    }
    match lowest_cap(before) {
        Some(existing) if asked > existing => Err(CpuCapRefusal::WouldRaise { asked, existing }),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_range_is_the_floor_upwards_in_whole_steps() {
        let none = [0, 0, 0];
        assert_eq!(check_cpu_cap(1_000, &none), Ok(()));
        assert_eq!(check_cpu_cap(3_000, &none), Ok(()));
        assert_eq!(check_cpu_cap(20_000, &none), Ok(()));
        assert_eq!(check_cpu_cap(900, &none), Err(CpuCapRefusal::BelowFloor { asked: 900, floor: 1_000 }));
        assert_eq!(check_cpu_cap(0, &none), Err(CpuCapRefusal::BelowFloor { asked: 0, floor: 1_000 }));
        assert_eq!(check_cpu_cap(3_050, &none), Err(CpuCapRefusal::OffGrid { asked: 3_050, step: 100 }));
        assert_eq!(check_cpu_cap(20_100, &none), Err(CpuCapRefusal::Absurd { asked: 20_100, bound: 20_000 }));
    }

    #[test]
    fn a_request_never_raises_what_the_plan_already_holds() {
        // One class is capped already: the lowest cap there is the upper end.
        let before = [0, 2_500, 4_000];
        assert_eq!(lowest_cap(&before), Some(2_500));
        assert_eq!(check_cpu_cap(2_500, &before), Ok(()));
        assert_eq!(check_cpu_cap(2_000, &before), Ok(()));
        assert_eq!(
            check_cpu_cap(2_600, &before),
            Err(CpuCapRefusal::WouldRaise { asked: 2_600, existing: 2_500 })
        );
        assert_eq!(lowest_cap(&[0, 0, 0]), None);
    }

    #[test]
    fn every_refusal_is_a_sentence_with_its_numbers() {
        let text = check_cpu_cap(2_600, &[0, 2_500, 0]).unwrap_err().to_string();
        assert!(text.contains("2600 MHz") && text.contains("2500 MHz") && text.contains("only lowers"), "{text}");
        let text = check_cpu_cap(500, &[0, 0, 0]).unwrap_err().to_string();
        assert!(text.contains("500 MHz") && text.contains("1000 MHz"), "{text}");
    }

    #[test]
    fn the_state_round_trips_with_every_field_named() {
        let state = CpuCapState {
            status: CpuCapStatus::Applied,
            reason: None,
            plan: Some("381b4222-f694-41f0-9685-ff5bb260df2e".into()),
            mains_mhz: Some([3_000, 3_000, 3_000]),
            applied_mhz: Some(3_000),
            before_mhz: Some([0, 0, 0]),
            applied_at_unix_s: Some(1_764_050_000),
            floor_mhz: CPU_CAP_FLOOR_MHZ,
            step_mhz: CPU_CAP_STEP_MHZ,
            highest_mhz: None,
            last_incident: None,
            absent_classes: vec![2],
            groups: None,
        };
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(json["status"], "applied");
        assert_eq!(json["mains_mhz"], serde_json::json!([3000, 3000, 3000]));
        assert_eq!(json["absent_classes"], serde_json::json!([2]));
        assert!(json["highest_mhz"].is_null() && json["last_incident"].is_null());
        assert!(json.get("groups").is_none(), "groups not read are not said");
        assert_eq!(serde_json::from_value::<CpuCapState>(json.clone()).unwrap(), state);
        // An older service sends no list: every class is there.
        let mut older = json;
        older.as_object_mut().unwrap().remove("absent_classes");
        let read = serde_json::from_value::<CpuCapState>(older).unwrap();
        assert!(read.absent_classes.is_empty());
        assert!(read.groups.is_none());
    }

    #[test]
    fn groups_are_named_by_their_place_among_the_classes_with_cores() {
        assert_eq!(group_kind(1, &[1]), CoreGroupKind::All);
        assert_eq!(group_kind(0, &[0]), CoreGroupKind::All);
        assert_eq!(group_kind(1, &[0, 1]), CoreGroupKind::Performance);
        assert_eq!(group_kind(0, &[0, 1]), CoreGroupKind::Efficiency);
        assert_eq!(group_kind(2, &[0, 1, 2]), CoreGroupKind::Performance);
        assert_eq!(group_kind(1, &[0, 1, 2]), CoreGroupKind::Middle);
        assert_eq!(group_kind(0, &[0, 2]), CoreGroupKind::Efficiency);
        assert_eq!(CoreGroupKind::from_word("Performance"), Some(CoreGroupKind::Performance));
        assert_eq!(CoreGroupKind::from_word("big"), None);
        assert_eq!(serde_json::to_value(CoreGroupKind::Middle).unwrap(), "middle");
    }

    #[test]
    fn a_group_top_is_rounded_up_and_has_a_default() {
        assert_eq!(group_top(Some(5_400)), 5_400);
        assert_eq!(group_top(Some(5_401)), 5_500);
        assert_eq!(group_top(Some(3_750)), 3_800);
        assert_eq!(group_top(Some(0)), CPU_TOP_DEFAULT_MHZ);
        assert_eq!(group_top(None), CPU_TOP_DEFAULT_MHZ);
        assert_eq!(group_top(Some(90_000)), CPU_TOP_DEFAULT_MHZ);
    }

    #[test]
    fn a_class_limit_only_lowers_that_class() {
        assert_eq!(check_class_limit(4_500, 0), Ok(()));
        assert_eq!(check_class_limit(3_000, 3_000), Ok(()));
        assert_eq!(
            check_class_limit(3_100, 3_000),
            Err(CpuCapRefusal::WouldRaise { asked: 3_100, existing: 3_000 })
        );
        assert!(check_class_limit(900, 0).is_err());
        assert_eq!(classes_words(&[2]), "class 2");
        assert_eq!(classes_words(&[0, 1]), "classes 0 and 1");
    }

    #[test]
    fn the_speeds_come_to_the_highest_of_each_class() {
        let lp = |number| LogicalProcessor { group: 0, number };
        let groups = vec![
            CoreGroup { class: 1, cores: 1, logical_processors: vec![lp(0), lp(1)] },
            CoreGroup { class: 0, cores: 2, logical_processors: vec![lp(2), lp(3)] },
        ];
        let read = [(lp(0), 4_300), (lp(1), 4_500), (lp(2), 3_000), (lp(3), 2_900), (lp(9), 9_000)];
        assert_eq!(class_speeds(&groups, &read), [Some(3_000), Some(4_500), None]);
        assert_eq!(class_speeds(&groups, &[]), [None, None, None]);
    }

    #[test]
    fn a_group_state_and_a_limit_round_trip() {
        let group = CpuGroupState {
            class: 1,
            kind: CoreGroupKind::Performance,
            cores: 8,
            logical_processors: vec![LogicalProcessor { group: 0, number: 0 }],
            limit_mhz: Some(4_500),
            guard_mhz: None,
            written_mhz: Some(4_500),
            before_mhz: Some(0),
            top_mhz: 5_400,
        };
        let json = serde_json::to_value(&group).unwrap();
        assert!(json["guard_mhz"].is_null());
        assert_eq!(json["logical_processors"][0], serde_json::json!({ "group": 0, "number": 0 }));
        assert_eq!(serde_json::from_value::<CpuGroupState>(json).unwrap(), group);
        let limit: CpuLimit = serde_json::from_str(r#"{"class":0,"mhz":null}"#).unwrap();
        assert_eq!(limit, CpuLimit { class: 0, mhz: None });
    }

    #[test]
    fn an_absent_class_reads_as_zero_and_compares_on_what_is_there() {
        let present = [true, true, false];
        let caps = PlanCaps::new([3_000, 3_000, 4_000], present);
        assert_eq!(caps.mhz, [3_000, 3_000, 0]);
        assert_eq!(caps, PlanCaps::every(3_000, present));
        assert_eq!(caps.absent(), vec![2]);
        assert_eq!(absent_classes(&EVERY_CLASS_PRESENT), Vec::<usize>::new());
        assert_eq!(only_present(&[1, 2, 3], &[true, false, false]), [1, 0, 0]);
        // An absent class is no cap to `lowest_cap`, so it never bounds a request.
        assert_eq!(lowest_cap(&caps.mhz), Some(3_000));
    }
}
