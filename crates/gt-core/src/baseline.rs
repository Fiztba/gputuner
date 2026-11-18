//! Factory-state baseline of one GPU, recorded before anything is changed.
//!
//! A baseline is keyed by PCI ids, VBIOS version and driver version. Every
//! value carries a [`Provenance`]. If anything shows the machine is not at
//! factory state the baseline is untrusted and is never used for a reset.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::identity::{GpuIdentity, PciIds};

/// What a baseline belongs to. A new baseline is taken when any part changes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BaselineKey {
    /// PCI identifiers of the GPU, if the machine reported them.
    pub pci: Option<PciIds>,
    /// VBIOS version string, if reported.
    pub vbios_version: Option<String>,
    /// Driver version string, if reported.
    pub driver_version: Option<String>,
}

impl BaselineKey {
    /// Builds the key from what the machine reported about a GPU.
    pub fn from_identity(identity: &GpuIdentity) -> Self {
        Self {
            pci: identity.pci,
            vbios_version: identity.vbios_version.clone(),
            driver_version: identity.driver.version.clone(),
        }
    }
}

/// Where a baseline value came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    /// The hardware itself reports this as its default.
    HardwareDefault,
    /// Only a current value exists; it may already have been changed.
    ObservedCurrent,
    /// The origin of the value could not be established.
    Unknown,
}

/// Name of one baseline value, with its unit in the name
/// (for example `power_limit_default_mw`). Serialised as a plain string.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BaselineValueId(String);

impl BaselineValueId {
    /// Wraps a value name.
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// The value name as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One recorded value and where it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaselineValue {
    /// The value in the unit named by its id; `None` if it could not be read.
    pub value: Option<i64>,
    /// Where the value came from.
    pub provenance: Provenance,
}

/// Kind of evidence that the machine is not at factory state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModificationKind {
    /// A ROM / VBIOS override is present (for example a registry ROM override).
    RomOverridePresent,
    /// State left behind by another tuning tool (offsets, curves, services).
    OtherToolState,
    /// A current value differs from the default the hardware reports.
    ValueDiffersFromDefault,
    /// Any other sign of modification.
    Other,
}

/// One finding showing the machine is not at factory state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalModification {
    /// What kind of finding this is.
    pub kind: ModificationKind,
    /// Plain-language description shown to the user.
    pub description: String,
    /// What was actually observed (key path, value, file name).
    pub evidence: String,
}

/// Answer to "what value does reset-to-default use?".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ResetValue {
    /// A hardware default from a trusted baseline.
    Available {
        /// The default, in the unit named by the value id.
        value: i64,
    },
    /// The baseline has modifications, so nothing in it is used for reset.
    UntrustedBaseline,
    /// The value is recorded but is not a hardware-reported default.
    NotHardwareDefault,
    /// The value was never recorded, or could not be read.
    NotRecorded,
}

impl ResetValue {
    /// The reset value, if one may be used.
    pub fn value(&self) -> Option<i64> {
        match self {
            Self::Available { value } => Some(*value),
            _ => None,
        }
    }
}

/// The recorded baseline of one GPU.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Baseline {
    /// What this baseline belongs to.
    pub key: BaselineKey,
    /// Recorded values by name.
    pub values: BTreeMap<BaselineValueId, BaselineValue>,
    /// Findings showing the machine was not at factory state.
    pub modifications: Vec<ExternalModification>,
    /// Findings that are worth showing and prove nothing about the machine's
    /// present state (the old app's leftover journal, for example). A note
    /// never makes a baseline untrusted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<ExternalModification>,
    /// False whenever `modifications` is not empty.
    pub trusted: bool,
    /// When the baseline was recorded, in seconds since the Unix epoch.
    pub recorded_at_unix_s: u64,
}

impl Baseline {
    /// Builds a baseline; `trusted` is derived from `modifications`.
    pub fn new(
        key: BaselineKey,
        values: BTreeMap<BaselineValueId, BaselineValue>,
        modifications: Vec<ExternalModification>,
        recorded_at_unix_s: u64,
    ) -> Self {
        let trusted = modifications.is_empty();
        Self { key, values, modifications, notes: Vec::new(), trusted, recorded_at_unix_s }
    }

