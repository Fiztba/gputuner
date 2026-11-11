//! Capability model: what a GPU can do on this machine, and how sure we are.
//!
//! Nothing in the UI or CLI assumes a feature exists. Each GPU reports a
//! [`CapabilitySet`]; a capability that is missing from the set is treated as
//! unavailable, never as present.

use serde::{Deserialize, Serialize};

/// Identifier of one capability. Serialised as a plain `snake_case` string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityId {
    /// Device identity (PCI ids, VBIOS, driver).
    Identity,
    /// Instantaneous power draw.
    PowerDraw,
    /// Power limit (current, default, range).
    PowerLimit,
    /// Thermal limit (target temperature).
    ThermalLimit,
    /// Core (edge) temperature.
    TempCore,
    /// Hotspot temperature.
    TempHotspot,
    /// Memory temperature.
    TempMemory,
    /// Clock frequencies and offsets.
    Clocks,
    /// Voltage rails.
    Voltage,
    /// Utilisation percentages.
    Utilisation,
    /// Memory use.
    MemoryUse,
    /// Fan speeds.
    Fans,
    /// Performance limiter reasons.
    LimiterReasons,
    /// Platform (system-level) power budget.
    PlatformPowerBudget,
    /// Voltage/frequency curve.
    VfCurve,
    /// Detection of settings changed by other software.
    ExternalModifications,
}

impl CapabilityId {
    /// Every milestone-1 capability, in display order.
    pub const ALL: [CapabilityId; 16] = [
        CapabilityId::Identity,
        CapabilityId::PowerDraw,
        CapabilityId::PowerLimit,
        CapabilityId::ThermalLimit,
        CapabilityId::TempCore,
        CapabilityId::TempHotspot,
        CapabilityId::TempMemory,
        CapabilityId::Clocks,
        CapabilityId::Voltage,
        CapabilityId::Utilisation,
        CapabilityId::MemoryUse,
        CapabilityId::Fans,
        CapabilityId::LimiterReasons,
        CapabilityId::PlatformPowerBudget,
        CapabilityId::VfCurve,
        CapabilityId::ExternalModifications,
    ];

    /// The wire name, identical to the JSON string.
    pub fn as_str(self) -> &'static str {
        match self {
            CapabilityId::Identity => "identity",
            CapabilityId::PowerDraw => "power_draw",
            CapabilityId::PowerLimit => "power_limit",
            CapabilityId::ThermalLimit => "thermal_limit",
            CapabilityId::TempCore => "temp_core",
            CapabilityId::TempHotspot => "temp_hotspot",
            CapabilityId::TempMemory => "temp_memory",
            CapabilityId::Clocks => "clocks",
            CapabilityId::Voltage => "voltage",
            CapabilityId::Utilisation => "utilisation",
            CapabilityId::MemoryUse => "memory_use",
            CapabilityId::Fans => "fans",
            CapabilityId::LimiterReasons => "limiter_reasons",
            CapabilityId::PlatformPowerBudget => "platform_power_budget",
            CapabilityId::VfCurve => "vf_curve",
            CapabilityId::ExternalModifications => "external_modifications",
        }
    }
}

impl std::fmt::Display for CapabilityId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// State of a capability. Internally tagged: `{"state":"unavailable","reason":"..."}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CapabilityState {
    /// Detected and confirmed on this machine.
    Available,
    /// Can be read; writing is not confirmed or not yet built.
    ReadOnly,
    /// Not supported here.
    Unavailable {
        /// Short human-readable reason.
        reason: String,
    },
    /// Works by the book but this hardware family has not been tested.
    Unverified,
}

impl CapabilityState {
    /// Builds an unavailable state with the given reason.
    pub fn unavailable(reason: impl Into<String>) -> Self {
        CapabilityState::Unavailable { reason: reason.into() }
    }

    /// True when the value can be read (every state except unavailable).
    pub fn is_readable(&self) -> bool {
        !matches!(self, CapabilityState::Unavailable { .. })
    }

    /// True when writing is allowed (available or unverified).
    pub fn is_writable(&self) -> bool {
        matches!(self, CapabilityState::Available | CapabilityState::Unverified)
    }

    /// The reason, when the state is unavailable.
    pub fn reason(&self) -> Option<&str> {
        match self {
            CapabilityState::Unavailable { reason } => Some(reason),
            _ => None,
        }
    }
}

/// One capability with its state. On the wire the state is flattened:
/// `{"id":"fans","state":"unavailable","reason":"no fan controller"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capability {
    /// Which capability this is.
    pub id: CapabilityId,
    /// Its state on this machine.
    #[serde(flatten)]
    pub state: CapabilityState,
}

