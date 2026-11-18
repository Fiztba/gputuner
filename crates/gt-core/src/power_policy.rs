//! What decides a GPU's power limit, as it was read at one moment.
//!
//! The driver keeps a table of power policies. A policy caps one monitored
//! quantity (a power or a current). Values are kept raw, in the unit the
//! entry declares, exactly as the driver gave them. On a laptop that shares
//! one power budget between CPU and GPU, a platform controller sets the
//! GPU's limit from moment to moment; its values are read alongside.
//!
//! [`PowerReading`] holds all of it, and names where the limit in force was
//! read ([`PowerLimitSource`]). Which source that is, is one rule:
//! [`PowerLimitCandidates::in_force`]. Nothing here writes anything.

use serde::{Deserialize, Serialize};

/// Unit of a policy's raw values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerPolicyUnit {
    /// Raw values are milliwatts.
    Milliwatt,
    /// Raw values are milliamperes.
    Milliampere,
    /// The driver gave a unit code this build does not know. The raw values
    /// are kept, and the policy never gets a role.
    Other,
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
    /// Anything not identified. A policy without a role is never a control.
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
    /// Limit in force right now, raw. `None` when it could not be read, and
    /// when the driver holds no limit of its own for this policy.
    pub current_raw: Option<u32>,
    /// Index of the monitor channel the policy watches.
    pub channel: Option<u32>,
    /// Driver-specific kind code of that channel.
    pub monitor_kind: Option<u32>,
    /// Identifier of what that channel measures.
    pub monitor_id: Option<u32>,
    /// What the policy governs.
    pub role: PowerPolicyRole,
    /// True when the limits are placeholder "no limit" values, not real ones.
    pub placeholder: bool,
}

impl PowerPolicyEntry {
    /// Current limit in milliwatts, when it is a real power value.
    pub fn current_power_mw(&self) -> Option<u32> {
        if self.placeholder || self.unit != PowerPolicyUnit::Milliwatt {
            return None;
        }
        self.current_raw
    }

    /// Current limit in milliamperes, when it is a real current value.
    pub fn current_current_ma(&self) -> Option<u32> {
        if self.placeholder || self.unit != PowerPolicyUnit::Milliampere {
            return None;
        }
        self.current_raw
    }
}

/// Where the power limit in force was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerLimitSource {
    /// The vendor's management interface: the limit a user sets there.
    Management,
    /// The platform controller's GPU target.
    PlatformController,
    /// The total-board-power policy's own limit.
    Policy,
    /// The limit the driver reports as enforced, which counts every limiter.
    Enforced,
}

impl PowerLimitSource {
    /// The wire name, identical to the JSON string.
    pub const fn as_str(self) -> &'static str {
        match self {
            PowerLimitSource::Management => "management",
            PowerLimitSource::PlatformController => "platform_controller",
            PowerLimitSource::Policy => "policy",
            PowerLimitSource::Enforced => "enforced",
        }
    }
}

/// What each possible source gave for the power limit in force, in
/// milliwatts. `None` for a source that does not exist on the machine, could
/// not be read, or holds no limit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PowerLimitCandidates {
    /// The vendor's management limit.
    pub management_mw: Option<u32>,
    /// The platform controller's GPU target.
    pub platform_target_mw: Option<u32>,
    /// The total-board-power policy's own limit.
    pub policy_mw: Option<u32>,
    /// The limit the driver reports as enforced.
    pub enforced_mw: Option<u32>,
}

impl PowerLimitCandidates {
    /// The power limit in force: the lowest of the sources that answered,
    /// with its source. The GPU obeys the lowest of its limiters, so a
    /// policy limit below the platform controller's target is the limit in
    /// force, and the other way round. Of two that are equally low, the
    /// source is the one that comes first in the order the contract fixes:
    /// management limit, platform controller's GPU target, the policy's own
    /// limit, the enforced limit. `None` when no source answered.
    pub fn in_force(&self) -> Option<(u32, PowerLimitSource)> {
        let ordered = [
            (self.management_mw, PowerLimitSource::Management),
            (self.platform_target_mw, PowerLimitSource::PlatformController),
            (self.policy_mw, PowerLimitSource::Policy),
            (self.enforced_mw, PowerLimitSource::Enforced),
        ];
        // `min_by_key` keeps the first of equal elements.
        ordered
            .into_iter()
            .filter_map(|(value, source)| value.map(|mw| (mw, source)))
            .min_by_key(|(mw, _)| *mw)
    }
}

