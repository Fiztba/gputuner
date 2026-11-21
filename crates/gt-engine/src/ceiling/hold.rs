//! The hold: while a ceiling of this app's is in force, the service keeps
//! the `total_board_power` policy's own limit at the factory maximum ("A
//! ceiling that is not inert" and "The hold" in "The power-ceiling
//! override" of `docs/ARCHITECTURE.md`). This module decides, and is pure:
//! the caller reads the override journal, the key, the run of Windows, what
//! this app has applied, the power limit and the map, and carries out the
//! decision ([`crate::Engine::hold_ceilings`]).
//!
//! On the development laptop the platform controller follows the board
//! power maximum: with no limit applied, a raised ceiling is in force as
//! soon as the driver has loaded. The hold brings the power limit back down
//! to the factory maximum, and looks again at every tick of the watch,
//! because a driver reset drops the policy's own limit.
//!
//! In this order ([`decide_hold`]):
//!
//! 1. No raise of this app's is held by the driver (brief P18-S, part D:
//!    the hold is tied to what the driver reports, not to the run of
//!    Windows): there is no override journal, it is the proof's (the proof
//!    lowers, and needs no hold), the override is not `written`, `on_trial`,
//!    `kept` or `removal_pending`, the journal wrote no board power
//!    maximum, or the driver does not report the board power maximum the
//!    journal wrote. That covers the time between a removal and the next
//!    driver load, while the driver still holds the raise.
//! 2. The GPU does not answer: its power limit could not be read. Nothing
//!    is done now.
//! 3. What this app has applied to the GPU is not known: the hold cannot
//!    run (a failure).
//! 4. This app has a power limit applied: nothing is done, whatever its
//!    value, above the factory maximum included (a client with the
//!    `override` level may apply one up to the ceiling). It is the apply's
//!    watch that looks after it; once the apply is dropped (its value
//!    changed, a driver reset) or put back, nothing is applied any more and
//!    the next look holds again.
//! 5. There is no map, so no factory maximum to hold at: the hold cannot
//!    run (a failure). So too when the map holds no board power policy in
//!    milliwatts. A board power maximum the driver reports at or below the
//!    map's factory maximum needs no hold.
//! 6. The platform controller's GPU target reads above the factory
//!    maximum (on a machine whose backend reports one): it is written back
//!    to the factory maximum and read back, and since that write clears
//!    the policy's own limit, the power limit is then held by the two
//!    steps below in the same look. The hold never raises a target.
//! 7. The power limit reads at or below the factory maximum: it is held.
//!    A policy that holds no limit of its own reads as its maximum, which
//!    with a raised ceiling lies above the factory maximum.
//! 8. Otherwise the power limit is written at the factory maximum.

use gt_core::{
    OverrideStatus, PowerMap, PowerPolicyRole, PowerPolicyUnit, TuningState, TuningStatus,
};

use super::journal::OverrideJournal;

/// How many ticks in a row the hold may fail before the override is
/// removed: three.
pub const HOLD_FAILURES: u32 = 3;

/// What the hold comes to on one GPU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hold {
    /// No ceiling of this app's is in force there, for the reason given.
    /// Nothing is done, and nothing is logged.
    NoCeiling(&'static str),
    /// Nothing is done now, for the reason given, and nothing is logged:
    /// the GPU does not answer, or this app has a power limit applied.
    Waits(String),
    /// The power limit reads at or below the factory maximum: it is held,
    /// and nothing is written.
    Held {
        /// What the power limit reads, in milliwatts.
        reading_mw: i64,
        /// The factory maximum of the board power, in milliwatts.
        factory_mw: u32,
    },
    /// The platform controller's GPU target reads above the factory
    /// maximum: it is written back to the factory maximum and read back,
    /// and the power limit is then held as [`Hold::Held`] and
    /// [`Hold::Write`] say, from a fresh read.
    Target {
        /// What the GPU target reads, in milliwatts.
        target_mw: u32,
        /// The factory maximum of the board power, in milliwatts: the value
        /// to write.
        factory_mw: u32,
    },
    /// The power limit reads above the factory maximum: it is written at
    /// the factory maximum and read back.
    Write {
        /// What the power limit reads, in milliwatts.
        reading_mw: i64,
        /// The factory maximum of the board power, in milliwatts: the value
        /// to write.
        factory_mw: u32,
    },
    /// The hold cannot run, for the reason given. That counts as a failure.
    Cannot(String),
}