    /// Adds a note. The baseline's trust is not touched.
    pub fn add_note(&mut self, note: ExternalModification) {
        if !self.notes.contains(&note) {
            self.notes.push(note);
        }
    }

    /// Adds a finding and marks the baseline untrusted.
    pub fn add_modification(&mut self, modification: ExternalModification) {
        self.modifications.push(modification);
        self.trusted = false;
    }

    /// True only if the flag is set and there are no modifications, so a
    /// hand-edited file cannot make a modified baseline trusted.
    pub fn is_trusted(&self) -> bool {
        self.trusted && self.modifications.is_empty()
    }

    /// Looks up the value reset-to-default may use for `id`.
    pub fn reset_value(&self, id: &BaselineValueId) -> ResetValue {
        if !self.is_trusted() {
            return ResetValue::UntrustedBaseline;
        }
        match self.values.get(id) {
            Some(BaselineValue { value: Some(v), provenance: Provenance::HardwareDefault }) => {
                ResetValue::Available { value: *v }
            }
            Some(BaselineValue { value: Some(_), .. }) => ResetValue::NotHardwareDefault,
            _ => ResetValue::NotRecorded,
        }
    }
}

/// What [`BaselineStore::record`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordOutcome {
    /// There was no baseline; this one is the first.
    Created,
    /// The key matches the current baseline; the stored one was kept as is.
    Unchanged,
    /// The key changed; the new baseline is current and the old one is kept.
    SupersededPrevious,
    /// The key matches and the current baseline was untrusted, while this
    /// one is trusted: it is current now and the untrusted one is kept.
    RetakenClean,
}

/// All baselines recorded for one GPU, oldest first. The last is current.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaselineStore {
    /// Every baseline ever recorded, oldest first.
    pub baselines: Vec<Baseline>,
}