/// The values of a laptop's platform power controller, in milliwatts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformPowerReading {
    /// The budget the controller shares between CPU and GPU.
    pub envelope_mw: Option<u32>,
    /// What the controller grants the GPU right now.
    pub target_mw: Option<u32>,
    /// The lower of the two values the controller holds beside the target.
    /// On the development laptop it reads as the GPU's factory default
    /// limit. It looks like the lower bound the controller keeps the target
    /// above; that is not confirmed.
    pub target_low_mw: Option<u32>,
    /// The higher of those two values. On the development laptop it reads
    /// as the GPU's factory maximum limit, and the idle controller holds
    /// its target at it: a target written below it alone is ignored, and
    /// one written together with it holds.
    pub target_high_mw: Option<u32>,
}

/// Everything read about what decides one GPU's power limit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowerReading {
    /// The driver's power policies, in table order. Empty when there are
    /// none to read.
    pub policies: Vec<PowerPolicyEntry>,
    /// The platform controller's values. `None` on a machine without one,
    /// and when it could not be read.
    pub platform: Option<PlatformPowerReading>,
    /// The power limit in force, in milliwatts.
    pub limit_mw: Option<u32>,
    /// Where `limit_mw` was read. `None` exactly when `limit_mw` is.
    pub limit_source: Option<PowerLimitSource>,
    /// The limit the driver reports as enforced at this moment, counting
    /// every limiter, in milliwatts. It is what shows whether a limit has
    /// taken effect.
    pub enforced_limit_mw: Option<u32>,
}

impl PowerReading {
    /// The policy that holds `role`. The backend gives a role to one policy
    /// at most, so the first match is the only one.
    pub fn policy_with_role(&self, role: PowerPolicyRole) -> Option<&PowerPolicyEntry> {
        self.policies.iter().find(|policy| policy.role == role)
    }

    /// Records the limit in force from `candidates`, with its source.
    pub fn set_limit_in_force(&mut self, candidates: &PowerLimitCandidates) {
        let chosen = candidates.in_force();
        self.limit_mw = chosen.map(|(mw, _)| mw);
        self.limit_source = chosen.map(|(_, source)| source);
    }

