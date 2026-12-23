//! Leaving an idle GPU alone ("The idle GPU" in `docs/ARCHITECTURE.md`).
//!
//! On a laptop with hybrid graphics Windows switches the discrete GPU off
//! while nothing uses it, and a question to the vendor's libraries wakes it
//! or keeps it from being switched off. So the service asks those libraries
//! about a GPU only while the GPU is [`GpuState::Awake`]: on, and in use or
//! watched. The state is worked out from what Windows itself says (the
//! device's power state and its own counters of the GPU's engines), which
//! asks nothing of the device. Everything here is pure.

use serde::{Deserialize, Serialize};

/// For how many seconds a GPU that is on must have been unused before the
/// service leaves it alone, so that a short pause in its work does not cost
/// a stretch of samples.
pub const REST_AFTER_UNUSED_SECONDS: u32 = 10;

/// The utilisation of any of a GPU's engines, in percent by Windows' own
/// counters, from which the GPU counts as in use.
pub const IN_USE_PERCENT: f64 = 1.0;

/// The use of a GPU by its own driver's reading, in percent, from which it
/// counts as in use whatever Windows' counters say. The service's own reading
/// of an unused GPU shows up as 2 % at most.
pub const IN_USE_BY_DRIVER_PERCENT: u32 = 10;

/// How the service treats a GPU in a pass of its sampler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuState {
    /// On, and in use or watched: sampled, watched and held as always. Also
    /// what an older service's samples read as.
    #[default]
    Awake,
    /// On, but unused for [`REST_AFTER_UNUSED_SECONDS`] and not watched: left
    /// alone, so that Windows can switch it off. Its sample has no readings.
    Resting,
    /// Windows says its device is not on: nothing asks the vendor's
    /// libraries about it. Its sample has no readings.
    PoweredDown,
}

impl GpuState {
    /// Whether the service's own periodic work may ask the vendor's
    /// libraries about the GPU.
    pub fn may_be_asked(self) -> bool {
        self == Self::Awake
    }
}

/// Work of the service's own on a GPU that must not be left, which keeps the
/// GPU sampled and watched whether or not anything uses it. Until 2026-12-22
/// anything this app had changed on a GPU did so; since the trial of that
/// day what is applied and settled does not ("Slice 2" of milestone 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeepsAwake {
    /// A tuning of this app's on the GPU has to be watched: it runs the fans,
    /// or what is applied is not known.
    Applied,
    /// An override of this app's in the GPU's driver key is still being
    /// checked, or something about it is owed.
    Override,
    /// An automatic apply on the GPU is still being settled, or the profiles
    /// have yet to follow a change of the power source.
    StartUpApply,
    /// The adapter budget is switched on: from a service of 2026-12-22 or
    /// earlier; the budget keeps nothing awake since.
    Budget,
    /// A calibration or a test is under way.
    Calibration,
}

/// What is known of a GPU in one pass, without asking the vendor's
/// libraries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GpuFacts {
    /// Whether Windows says the GPU's device is on (`D0`). `None` when that
    /// cannot be read: the GPU then counts as on.
    pub device_on: Option<bool>,
    /// Whether any of its engines was at [`IN_USE_PERCENT`] or more in the
    /// last second, by Windows' counters. `None` when they cannot be read
    /// for this GPU: it then counts as in use. Also `Some(true)` when the
    /// GPU's driver said so ([`IN_USE_BY_DRIVER_PERCENT`]).
    pub in_use: Option<bool>,
    /// Whether a display is attached to it. A GPU that drives a screen
    /// cannot be switched off, so leaving it alone gains nothing and costs
    /// its readings, and on an idle desktop its engines read under
    /// [`IN_USE_PERCENT`] for seconds on end (seen on the development
    /// laptop, whose discrete GPU drives the screen: 0.0 %). `None` when
    /// that cannot be told: it then counts as having one.
    pub has_display: Option<bool>,
    /// The service's own work on it that must not be left, if any.
    pub watched: Option<KeepsAwake>,
    /// For how many seconds in a row it has been known to be unused, this
    /// pass included; 0 while it is in use or that is not known. The engine
    /// counts it by the sampler's own interval, which may be under a second.
    pub unused_for_s: u32,
}