/// What the hold is decided from, besides the map.
#[derive(Debug, Clone)]
pub struct HoldInputs<'a> {
    /// The override journal of the GPU, as it was read (`None` when there
    /// is none).
    pub journal: Option<&'a OverrideJournal>,
    /// The override's status, as [`crate::Engine::override_state`] judges
    /// it from the journal and the key.
    pub status: OverrideStatus,
    /// The `total_board_power` maximum the driver reports now, in
    /// milliwatts; `None` when it could not be read.
    pub driver_max_mw: Option<u32>,
    /// What this app has applied to the GPU.
    pub applied: &'a TuningState,
    /// What the backend's `power_limit` control reads, in milliwatts, or
    /// why it could not be read (the GPU does not answer).
    pub reading_mw: Result<i64, String>,
    /// What the platform controller's GPU target reads, in milliwatts;
    /// `None` on a machine without one, or when it could not be read. Only
    /// looked at once steps 1 to 5 have passed, so the caller may read it
    /// only then.
    pub target_mw: Option<u32>,
}

/// Why there is no raise of this app's to hold: the journal, the
/// override's status and the board power maximum the driver reports decide
/// it (step 1). `Ok` when there is one. Pure.
pub fn ceiling_in_force(
    journal: Option<&OverrideJournal>,
    status: OverrideStatus,
    driver_max_mw: Option<u32>,
) -> Result<(), &'static str> {
    let Some(journal) = journal else { return Err("there is no override journal") };
    if journal.proof {
        return Err("the proof needs no hold: it lowers");
    }
    let own = matches!(
        status,
        OverrideStatus::Written
            | OverrideStatus::OnTrial
            | OverrideStatus::Kept
            | OverrideStatus::RemovalPending
    );
    if !own {
        return Err("no ceiling of GPUTuner's is in the key or held by the driver");
    }
    let Some(written) = journal.board_max_written() else {
        return Err("the override raises no board power maximum");
    };
    if driver_max_mw != Some(written) {
        return Err("the driver does not report the board power maximum GPUTuner wrote");
    }
    Ok(())
}

/// Steps 1 to 4: what the hold comes to before the map is needed, or
/// `None` when the map decides. Pure.
pub fn before_map(inputs: &HoldInputs<'_>) -> Option<Hold> {
    if let Err(why) = ceiling_in_force(inputs.journal, inputs.status, inputs.driver_max_mw) {
        return Some(Hold::NoCeiling(why));
    }
    if let Err(why) = &inputs.reading_mw {
        return Some(Hold::Waits(format!("the GPU does not answer: its power limit {why}")));
    }
    match inputs.applied.status {
        TuningStatus::Unknown => {
            return Some(Hold::Cannot(
                "what GPUTuner has applied to this GPU is not known, so it cannot tell whether a \
                 power limit is applied"
                    .to_owned(),
            ))
        }
        TuningStatus::Applied => {
            let limit = inputs.applied.applied.as_ref().and_then(|values| values.power_limit_mw);
            if limit.is_some() {
                return Some(Hold::Waits("GPUTuner has a power limit applied".to_owned()));
            }
        }
        _ => {}
    }
    None
}

/// Decides the hold on one GPU from `inputs` and the map built now (`Err`
/// is why there is none). Pure.
pub fn decide_hold(inputs: &HoldInputs<'_>, map: Result<&PowerMap, String>) -> Hold {
    if let Some(decided) = before_map(inputs) {
        return decided;
    }
    let map = match map {
        Ok(map) => map,
        Err(why) => {
            return Hold::Cannot(format!(
                "there is no map of the firmware image, so there is no factory maximum to hold it \
                 at ({why})"
            ))
        }
    };
    let board = map.policy_with_role(PowerPolicyRole::TotalBoardPower);
    let Some(board) = board.filter(|board| board.unit == PowerPolicyUnit::Milliwatt) else {
        return Hold::Cannot(
            "the map of the firmware image holds no total board power policy in watts, so there \
             is no factory maximum to hold it at"
                .to_owned(),
        );
    };
    let factory_mw = board.max.factory;
    if inputs.driver_max_mw.is_none_or(|max| max <= factory_mw) {
        return Hold::NoCeiling("the driver reports no board power maximum above the factory one");
    }
    // `before_map` has seen the reading.
    let Ok(reading_mw) = inputs.reading_mw else {
        return Hold::Waits("the GPU does not answer".to_owned());
    };
    if let Some(target_mw) = inputs.target_mw.filter(|&target| target > factory_mw) {
        return Hold::Target { target_mw, factory_mw };
    }
    if reading_mw <= i64::from(factory_mw) {
        Hold::Held { reading_mw, factory_mw }
    } else {
        Hold::Write { reading_mw, factory_mw }
    }
}

#[cfg(test)]
#[path = "hold_tests.rs"]
mod tests;