    /// True when nothing at all was read.
    pub fn is_empty(&self) -> bool {
        *self == PowerReading::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(unit: PowerPolicyUnit, placeholder: bool) -> PowerPolicyEntry {
        PowerPolicyEntry {
            index: 0,
            policy_type: 1,
            unit,
            min_raw: Some(50_000),
            default_raw: Some(100_000),
            max_raw: Some(120_000),
            current_raw: Some(110_000),
            channel: Some(4),
            monitor_kind: None,
            monitor_id: Some(3),
            role: PowerPolicyRole::TotalBoardPower,
            placeholder,
        }
    }

    #[test]
    fn typed_accessors_respect_unit_and_placeholder() {
        let watts = entry(PowerPolicyUnit::Milliwatt, false);
        assert_eq!(watts.current_power_mw(), Some(110_000));
        assert_eq!(watts.current_current_ma(), None);
        let amps = entry(PowerPolicyUnit::Milliampere, false);
        assert_eq!(amps.current_current_ma(), Some(110_000));
        assert_eq!(amps.current_power_mw(), None);
        assert_eq!(entry(PowerPolicyUnit::Milliwatt, true).current_power_mw(), None);
        let unknown = entry(PowerPolicyUnit::Other, false);
        assert_eq!((unknown.current_power_mw(), unknown.current_current_ma()), (None, None));
    }

    #[test]
    fn enums_are_plain_snake_case_strings() {
        let json = serde_json::to_value(entry(PowerPolicyUnit::Milliampere, false)).unwrap();
        assert_eq!(json["unit"], "milliampere");
        assert_eq!(json["role"], "total_board_power");
        assert_eq!(json["placeholder"], false);
        assert_eq!(json["channel"], 4);
        assert!(json["monitor_kind"].is_null());
        assert_eq!(
            serde_json::to_string(&PowerPolicyRole::BoardInputCurrent).unwrap(),
            "\"board_input_current\""
        );
        let sources = [
            PowerLimitSource::Management,
            PowerLimitSource::PlatformController,
            PowerLimitSource::Policy,
            PowerLimitSource::Enforced,
        ];
        for source in sources {
            let text = serde_json::to_string(&source).unwrap();
            assert_eq!(text, format!("\"{}\"", source.as_str()));
        }
    }

    #[test]
    fn json_round_trip() {
        let e = entry(PowerPolicyUnit::Milliwatt, true);
        let text = serde_json::to_string(&e).unwrap();
        assert_eq!(serde_json::from_str::<PowerPolicyEntry>(&text).unwrap(), e);
        let reading = PowerReading {
            policies: vec![e],
            platform: Some(PlatformPowerReading {
                envelope_mw: Some(230_000),
                target_mw: Some(150_000),
                target_low_mw: None,
                target_high_mw: Some(175_000),
            }),
            limit_mw: Some(150_000),
            limit_source: Some(PowerLimitSource::PlatformController),
            enforced_limit_mw: None,
        };
        let text = serde_json::to_string(&reading).unwrap();
        assert_eq!(serde_json::from_str::<PowerReading>(&text).unwrap(), reading);
        let json = serde_json::to_value(&reading).unwrap();
        assert_eq!(json["limit_source"], "platform_controller");
        assert!(json["enforced_limit_mw"].is_null());
        assert!(json["platform"]["target_low_mw"].is_null());
    }

    #[test]
    fn the_limit_in_force_is_the_lowest_source_that_answered() {
        use PowerLimitSource as S;
        let none = PowerLimitCandidates::default();
        assert_eq!(none.in_force(), None);
        // Each source alone is the limit.
        let alone = [
            (PowerLimitCandidates { management_mw: Some(9), ..none }, S::Management),
            (PowerLimitCandidates { platform_target_mw: Some(9), ..none }, S::PlatformController),
            (PowerLimitCandidates { policy_mw: Some(9), ..none }, S::Policy),
            (PowerLimitCandidates { enforced_mw: Some(9), ..none }, S::Enforced),
        ];
        for (candidates, source) in alone {
            assert_eq!(candidates.in_force(), Some((9, source)));
        }
        // The development laptop with a policy limit applied below the
        // controller's target: the policy is what limits, whatever the order.
        let applied = PowerLimitCandidates {
            management_mw: None,
            platform_target_mw: Some(175_000),
            policy_mw: Some(170_000),
            enforced_mw: Some(170_000),
        };
        assert_eq!(applied.in_force(), Some((170_000, S::Policy)));
        // The controller below the policy: the controller.
        let boosted_away = PowerLimitCandidates { platform_target_mw: Some(150_000), ..applied };
        assert_eq!(boosted_away.in_force(), Some((150_000, S::PlatformController)));
        // A limiter none of the others shows: the enforced limit.
        let other_limiter = PowerLimitCandidates { enforced_mw: Some(90_000), ..applied };
        assert_eq!(other_limiter.in_force(), Some((90_000, S::Enforced)));
        // Equally low: the one that comes first in the order.
        let level = PowerLimitCandidates {
            management_mw: Some(5),
            platform_target_mw: Some(5),
            policy_mw: Some(5),
            enforced_mw: Some(5),
        };
        assert_eq!(level.in_force(), Some((5, S::Management)));
        let laptop = PowerLimitCandidates { management_mw: None, ..level };
        assert_eq!(laptop.in_force(), Some((5, S::PlatformController)));
        let no_controller = PowerLimitCandidates { platform_target_mw: None, ..laptop };
        assert_eq!(no_controller.in_force(), Some((5, S::Policy)));
    }

    #[test]
    fn a_reading_records_the_limit_with_its_source_and_finds_a_role() {
        let mut reading = PowerReading::default();
        assert!(reading.is_empty());
        let laptop = PowerLimitCandidates {
            platform_target_mw: Some(175_000),
            enforced_mw: Some(175_000),
            ..PowerLimitCandidates::default()
        };
        reading.set_limit_in_force(&laptop);
        assert_eq!(reading.limit_mw, Some(175_000));
        assert_eq!(reading.limit_source, Some(PowerLimitSource::PlatformController));
        reading.set_limit_in_force(&PowerLimitCandidates::default());
        assert_eq!((reading.limit_mw, reading.limit_source), (None, None));

        let mut rail = entry(PowerPolicyUnit::Milliampere, false);
        rail.index = 13;
        rail.role = PowerPolicyRole::CoreRail;
        reading.policies = vec![entry(PowerPolicyUnit::Milliwatt, false), rail];
        assert!(!reading.is_empty());
        assert_eq!(reading.policy_with_role(PowerPolicyRole::CoreRail).unwrap().index, 13);
        assert!(reading.policy_with_role(PowerPolicyRole::MemoryRail).is_none());
    }
}
