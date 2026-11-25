//! The cap on the processor's frequency: the CPU's lever of the adapter power
//! budget (`docs/ARCHITECTURE.md`, "The CPU's lever").
//!
//! The cap is the mains value of Windows' power setting "Maximum processor
//! frequency" in the active power plan, the same number for each of the
//! efficiency classes Windows has the setting for. This module holds what
//! every crate agrees on: the state on the wire, the range this app offers,
//! and the rule that a request only ever lowers. It reads and writes nothing.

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
        };
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(json["status"], "applied");
        assert_eq!(json["mains_mhz"], serde_json::json!([3000, 3000, 3000]));
        assert!(json["highest_mhz"].is_null() && json["last_incident"].is_null());
        assert_eq!(serde_json::from_value::<CpuCapState>(json).unwrap(), state);
    }
}