impl BaselineStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a baseline. An existing baseline with the same key is never
    /// overwritten: it was taken before anything was changed, the new one
    /// may not have been.
    pub fn record(&mut self, baseline: Baseline) -> RecordOutcome {
        let outcome = match self.current() {
            None => RecordOutcome::Created,
            Some(current) if current.key == baseline.key => return RecordOutcome::Unchanged,
            Some(_) => RecordOutcome::SupersededPrevious,
        };
        self.baselines.push(baseline);
        outcome
    }

    /// Takes `baseline` in place of an untrusted current baseline of the
    /// same key, and keeps the untrusted one behind it. Only the caller
    /// knows whether the machine is shown to be back at factory (a clean
    /// key is not enough; see "Baseline" in `docs/ARCHITECTURE.md`): this
    /// only refuses what can never be right. Nothing changes, and the
    /// answer is [`RecordOutcome::Unchanged`], unless there is a current
    /// baseline with the same key that is untrusted and `baseline` itself
    /// is trusted. A trusted baseline is never replaced.
    pub fn retake_clean(&mut self, baseline: Baseline) -> RecordOutcome {
        let replaces = self
            .current()
            .is_some_and(|current| current.key == baseline.key && !current.is_trusted());
        if !replaces || !baseline.is_trusted() {
            return RecordOutcome::Unchanged;
        }
        self.baselines.push(baseline);
        RecordOutcome::RetakenClean
    }

    /// The baseline in force, if any.
    pub fn current(&self) -> Option<&Baseline> {
        self.baselines.last()
    }

    /// Baselines that were superseded, oldest first.
    pub fn previous(&self) -> &[Baseline] {
        let n = self.baselines.len().saturating_sub(1);
        &self.baselines[..n]
    }

    /// Reset value for `id` from the current baseline.
    pub fn reset_value(&self, id: &BaselineValueId) -> ResetValue {
        match self.current() {
            Some(b) => b.reset_value(id),
            None => ResetValue::NotRecorded,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(driver: &str) -> BaselineKey {
        BaselineKey {
            pci: Some(PciIds {
                vendor_id: 0x10DE,
                device_id: 0x2757,
                subsystem_vendor_id: None,
                subsystem_device_id: None,
                revision_id: None,
            }),
            vbios_version: Some("95.04.00.00.01".into()),
            driver_version: Some(driver.into()),
        }
    }

    fn id(s: &str) -> BaselineValueId {
        BaselineValueId::new(s)
    }

    fn values() -> BTreeMap<BaselineValueId, BaselineValue> {
        let mut m = BTreeMap::new();
        let v = |value, provenance| BaselineValue { value, provenance };
        m.insert(id("power_limit_default_mw"), v(Some(115_000), Provenance::HardwareDefault));
        m.insert(id("fan_speed_percent"), v(Some(40), Provenance::ObservedCurrent));
        m.insert(id("temp_limit_default_mc"), v(None, Provenance::HardwareDefault));
        m.insert(id("mystery_khz"), v(Some(1), Provenance::Unknown));
        m
    }

    fn modification() -> ExternalModification {
        ExternalModification {
            kind: ModificationKind::RomOverridePresent,
            description: "A ROM override is installed".into(),
            evidence: "registry value present".into(),
        }
    }

    #[test]
    fn trusted_follows_modifications() {
        let mut b = Baseline::new(key("560.94"), values(), vec![], 10);
        assert!(b.trusted && b.is_trusted());
        b.add_modification(modification());
        assert!(!b.trusted && !b.is_trusted());
        let untrusted = Baseline::new(key("560.94"), values(), vec![modification()], 10);
        assert!(!untrusted.trusted);
    }

    #[test]
    fn reset_value_only_from_trusted_hardware_default() {
        let b = Baseline::new(key("560.94"), values(), vec![], 10);
        let power = id("power_limit_default_mw");
        assert_eq!(b.reset_value(&power), ResetValue::Available { value: 115_000 });
        assert_eq!(b.reset_value(&power).value(), Some(115_000));
        assert_eq!(b.reset_value(&id("fan_speed_percent")), ResetValue::NotHardwareDefault);
        assert_eq!(b.reset_value(&id("mystery_khz")), ResetValue::NotHardwareDefault);
        assert_eq!(b.reset_value(&id("temp_limit_default_mc")), ResetValue::NotRecorded);
        assert_eq!(b.reset_value(&id("absent")), ResetValue::NotRecorded);

        let untrusted = Baseline::new(key("560.94"), values(), vec![modification()], 10);
        assert_eq!(untrusted.reset_value(&power), ResetValue::UntrustedBaseline);
        assert_eq!(untrusted.reset_value(&power).value(), None);
    }

    #[test]
    fn forged_trusted_flag_is_not_honoured() {
        let mut b = Baseline::new(key("560.94"), values(), vec![modification()], 10);
        b.trusted = true;
        assert!(!b.is_trusted());
        assert_eq!(b.reset_value(&id("power_limit_default_mw")), ResetValue::UntrustedBaseline);
    }

    #[test]
    fn record_created_unchanged_superseded() {
        let mut store = BaselineStore::new();
        let power = id("power_limit_default_mw");
        assert_eq!(store.reset_value(&power), ResetValue::NotRecorded);
        let first = Baseline::new(key("560.94"), values(), vec![], 10);
        assert_eq!(store.record(first.clone()), RecordOutcome::Created);

        // Same key, later and modified: the original is kept untouched.
        let again = Baseline::new(key("560.94"), values(), vec![modification()], 20);
        assert_eq!(store.record(again), RecordOutcome::Unchanged);
        assert_eq!(store.baselines.len(), 1);
        assert_eq!(store.current(), Some(&first));

        let newer = Baseline::new(key("572.16"), values(), vec![modification()], 30);
        assert_eq!(store.record(newer.clone()), RecordOutcome::SupersededPrevious);
        assert_eq!(store.current(), Some(&newer));
        assert_eq!(store.previous(), &[first][..]);
        assert_eq!(store.reset_value(&power), ResetValue::UntrustedBaseline);
    }

    fn note() -> ExternalModification {
        ExternalModification {
            kind: ModificationKind::OtherToolState,
            description: "The previous app left a journal".into(),
            evidence: "a file".into(),
        }
    }

    #[test]
    fn a_note_is_kept_once_and_never_touches_trust() {
        let mut b = Baseline::new(key("560.94"), values(), vec![], 10);
        b.add_note(note());
        b.add_note(note());
        assert_eq!(b.notes, [note()]);
        assert!(b.trusted && b.is_trusted());
        let power = id("power_limit_default_mw");
        assert_eq!(b.reset_value(&power), ResetValue::Available { value: 115_000 });
        // On the wire a baseline without notes has no `notes` field, so what
        // was stored before notes existed still reads and re-emits the same.
        let plain = Baseline::new(key("560.94"), values(), vec![], 10);
        let json = serde_json::to_value(&plain).unwrap();
        assert!(json.get("notes").is_none());
        assert_eq!(serde_json::from_value::<Baseline>(json).unwrap(), plain);
        let json = serde_json::to_value(&b).unwrap();
        assert_eq!(json["notes"][0]["kind"], "other_tool_state");
        assert_eq!(serde_json::from_value::<Baseline>(json).unwrap(), b);
    }

    #[test]
    fn only_an_untrusted_baseline_of_the_same_key_is_retaken_and_only_by_a_trusted_one() {
        let untrusted = Baseline::new(key("560.94"), values(), vec![modification()], 10);
        let clean = Baseline::new(key("560.94"), values(), vec![], 20);
        let mut store = BaselineStore::new();
        // Nothing to retake yet.
        assert_eq!(store.retake_clean(clean.clone()), RecordOutcome::Unchanged);
        assert!(store.baselines.is_empty());

        assert_eq!(store.record(untrusted.clone()), RecordOutcome::Created);
        // A baseline that is itself untrusted retakes nothing.
        let still = Baseline::new(key("560.94"), values(), vec![modification()], 15);
        assert_eq!(store.retake_clean(still), RecordOutcome::Unchanged);
        // Another key is not a retake: that is what `record` is for.
        let other = Baseline::new(key("572.16"), values(), vec![], 15);
        assert_eq!(store.retake_clean(other), RecordOutcome::Unchanged);
        assert_eq!(store.baselines.len(), 1);

        assert_eq!(store.retake_clean(clean.clone()), RecordOutcome::RetakenClean);
        assert_eq!(store.current(), Some(&clean));
        assert_eq!(store.previous(), &[untrusted][..]);

        // A trusted baseline is never replaced, by either call.
        let later = Baseline::new(key("560.94"), values(), vec![], 30);
        assert_eq!(store.retake_clean(later.clone()), RecordOutcome::Unchanged);
        assert_eq!(store.record(later), RecordOutcome::Unchanged);
        assert_eq!(store.current(), Some(&clean));
        let outcome = serde_json::to_string(&RecordOutcome::RetakenClean).unwrap();
        assert_eq!(outcome, "\"retaken_clean\"");
    }

    #[test]
    fn json_shape_is_snake_case() {
        let b = Baseline::new(key("560.94"), values(), vec![modification()], 10);
        let json = serde_json::to_value(&b).unwrap();
        assert_eq!(json["trusted"], false);
        assert_eq!(json["modifications"][0]["kind"], "rom_override_present");
        assert_eq!(json["values"]["power_limit_default_mw"]["provenance"], "hardware_default");
        assert_eq!(json["key"]["driver_version"], "560.94");
        let back: Baseline = serde_json::from_value(json).unwrap();
        assert_eq!(back, b);

        let kind = serde_json::to_string(&ModificationKind::OtherToolState).unwrap();
        assert_eq!(kind, "\"other_tool_state\"");
        let reset = serde_json::to_value(ResetValue::Available { value: 5 }).unwrap();
        assert_eq!(reset, serde_json::json!({"status": "available", "value": 5}));
        let outcome = serde_json::to_string(&RecordOutcome::SupersededPrevious).unwrap();
        assert_eq!(outcome, "\"superseded_previous\"");
    }
}