impl Capability {
    /// Builds a capability entry.
    pub fn new(id: CapabilityId, state: CapabilityState) -> Self {
        Capability { id, state }
    }
}

/// The capabilities of one GPU. Serialised as a JSON array; at most one entry
/// per [`CapabilityId`], kept in [`CapabilityId::ALL`] order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Vec<Capability>", into = "Vec<Capability>")]
pub struct CapabilitySet {
    items: Vec<Capability>,
}

impl From<Vec<Capability>> for CapabilitySet {
    fn from(items: Vec<Capability>) -> Self {
        let mut set = CapabilitySet::new();
        for c in items {
            set.set(c.id, c.state);
        }
        set
    }
}

impl From<CapabilitySet> for Vec<Capability> {
    fn from(set: CapabilitySet) -> Self {
        set.items
    }
}

impl CapabilitySet {
    /// An empty set: every capability is treated as unavailable.
    pub fn new() -> Self {
        CapabilitySet { items: Vec::new() }
    }

    /// Sets the state of a capability, replacing any earlier entry.
    pub fn set(&mut self, id: CapabilityId, state: CapabilityState) {
        match self.items.binary_search_by_key(&id, |c| c.id) {
            Ok(i) => self.items[i].state = state,
            Err(i) => self.items.insert(i, Capability::new(id, state)),
        }
    }

    /// The entry for a capability, if one was reported.
    pub fn get(&self, id: CapabilityId) -> Option<&Capability> {
        self.items.binary_search_by_key(&id, |c| c.id).ok().map(|i| &self.items[i])
    }

    /// The state of a capability, if one was reported.
    pub fn state(&self, id: CapabilityId) -> Option<&CapabilityState> {
        self.get(id).map(|c| &c.state)
    }

    /// True when the capability was reported and can be read.
    pub fn is_readable(&self, id: CapabilityId) -> bool {
        self.state(id).is_some_and(CapabilityState::is_readable)
    }

    /// True when the capability was reported and can be written.
    pub fn is_writable(&self, id: CapabilityId) -> bool {
        self.state(id).is_some_and(CapabilityState::is_writable)
    }

    /// Fills every capability that has no entry with an unavailable state
    /// carrying `reason`, so a report always lists all of them.
    pub fn fill_missing(&mut self, reason: &str) {
        for id in CapabilityId::ALL {
            if self.get(id).is_none() {
                self.set(id, CapabilityState::unavailable(reason));
            }
        }
    }

    /// Entries in display order.
    pub fn iter(&self) -> std::slice::Iter<'_, Capability> {
        self.items.iter()
    }

    /// Number of reported capabilities.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// True when nothing was reported.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_wire_names_match_as_str() {
        for id in CapabilityId::ALL {
            let json = serde_json::to_string(&id).unwrap();
            assert_eq!(json, format!("\"{}\"", id.as_str()));
        }
        assert!(CapabilityId::ALL.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn capability_json_is_flat() {
        let c = Capability::new(CapabilityId::Fans, CapabilityState::unavailable("no fans"));
        let json = serde_json::to_string(&c).unwrap();
        assert_eq!(json, r#"{"id":"fans","state":"unavailable","reason":"no fans"}"#);
        assert_eq!(serde_json::from_str::<Capability>(&json).unwrap(), c);
        let ro = Capability::new(CapabilityId::Clocks, CapabilityState::ReadOnly);
        assert_eq!(serde_json::to_string(&ro).unwrap(), r#"{"id":"clocks","state":"read_only"}"#);
    }

    #[test]
    fn set_lookup_and_round_trip() {
        let mut set = CapabilitySet::new();
        set.set(CapabilityId::Voltage, CapabilityState::ReadOnly);
        set.set(CapabilityId::Identity, CapabilityState::Available);
        set.set(CapabilityId::Voltage, CapabilityState::unavailable("no rail"));
        assert_eq!(set.len(), 2);
        assert_eq!(set.iter().next().unwrap().id, CapabilityId::Identity);
        assert!(set.is_writable(CapabilityId::Identity));
        assert!(!set.is_readable(CapabilityId::Voltage));
        assert!(!set.is_readable(CapabilityId::Fans));
        assert_eq!(set.state(CapabilityId::Voltage).unwrap().reason(), Some("no rail"));
        let json = serde_json::to_string(&set).unwrap();
        assert_eq!(serde_json::from_str::<CapabilitySet>(&json).unwrap(), set);
        set.fill_missing("not reported");
        assert_eq!(set.len(), CapabilityId::ALL.len());
    }
}