/// The state of a GPU from `facts`, and what keeps it awake when it is
/// awake only because it is watched.
///
/// In order: a GPU that is watched is awake, whatever Windows says of its
/// device (what this app changed is looked after as before); one whose
/// device is not on is powered down; one that has a display attached, or
/// of which that is not known, is awake however little it does; one that
/// is in use, or of which that is not known, is awake; one that has been
/// unused for [`REST_AFTER_UNUSED_SECONDS`] rests; until then it is awake.
pub fn gpu_state(facts: &GpuFacts) -> (GpuState, Option<KeepsAwake>) {
    if let Some(why) = facts.watched {
        // Named as what keeps it awake only where it would not be otherwise.
        let would_be = gpu_state(&GpuFacts { watched: None, ..*facts }).0;
        return (GpuState::Awake, (would_be != GpuState::Awake).then_some(why));
    }
    if facts.device_on == Some(false) {
        return (GpuState::PoweredDown, None);
    }
    if facts.has_display != Some(false) {
        return (GpuState::Awake, None);
    }
    if facts.in_use != Some(false) {
        return (GpuState::Awake, None);
    }
    if facts.unused_for_s >= REST_AFTER_UNUSED_SECONDS {
        (GpuState::Resting, None)
    } else {
        (GpuState::Awake, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A GPU with no display attached, as a hybrid laptop's discrete GPU is.
    fn facts(device_on: Option<bool>, in_use: Option<bool>, unused_for_s: u32) -> GpuFacts {
        GpuFacts { device_on, in_use, has_display: Some(false), watched: None, unused_for_s }
    }

    #[test]
    fn a_gpu_with_a_display_attached_never_rests() {
        // The desktop is idle and the engines read 0.0 %: with a screen on
        // it, it is awake all the same, for as long as that lasts.
        let screen = GpuFacts { has_display: Some(true), ..facts(Some(true), Some(false), 3_600) };
        assert_eq!(gpu_state(&screen), (GpuState::Awake, None));
        // Not known whether it has one: as if it had.
        let unknown = GpuFacts { has_display: None, ..facts(Some(true), Some(false), 3_600) };
        assert_eq!(gpu_state(&unknown), (GpuState::Awake, None));
        // Without one it rests.
        assert_eq!(gpu_state(&facts(Some(true), Some(false), 3_600)).0, GpuState::Resting);
        // A device that Windows says is off is off, display or not known.
        let off = GpuFacts { has_display: None, ..facts(Some(false), Some(false), 0) };
        assert_eq!(gpu_state(&off).0, GpuState::PoweredDown);
    }

    #[test]
    fn a_gpu_that_is_off_is_powered_down_and_one_that_is_used_is_awake() {
        assert_eq!(gpu_state(&facts(Some(false), Some(false), 0)).0, GpuState::PoweredDown);
        // Off is off, whatever the counters still say of the second before.
        assert_eq!(gpu_state(&facts(Some(false), Some(true), 0)).0, GpuState::PoweredDown);
        assert_eq!(gpu_state(&facts(Some(false), None, 99)).0, GpuState::PoweredDown);
        assert_eq!(gpu_state(&facts(Some(true), Some(true), 0)).0, GpuState::Awake);
    }

    #[test]
    fn an_unused_gpu_rests_after_ten_seconds_and_not_before() {
        assert_eq!(gpu_state(&facts(Some(true), Some(false), 9)).0, GpuState::Awake);
        assert_eq!(gpu_state(&facts(Some(true), Some(false), 10)).0, GpuState::Resting);
        assert_eq!(gpu_state(&facts(Some(true), Some(false), 3_600)).0, GpuState::Resting);
        assert_eq!(REST_AFTER_UNUSED_SECONDS, 10);
    }

    #[test]
    fn what_cannot_be_read_counts_as_on_and_in_use() {
        // No power state: on. No counters: in use. Both are what was built
        // before, so a machine that tells nothing loses nothing.
        assert_eq!(gpu_state(&facts(None, None, 0)).0, GpuState::Awake);
        assert_eq!(gpu_state(&facts(None, Some(false), 10)).0, GpuState::Resting);
        assert_eq!(gpu_state(&facts(Some(true), None, 99)).0, GpuState::Awake);
        // Nothing known at all, the display included: awake.
        assert_eq!(gpu_state(&GpuFacts::default()), (GpuState::Awake, None));
        let nothing = GpuFacts { unused_for_s: 3_600, ..GpuFacts::default() };
        assert_eq!(gpu_state(&nothing), (GpuState::Awake, None));
    }

    #[test]
    fn a_watched_gpu_is_awake_and_says_what_keeps_it_so_only_where_it_would_rest() {
        for why in [
            KeepsAwake::Applied,
            KeepsAwake::Override,
            KeepsAwake::StartUpApply,
            KeepsAwake::Budget,
            KeepsAwake::Calibration,
        ] {
            let resting = GpuFacts { watched: Some(why), ..facts(Some(true), Some(false), 60) };
            assert_eq!(gpu_state(&resting), (GpuState::Awake, Some(why)));
            let off = GpuFacts { watched: Some(why), ..facts(Some(false), Some(false), 60) };
            assert_eq!(gpu_state(&off), (GpuState::Awake, Some(why)));
            // In use anyway: awake, and nothing of this app's is to blame.
            let used = GpuFacts { watched: Some(why), ..facts(Some(true), Some(true), 0) };
            assert_eq!(gpu_state(&used), (GpuState::Awake, None));
        }
    }

    #[test]
    fn the_states_and_reasons_have_their_wire_names() {
        let name = |state: GpuState| serde_json::to_string(&state).unwrap();
        assert_eq!(name(GpuState::Awake), "\"awake\"");
        assert_eq!(name(GpuState::Resting), "\"resting\"");
        assert_eq!(name(GpuState::PoweredDown), "\"powered_down\"");
        assert_eq!(serde_json::to_string(&KeepsAwake::StartUpApply).unwrap(), "\"start_up_apply\"");
        assert_eq!(GpuState::default(), GpuState::Awake);
        assert!(GpuState::Awake.may_be_asked());
        assert!(!GpuState::Resting.may_be_asked() && !GpuState::PoweredDown.may_be_asked());
    }
}
