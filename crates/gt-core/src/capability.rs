//! Capability model: what a GPU can do on this machine, and how sure we are.
//!
//! Nothing in the UI or CLI assumes a feature exists. Each GPU reports a
//! [`CapabilitySet`]; a capability that is missing from the set is treated as
//! unavailable, never as present.
//!
//! Most capabilities belong to one GPU. A few belong to the machine as a whole
//! (battery and adapter); those are system-scoped, are reported in their own
//! set and never appear in a GPU's list. See [`CapabilityScope`].

use serde::{Deserialize, Serialize};

/// What a capability belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityScope {
    /// One GPU. Listed in that GPU's capability list.
    Gpu,
    /// The machine as a whole. Never listed under a GPU.
    System,
}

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
    /// The driver's power-policy table.
    PowerPolicies,
    /// Raising power and current ceilings beyond the factory values.
    PowerCeilingOverride,
    /// Battery readings in every system sample (system-scoped).
    BatteryTelemetry,
    /// Adapter power budget (system-scoped).
    AdapterBudget,
    /// The CPU package's draw in every system sample (system-scoped).
    CpuPower,
}

impl CapabilityId {
    /// Every capability of either scope, in display order: the GPU-scoped
    /// ids first, then the system-scoped ones. Do not use this to build a
    /// GPU's capability list; use [`CapabilityId::GPU`] for that.
    pub const ALL: [CapabilityId; 21] = [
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
        CapabilityId::PowerPolicies,
        CapabilityId::PowerCeilingOverride,
        CapabilityId::BatteryTelemetry,
        CapabilityId::AdapterBudget,
        CapabilityId::CpuPower,
    ];

    /// Every GPU-scoped capability, in display order.
    pub const GPU: [CapabilityId; 18] = [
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
        CapabilityId::PowerPolicies,
        CapabilityId::PowerCeilingOverride,
    ];

    /// Every system-scoped capability, in display order.
    pub const SYSTEM: [CapabilityId; 3] =
        [CapabilityId::BatteryTelemetry, CapabilityId::AdapterBudget, CapabilityId::CpuPower];

    /// What this capability belongs to.
    pub const fn scope(self) -> CapabilityScope {
        match self {
            CapabilityId::BatteryTelemetry | CapabilityId::AdapterBudget | CapabilityId::CpuPower => {
                CapabilityScope::System
            }
            CapabilityId::Identity
            | CapabilityId::PowerDraw
            | CapabilityId::PowerLimit
            | CapabilityId::ThermalLimit
            | CapabilityId::TempCore
            | CapabilityId::TempHotspot
            | CapabilityId::TempMemory
            | CapabilityId::Clocks
            | CapabilityId::Voltage
            | CapabilityId::Utilisation
            | CapabilityId::MemoryUse
            | CapabilityId::Fans
            | CapabilityId::LimiterReasons
            | CapabilityId::PlatformPowerBudget
            | CapabilityId::VfCurve
            | CapabilityId::ExternalModifications
            | CapabilityId::PowerPolicies
            | CapabilityId::PowerCeilingOverride => CapabilityScope::Gpu,
        }
    }

    /// The ids that may appear in a GPU's capability list.
    pub const fn gpu_scoped() -> &'static [CapabilityId] {
        &Self::GPU
    }

    /// The ids that describe the machine as a whole.
    pub const fn system_scoped() -> &'static [CapabilityId] {
        &Self::SYSTEM
    }

    /// Every id of one scope, in display order.
    pub const fn in_scope(scope: CapabilityScope) -> &'static [CapabilityId] {
        match scope {
            CapabilityScope::Gpu => Self::gpu_scoped(),
            CapabilityScope::System => Self::system_scoped(),
        }
    }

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
            CapabilityId::PowerPolicies => "power_policies",
            CapabilityId::PowerCeilingOverride => "power_ceiling_override",
            CapabilityId::BatteryTelemetry => "battery_telemetry",
            CapabilityId::AdapterBudget => "adapter_budget",
            CapabilityId::CpuPower => "cpu_power",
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

