//! Driver power-policy table entries.
//!
//! A policy caps one monitored quantity (a power or a current). Values are
//! kept raw, in the unit the entry declares, exactly as the driver gave them.

use serde::{Deserialize, Serialize};

/// Unit of a policy's raw values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerPolicyUnit {
    /// Raw values are milliwatts.
    Milliwatt,
    /// Raw values are milliamperes.
    Milliampere,
}

/// What a policy governs, as far as it could be worked out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerPolicyRole {
    /// Total power drawn by the board.
    TotalBoardPower,
    /// Current drawn at the board input.
    BoardInputCurrent,
    /// The GPU core supply rail.
    CoreRail,
    /// The video memory supply rail.
    MemoryRail,
    /// Anything not identified.
    Other,
}

/// One entry of the driver's power-policy table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowerPolicyEntry {
    /// Zero-based position in the driver's table.
    pub index: u32,
    /// Driver-specific policy type code, undecoded.
    pub policy_type: u32,
    /// Unit of the raw values below.
    pub unit: PowerPolicyUnit,
    /// Lowest limit accepted, raw.
    pub min_raw: Option<u32>,
    /// Factory default limit, raw.
    pub default_raw: Option<u32>,
    /// Highest limit accepted, raw.
    pub max_raw: Option<u32>,
    /// Limit in force right now, raw.
    pub current_raw: Option<u32>,
    /// Driver-specific kind code of the monitor the policy watches.
    pub monitor_kind: Option<u32>,
    /// Identifier of the monitor the policy watches.
    pub monitor_id: Option<u32>,
    /// What the policy governs.
    pub role: PowerPolicyRole,
    /// True when the limits are placeholder "no limit" values, not real ones.
    pub is_sentinel: bool,
}

impl PowerPolicyEntry {
    /// Current limit in milliwatts, when it is a real power value.
    pub fn current_power_mw(&self) -> Option<u32> {
        if self.is_sentinel || self.unit != PowerPolicyUnit::Milliwatt {
            return None;
        }
        self.current_raw
    }

    /// Current limit in milliamperes, when it is a real current value.
    pub fn current_current_ma(&self) -> Option<u32> {
        if self.is_sentinel || self.unit != PowerPolicyUnit::Milliampere {
            return None;
        }
        self.current_raw
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(unit: PowerPolicyUnit, is_sentinel: bool) -> PowerPolicyEntry {
        PowerPolicyEntry {
            index: 0,
            policy_type: 1,
            unit,
            min_raw: Some(50_000),
            default_raw: Some(100_000),
            max_raw: Some(120_000),
            current_raw: Some(110_000),
            monitor_kind: None,
            monitor_id: Some(3),
            role: PowerPolicyRole::TotalBoardPower,
            is_sentinel,
        }
    }

    #[test]
    fn typed_accessors_respect_unit_and_sentinel() {
        let watts = entry(PowerPolicyUnit::Milliwatt, false);
        assert_eq!(watts.current_power_mw(), Some(110_000));
        assert_eq!(watts.current_current_ma(), None);
        let amps = entry(PowerPolicyUnit::Milliampere, false);
        assert_eq!(amps.current_current_ma(), Some(110_000));
        assert_eq!(amps.current_power_mw(), None);
        assert_eq!(entry(PowerPolicyUnit::Milliwatt, true).current_power_mw(), None);
    }

    #[test]
    fn enums_are_plain_snake_case_strings() {
        let json = serde_json::to_value(entry(PowerPolicyUnit::Milliampere, false)).unwrap();
        assert_eq!(json["unit"], "milliampere");
        assert_eq!(json["role"], "total_board_power");
        assert!(json["monitor_kind"].is_null());
        assert_eq!(
            serde_json::to_string(&PowerPolicyRole::BoardInputCurrent).unwrap(),
            "\"board_input_current\""
        );
    }

    #[test]
    fn json_round_trip() {
        let e = entry(PowerPolicyUnit::Milliwatt, true);
        let text = serde_json::to_string(&e).unwrap();
        assert_eq!(serde_json::from_str::<PowerPolicyEntry>(&text).unwrap(), e);
    }
}
