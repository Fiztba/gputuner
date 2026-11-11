//! Vendor-neutral reasons a GPU is running below its requested performance.

use serde::{Deserialize, Serialize};

/// One reason the GPU's clocks are being held down.
///
/// Backends decode their vendor mask into these. Serialised as a plain
/// `snake_case` string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimiterReason {
    /// The vendor explicitly reports that nothing is limiting.
    None,
    /// A power limit (software cap or platform budget) is active.
    Power,
    /// A software thermal limit is active.
    Thermal,
    /// A hardware thermal protection is active.
    ThermalHardware,
    /// An external power-brake signal is asserted.
    PowerBrake,
    /// Voltage is being held for reliability reasons.
    VoltageReliability,
    /// A board-level operating limit (for example a board voltage limit) is
    /// being enforced.
    BoardLimit,
    /// Clocks are locked by a user or application setting.
    LockedClocks,
    /// Clocks are held to match another GPU.
    Sync,
    /// Clocks are constrained by display timing requirements.
    DisplayClock,
    /// The GPU is idle, so clocks are lowered.
    Idle,
    /// A vendor bit this build does not have a name for.
    Other,
}

/// The decoded limiter state of one GPU at one moment.
///
/// `reasons` is always sorted and free of duplicates, including after
/// deserialisation. `raw_mask` keeps the undecoded vendor bits for the
/// compatibility report.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "RawLimiterReasons")]
pub struct LimiterReasons {
    reasons: Vec<LimiterReason>,
    raw_mask: u64,
}

/// Wire shape, normalised on the way in.
#[derive(Deserialize)]
struct RawLimiterReasons {
    #[serde(default)]
    reasons: Vec<LimiterReason>,
    #[serde(default)]
    raw_mask: u64,
}

impl From<RawLimiterReasons> for LimiterReasons {
    fn from(raw: RawLimiterReasons) -> Self {
        Self::new(raw.reasons, raw.raw_mask)
    }
}

impl LimiterReasons {
    /// Builds a set from decoded reasons in any order, with the raw vendor mask.
    pub fn new(reasons: impl IntoIterator<Item = LimiterReason>, raw_mask: u64) -> Self {
        let mut reasons: Vec<LimiterReason> = reasons.into_iter().collect();
        reasons.sort_unstable();
        reasons.dedup();
        Self { reasons, raw_mask }
    }

    /// The decoded reasons, sorted and de-duplicated.
    pub fn reasons(&self) -> &[LimiterReason] {
        &self.reasons
    }

    /// The vendor's mask exactly as read.
    pub fn raw_mask(&self) -> u64 {
        self.raw_mask
    }

    /// True when the set contains `reason`.
    pub fn contains(&self, reason: LimiterReason) -> bool {
        self.reasons.binary_search(&reason).is_ok()
    }

    /// True when anything is limiting: at least one reason other than
    /// [`LimiterReason::None`] is present. An empty set means "unknown or
    /// nothing reported" and is not limiting.
    pub fn is_limiting(&self) -> bool {
        self.reasons.iter().any(|r| *r != LimiterReason::None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use LimiterReason as R;

    #[test]
    fn new_sorts_and_dedups() {
        let l = LimiterReasons::new([R::Thermal, R::Power, R::Thermal, R::Idle, R::Power], 0x23);
        assert_eq!(l.reasons(), &[R::Power, R::Thermal, R::Idle]);
        assert_eq!(l.raw_mask(), 0x23);
        assert!(l.contains(R::Idle));
        assert!(!l.contains(R::Sync));
    }

    #[test]
    fn is_limiting_ignores_none_and_empty() {
        assert!(!LimiterReasons::default().is_limiting());
        assert!(!LimiterReasons::new([R::None], 0).is_limiting());
        assert!(LimiterReasons::new([R::None, R::PowerBrake], 4).is_limiting());
        assert!(LimiterReasons::new([R::Other], 1 << 40).is_limiting());
    }

    #[test]
    fn json_shape_is_plain_snake_case() {
        let l = LimiterReasons::new([R::VoltageReliability, R::ThermalHardware], 9);
        let json = serde_json::to_value(&l).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"reasons": ["thermal_hardware", "voltage_reliability"], "raw_mask": 9})
        );
        let back: LimiterReasons = serde_json::from_value(json).unwrap();
        assert_eq!(back, l);
    }

    #[test]
    fn board_limit_is_its_own_reason_on_the_wire() {
        let l = LimiterReasons::new([R::BoardLimit, R::VoltageReliability], 0x600);
        let json = serde_json::to_value(&l).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"reasons": ["voltage_reliability", "board_limit"], "raw_mask": 0x600})
        );
        assert_eq!(serde_json::from_value::<LimiterReasons>(json).unwrap(), l);
        assert!(l.is_limiting());
    }

    #[test]
    fn deserialising_normalises_unsorted_input() {
        let json = serde_json::json!({"reasons": ["idle", "power", "idle", "display_clock"], "raw_mask": 0});
        let l: LimiterReasons = serde_json::from_value(json).unwrap();
        assert_eq!(l.reasons(), &[R::Power, R::DisplayClock, R::Idle]);
    }
}