/// The capabilities of one GPU, or of the machine as a whole. Serialised as a
/// JSON array; at most one entry per [`CapabilityId`], kept in
/// [`CapabilityId::ALL`] order. A set holds ids of one scope only: GPU sets
/// are built from [`CapabilityId::gpu_scoped`] ids and the system set from
/// [`CapabilityId::system_scoped`] ids; [`CapabilitySet::is_scoped_to`] checks
/// it and [`CapabilitySet::retain_scope`] enforces it.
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

    /// Fills every GPU-scoped capability that has no entry with an
    /// unavailable state carrying `reason`, so a GPU's list always names all
    /// of them. System-scoped ids are never added.
    pub fn fill_missing(&mut self, reason: &str) {
        self.fill_missing_in(CapabilityScope::Gpu, reason);
    }

    /// Fills every system-scoped capability that has no entry with an
    /// unavailable state carrying `reason`. GPU-scoped ids are never added.
    pub fn fill_missing_system(&mut self, reason: &str) {
        self.fill_missing_in(CapabilityScope::System, reason);
    }

    fn fill_missing_in(&mut self, scope: CapabilityScope, reason: &str) {
        for &id in CapabilityId::in_scope(scope) {
            if self.get(id).is_none() {
                self.set(id, CapabilityState::unavailable(reason));
            }
        }
    }

    /// True when every entry belongs to `scope` (also true for an empty set).
    pub fn is_scoped_to(&self, scope: CapabilityScope) -> bool {
        self.items.iter().all(|c| c.id.scope() == scope)
    }

    /// Removes every entry that does not belong to `scope`, so a set cannot
    /// carry ids of the other scope whatever a backend reported.
    pub fn retain_scope(&mut self, scope: CapabilityScope) {
        self.items.retain(|c| c.id.scope() == scope);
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
        assert_eq!(set.len(), CapabilityId::GPU.len());
    }

    #[test]
    fn scopes_partition_the_ids_and_new_ids_come_last() {
        assert_eq!(CapabilityId::ALL.len(), CapabilityId::GPU.len() + CapabilityId::SYSTEM.len());
        let joined: Vec<CapabilityId> =
            CapabilityId::GPU.iter().chain(CapabilityId::SYSTEM.iter()).copied().collect();
        assert_eq!(joined, CapabilityId::ALL);
        for id in CapabilityId::ALL {
            let in_gpu = CapabilityId::gpu_scoped().contains(&id);
            let in_system = CapabilityId::system_scoped().contains(&id);
            assert_ne!(in_gpu, in_system, "{id} must be in exactly one scope");
            let expected = if in_gpu { CapabilityScope::Gpu } else { CapabilityScope::System };
            assert_eq!(id.scope(), expected);
            assert!(CapabilityId::in_scope(expected).contains(&id));
        }
        assert_eq!(
            CapabilityId::system_scoped(),
            [CapabilityId::BatteryTelemetry, CapabilityId::AdapterBudget, CapabilityId::CpuPower]
        );
        assert_eq!(CapabilityId::ALL[16].as_str(), "power_policies");
        assert_eq!(CapabilityId::ALL[17].as_str(), "power_ceiling_override");
        assert_eq!(CapabilityId::ALL[18].as_str(), "battery_telemetry");
        assert_eq!(CapabilityId::ALL[19].as_str(), "adapter_budget");
        assert_eq!(serde_json::to_string(&CapabilityScope::System).unwrap(), r#""system""#);
        assert_eq!(serde_json::to_string(&CapabilityScope::Gpu).unwrap(), r#""gpu""#);
    }

    #[test]
    fn filling_a_gpu_list_never_adds_system_ids() {
        let mut gpu = CapabilitySet::new();
        gpu.fill_missing("not reported");
        assert!(gpu.is_scoped_to(CapabilityScope::Gpu));
        assert!(gpu.get(CapabilityId::BatteryTelemetry).is_none());
        assert!(gpu.get(CapabilityId::AdapterBudget).is_none());

        let mut system = CapabilitySet::new();
        system.set(CapabilityId::BatteryTelemetry, CapabilityState::ReadOnly);
        system.fill_missing_system("no battery");
        assert_eq!(system.len(), CapabilityId::SYSTEM.len());
        assert!(system.is_scoped_to(CapabilityScope::System));
        assert!(system.is_readable(CapabilityId::BatteryTelemetry));
        assert_eq!(system.state(CapabilityId::AdapterBudget).unwrap().reason(), Some("no battery"));
    }

    #[test]
    fn retain_scope_drops_ids_of_the_other_scope() {
        let mut set = CapabilitySet::new();
        set.set(CapabilityId::Fans, CapabilityState::Available);
        set.set(CapabilityId::AdapterBudget, CapabilityState::ReadOnly);
        assert!(!set.is_scoped_to(CapabilityScope::Gpu));
        let mut gpu = set.clone();
        gpu.retain_scope(CapabilityScope::Gpu);
        assert_eq!(gpu.iter().map(|c| c.id).collect::<Vec<_>>(), [CapabilityId::Fans]);
        set.retain_scope(CapabilityScope::System);
        assert_eq!(set.iter().map(|c| c.id).collect::<Vec<_>>(), [CapabilityId::AdapterBudget]);
    }
}
