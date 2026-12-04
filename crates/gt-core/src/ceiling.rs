//! The power-ceiling override, as far as it is read: the values in the GPU's
//! driver key, the map of a firmware image, and the override's state.
//!
//! The graphics driver reads binary values from the GPU's driver key when it
//! loads and applies each to its own copy of the firmware image
//! ([`OverrideValue`], [`OverrideRecord`]). A [`PowerMap`] says where in a
//! firmware image each power policy's minimum, default and maximum are, and
//! what the image holds there: the factory values. It is built by a backend
//! from an image the user provides, a fresh read of the driver and what is
//! in the key ([`crate::backend::GpuBackend::build_power_map`]).
//!
//! Nothing here writes anything, and nothing here knows a firmware format.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::identity::GpuId;
use crate::power_policy::{PowerPolicyRole, PowerPolicyUnit};

/// The most a firmware image file may hold, in bytes (2 MiB).
pub const FIRMWARE_IMAGE_MAX_BYTES: usize = 2 * 1024 * 1024;

/// A decoded override value: when the driver loads, it puts four bytes at
/// one place of its copy of the firmware image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverrideRecord {
    /// The five version bytes the value names, as ten hexadecimal digits.
    /// `None` when they are all zero: the value is meant for any firmware
    /// version.
    pub version_hex: Option<String>,
    /// Where the bytes go, counted from the start of the PC-compatible
    /// image.
    pub offset: u32,
    /// The four bytes that go there, read as a little-endian number.
    pub value: u32,
}

/// One value found in the GPU's driver key under the override's name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverrideValue {
    /// The value's name in the key.
    pub name: String,
    /// Its bytes exactly as stored, as lowercase hexadecimal text.
    pub data_hex: String,
    /// The value decoded. `None` when it is not in the form this build
    /// knows; what such a value does is then not known.
    pub record: Option<OverrideRecord>,
}

/// Which of a policy's three numbers a field holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MapFieldKind {
    /// The lowest limit accepted.
    Minimum,
    /// The factory default limit.
    Default,
    /// The highest limit accepted: the ceiling.
    Maximum,
}

impl MapFieldKind {
    /// The three kinds, in the order they sit in an entry.
    pub const ALL: [MapFieldKind; 3] =
        [MapFieldKind::Minimum, MapFieldKind::Default, MapFieldKind::Maximum];

    /// What the field is called in a sentence.
    pub const fn label(self) -> &'static str {
        match self {
            MapFieldKind::Minimum => "minimum",
            MapFieldKind::Default => "default",
            MapFieldKind::Maximum => "maximum",
        }
    }
}

/// One field of one policy in the firmware image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapField {
    /// Where the field's four bytes are, counted from the start of the
    /// PC-compatible image.
    pub offset: u32,
    /// What the image holds there: the factory value, raw, in the policy's
    /// unit.
    pub factory: u32,
    /// True when the driver itself reported this value with no value in the
    /// key covering the field. False when only the image vouches for it.
    pub confirmed: bool,
}

/// The three fields of one policy the driver reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapPolicy {
    /// Zero-based place in the driver's table, and in the image's.
    pub index: u32,
    /// What the policy governs.
    pub role: PowerPolicyRole,
    /// Unit of its raw values.
    pub unit: PowerPolicyUnit,
    /// The lowest limit accepted.
    pub min: MapField,
    /// The factory default limit.
    pub default: MapField,
    /// The highest limit accepted.
    pub max: MapField,
}

impl MapPolicy {
    /// The field of `kind`.
    pub fn field(&self, kind: MapFieldKind) -> &MapField {
        match kind {
            MapFieldKind::Minimum => &self.min,
            MapFieldKind::Default => &self.default,
            MapFieldKind::Maximum => &self.max,
        }
    }

    /// True when every field of the policy is confirmed.
    pub fn is_confirmed(&self) -> bool {
        MapFieldKind::ALL.iter().all(|kind| self.field(*kind).confirmed)
    }
}

/// Whether the values in the key are in effect, as the comparison of image,
/// key and driver showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyEffect {
    /// The key holds no override value.
    NoValues,
    /// The driver reports what the image holds with every value applied.
    InEffect,
    /// The driver reports what the image holds with none applied: it has
    /// not loaded since they were written, or it passes them over.
    NotInEffect,
    /// The driver reports what the image holds with only the values applied
    /// that name no version: it passes over those that name one.
    UnversionedOnly,
    /// More than one of these fits, because the values change nothing the
    /// driver reports. Whether they are in effect cannot be told.
    Undecided,
}

/// Where each power policy's fields are in a firmware image, and the factory
/// values the image holds there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowerMap {
    /// The firmware version the image carries, in the form the driver
    /// reports it (for example `95.03.40.00.12`). It equals the version the
    /// driver reports, or there would be no map.
    pub firmware_version: String,
    /// Where the power policy table starts, counted from the start of the
    /// PC-compatible image.
    pub table_offset: u32,
    /// Size of one entry of that table, in bytes.
    pub entry_bytes: u32,
    /// Number of entries the table has.
    pub entries: u32,
    /// Where the minimum sits inside an entry; the default and the maximum
    /// follow it. Found by comparison, never built in.
    pub field_position: u32,
    /// Every policy the driver reports, in table order.
    pub policies: Vec<MapPolicy>,
    /// Whether the values in the key are in effect.
    pub key_effect: KeyEffect,
}

impl PowerMap {
    /// The policy that holds `role`. A role is given to one policy at most.
    pub fn policy_with_role(&self, role: PowerPolicyRole) -> Option<&MapPolicy> {
        self.policies.iter().find(|policy| policy.role == role)
    }

    /// The policy field that starts at `offset`, when there is one.
    pub fn field_at(&self, offset: u32) -> Option<(&MapPolicy, MapFieldKind)> {
        self.policies.iter().find_map(|policy| {
            let kind = MapFieldKind::ALL.into_iter().find(|k| policy.field(*k).offset == offset)?;
            Some((policy, kind))
        })
    }

    /// True when the map proves the machine is at factory: nothing is in
    /// the key, so the driver reports exactly what the image holds.
    pub fn proves_factory(&self) -> bool {
        self.key_effect == KeyEffect::NoValues && self.policies.iter().all(MapPolicy::is_confirmed)
    }
}

/// Why there is no map.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MapError {
    /// This GPU's backend cannot build a map at all.
    #[error("{0}")]
    NotSupported(String),
    /// The image is not this GPU's firmware: it is refused and not kept.
    #[error("{0}")]
    NotThisGpu(String),
    /// The image is this GPU's, but it does not reconcile with what the
    /// driver reports now. It is kept: it may reconcile after the driver
    /// has loaded again.
    #[error("{0}")]
    DoesNotReconcile(String),
    /// The driver or the key could not be read, so nothing was compared.
    #[error("{0}")]
    CannotRead(String),
}

impl MapError {
    /// True when the image itself is at fault and must not be kept.
    pub fn refuses_image(&self) -> bool {
        matches!(self, MapError::NotThisGpu(_))
    }
}

/// What this app has done about the override on one GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverrideStatus {
    /// This app has no override on the GPU.
    #[default]
    None,
    /// This app's values are in the key, byte for byte as it wrote them.
    /// Nothing has changed for the GPU until the driver next loads.
    Written,
    /// This app deleted its values in an earlier state of the driver: the
    /// driver keeps what it loaded until it next loads.
    RemovalPending,
    /// The driver has loaded this app's values, and the check after that
    /// load found exactly the change that was planned and no other. For the
    /// proof this is a proof that passed.
    OnTrial,
    /// On trial, and the user has said to keep it.
    Kept,
    /// The driver loaded and the touched maximum did not move: the override
    /// does not work on this machine. This app deleted its values.
    Ineffective,
    /// The driver loaded and something moved that was not planned. This app
    /// deleted its values.
    Unexpected,
    /// The first run of Windows under the values did not end in an orderly
    /// way, or the GPU was not there or not well in it. This app deleted
    /// its values at start.
    RemovedAtStart,
    /// The firmware version or the GPU is no longer the one the values were
    /// written for. This app deleted its values.
    IdentityChanged,
    /// Windows was started in Safe Mode, and the service deleted this app's
    /// values there without being asked.
    RemovedInSafeMode,
    /// The values this app wrote are gone from the key, or somebody else
    /// changed them. This app never writes them again by itself.
    RemovedExternally,
    /// This app restarted the display adapter to load or to unload its
    /// values, and the adapter did not come back as it should. This app
    /// deleted its values.
    ReloadFailed,
    /// The override journal cannot be read. Nothing is written until that
    /// is sorted out.
    Unknown,
}

/// Where a firmware image the service holds came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageSource {
    /// A file a user gave. What an image recorded before the source was
    /// recorded is taken to be.
    #[default]
    File,
    /// Read from the graphics driver by the service, on request.
    Driver,
}

/// The firmware image the service holds for one GPU.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirmwareImageInfo {
    /// SHA-256 of the image file, as lowercase hexadecimal text.
    pub sha256: String,
    /// Size of the image file in bytes.
    pub bytes: u32,
    /// True when the image is kept in the data folder. False when it is
    /// held in memory only (an engine with no data folder).
    pub stored: bool,
    /// When it was taken, in seconds since the Unix epoch.
    pub taken_at_unix_s: u64,
    /// Where it came from. Always written; `file` when an older service or
    /// record does not say.
    #[serde(default)]
    pub source: ImageSource,
}

/// Whether the service may be asked to read the firmware image from the
/// driver now (`read_firmware_image`), worked out without calling the
/// driver for it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ImageRead {
    /// True when the read may be asked for. It says nothing about whether
    /// it is needed: it is also true while a usable image is held.
    pub possible: bool,
    /// Why not, as a sentence; `None` exactly when it is possible. An older
    /// service sends no `image_read`, which reads as not possible with no
    /// reason.
    pub reason: Option<String>,
}

impl ImageRead {
    /// The read may be asked for.
    pub fn possible() -> Self {
        Self { possible: true, reason: None }
    }

    /// The read may not be asked for, for this reason.
    pub fn not_possible(reason: impl Into<String>) -> Self {
        Self { possible: false, reason: Some(reason.into()) }
    }
}

/// The policy field a value in the key puts its bytes at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TouchedField {
    /// Index of the policy.
    pub policy: u32,
    /// What that policy governs.
    pub role: PowerPolicyRole,
    /// Unit of the policy's raw values.
    pub unit: PowerPolicyUnit,
    /// Which of its numbers the value replaces.
    pub field: MapFieldKind,
    /// What the firmware image holds there: the factory value.
    pub factory: u32,
}

/// One value in the key, with what it does as far as the map can tell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyValue {
    /// The value's name in the key.
    pub name: String,
    /// Its bytes exactly as stored, as lowercase hexadecimal text.
    pub data_hex: String,
    /// The value decoded, when it is in the form this build knows.
    pub record: Option<OverrideRecord>,
    /// True when this app wrote the value: it equals, byte for byte, what
    /// the override journal says was written under that name.
    #[serde(default)]
    pub own: bool,
    /// The policy field it replaces. `None` when there is no map, when the
    /// value is not decoded, or when it points at something the map does
    /// not describe.
    pub touches: Option<TouchedField>,
}

impl KeyValue {
    /// `value` with what `map` says it touches.
    pub fn explain(value: OverrideValue, map: Option<&PowerMap>) -> Self {
        let touched = |record: &OverrideRecord| {
            let (policy, field) = map?.field_at(record.offset)?;
            Some(TouchedField {
                policy: policy.index,
                role: policy.role,
                unit: policy.unit,
                field,
                factory: policy.field(field).factory,
            })
        };
        let touches = value.record.as_ref().and_then(touched);
        let (name, data_hex) = (value.name, value.data_hex);
        Self { name, data_hex, record: value.record, own: false, touches }
    }
}

/// What Windows answered when this app asked it to restart a display
/// adapter, so that the graphics driver loads again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReloadAnswer {
    /// The adapter is being restarted. What comes of it is in the
    /// override's state once the driver has loaded.
    Restarting,
    /// Windows could not stop the adapter now and asks for a restart of
    /// the computer. Nothing has changed for the GPU.
    WindowsRestartNeeded,
}

/// The override's state on one GPU: what this app has done, the firmware
/// image it holds, the map built from it now, and what is in the key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverrideState {
    /// The GPU this is about.
    pub gpu: GpuId,
    /// What this app has done about the override.
    pub status: OverrideStatus,
    /// The firmware image held for the GPU, if one was given.
    pub image: Option<FirmwareImageInfo>,
    /// The map, built from the image and a fresh read for this answer.
    pub map: Option<PowerMap>,
    /// Why there is no map; `None` exactly when there is one.
    pub no_map_reason: Option<String>,
    /// Every override value in the GPU's driver key, sorted by name.
    pub key_values: Vec<KeyValue>,
    /// Why the key could not be read; `None` when it was read.
    pub key_error: Option<String>,
    /// What this app wrote, while its override is `written`; otherwise
    /// `None`.
    #[serde(default)]
    pub own: Option<crate::ceiling_plan::OwnOverride>,
    /// The check made after the driver loaded with this app's values, for
    /// the override that is there now or the last one that was closed.
    /// `None` when no such check was made.
    #[serde(default)]
    pub check: Option<crate::ceiling_plan::OverrideCheck>,
    /// Whether a proof has passed or failed on this GPU model, firmware
    /// version and driver. `None` when none was made.
    #[serde(default)]
    pub proof: Option<crate::ceiling_plan::ProofRecord>,
    /// When this app began a reload of the graphics driver that is still
    /// under way, in seconds since 1970. `None` when none is, and then left
    /// out of the wire form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reload_begun_at_unix_s: Option<u64>,
    /// While the override is on trial after a reload of the graphics driver
    /// whose check passed at once, and the two minutes after that reload
    /// are not over: in how many seconds Keep becomes possible (rounded
    /// up). `keep_override` is refused until then. Seconds left rather than
    /// a time of day, because the service counts the two minutes in the
    /// waits of its watch, not on a clock (a machine that sleeps inside
    /// them has not run them), and stops counting while the adapter is
    /// restarting; a client adds them to when it read the state. `None`
    /// when nothing is waited for, and then left out of the wire form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_possible_in_s: Option<u64>,
    /// The override values this app did not write that it deleted from
    /// the key (`remove_foreign_override`) after the driver may have loaded
    /// them, while that removal is the last thing the override journal
    /// records. `None` otherwise, and then left out of the wire form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreign_removed: Option<ForeignRemoved>,
    /// Whether the service may be asked to read the firmware image from the
    /// driver now, and why not. Always written.
    #[serde(default)]
    pub image_read: ImageRead,
}

/// Override values this app did not write, deleted from the GPU's driver
/// key by `remove_foreign_override` while the driver may have loaded them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForeignRemoved {
    /// When they were deleted, in seconds since the Unix epoch.
    pub removed_at_unix_s: u64,
    /// Their names.
    #[serde(default)]
    pub names: Vec<String>,
    /// True while the driver may still hold what it loaded from them: it
    /// lets go of it when it next loads, at a reload of the driver or a
    /// restart of Windows. The status is `removal_pending` meanwhile.
    pub load_needed: bool,
    /// What was found once the driver had loaded again without them;
    /// `None` before that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_load: Option<ForeignAfterLoad>,
}

/// What was found once the driver had loaded again after override values
/// this app did not write were deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForeignAfterLoad {
    /// True when the driver was found to report every power policy's
    /// minimum, default and maximum as the firmware image holds them, with
    /// no override value in the key. False when that could not be checked
    /// (no firmware image held, or none that maps the policies): the driver
    /// loaded again, and nothing is claimed about what it reports.
    pub at_factory: bool,
    /// What was found, in a sentence.
    pub text: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(offset: u32, factory: u32, confirmed: bool) -> MapField {
        MapField { offset, factory, confirmed }
    }

    fn map() -> PowerMap {
        PowerMap {
            firmware_version: "95.03.40.00.12".into(),
            table_offset: 0x9_7227,
            entry_bytes: 91,
            entries: 20,
            field_position: 2,
            policies: vec![
                MapPolicy {
                    index: 2,
                    role: PowerPolicyRole::TotalBoardPower,
                    unit: PowerPolicyUnit::Milliwatt,
                    min: field(0x9_7313, 5_000, true),
                    default: field(0x9_7317, 150_000, true),
                    max: field(0x9_731B, 175_000, true),
                },
                MapPolicy {
                    index: 13,
                    role: PowerPolicyRole::CoreRail,
                    unit: PowerPolicyUnit::Milliampere,
                    min: field(0x9_76FC, 1, true),
                    default: field(0x9_7700, 189_000, true),
                    max: field(0x9_7704, 189_000, true),
                },
            ],
            key_effect: KeyEffect::NoValues,
        }
    }

    fn value(name: &str, offset: u32, value: u32) -> OverrideValue {
        OverrideValue {
            name: name.into(),
            data_hex: "00".repeat(14),
            record: Some(OverrideRecord { version_hex: None, offset, value }),
        }
    }

    #[test]
    fn a_map_finds_a_policy_by_role_and_a_field_by_its_offset() {
        let map = map();
        assert_eq!(map.policy_with_role(PowerPolicyRole::CoreRail).unwrap().index, 13);
        assert!(map.policy_with_role(PowerPolicyRole::MemoryRail).is_none());
        let (policy, kind) = map.field_at(0x9_731B).unwrap();
        assert_eq!((policy.index, kind), (2, MapFieldKind::Maximum));
        assert_eq!(map.field_at(0x9_7700).unwrap().1, MapFieldKind::Default);
        // One byte off is not a field, and neither is anything outside.
        assert!(map.field_at(0x9_731C).is_none());
        assert!(map.field_at(0).is_none());
        assert_eq!(policy.field(MapFieldKind::Minimum).factory, 5_000);
    }

    #[test]
    fn a_map_proves_factory_only_with_an_empty_key_and_every_field_confirmed() {
        let mut map = map();
        assert!(map.proves_factory());
        map.policies[1].max.confirmed = false;
        assert!(!map.policies[1].is_confirmed());
        assert!(!map.proves_factory());
        let mut map = self::map();
        for effect in [
            KeyEffect::InEffect,
            KeyEffect::NotInEffect,
            KeyEffect::UnversionedOnly,
            KeyEffect::Undecided,
        ] {
            map.key_effect = effect;
            assert!(!map.proves_factory(), "{effect:?}");
        }
    }

    #[test]
    fn a_value_in_the_key_is_explained_by_the_field_it_points_at() {
        let map = map();
        let explained = KeyValue::explain(value("romOverride00", 0x9_731B, 250_000), Some(&map));
        let touched = explained.touches.expect("it points at the board power maximum");
        assert_eq!(touched.policy, 2);
        assert_eq!(touched.role, PowerPolicyRole::TotalBoardPower);
        assert_eq!(touched.field, MapFieldKind::Maximum);
        assert_eq!(touched.factory, 175_000);
        assert_eq!(explained.record.as_ref().unwrap().value, 250_000);
        // Somewhere the map does not describe, no map at all, and a value
        // that was not decoded: nothing is claimed.
        assert!(KeyValue::explain(value("a", 0x9_7368, 250_000), Some(&map)).touches.is_none());
        assert!(KeyValue::explain(value("a", 0x9_731B, 250_000), None).touches.is_none());
        let raw = OverrideValue { name: "b".into(), data_hex: "ff".into(), record: None };
        assert!(KeyValue::explain(raw, Some(&map)).touches.is_none());
    }

    #[test]
    fn wire_names_are_plain_snake_case() {
        assert_eq!(serde_json::to_string(&KeyEffect::UnversionedOnly).unwrap(), "\"unversioned_only\"");
        assert_eq!(serde_json::to_string(&KeyEffect::NoValues).unwrap(), "\"no_values\"");
        assert_eq!(serde_json::to_string(&MapFieldKind::Maximum).unwrap(), "\"maximum\"");
        assert_eq!(serde_json::to_string(&OverrideStatus::None).unwrap(), "\"none\"");
        let pending = serde_json::to_string(&OverrideStatus::RemovalPending).unwrap();
        assert_eq!(pending, "\"removal_pending\"");
        let gone = serde_json::to_string(&OverrideStatus::RemovedExternally).unwrap();
        assert_eq!(gone, "\"removed_externally\"");
        assert_eq!(MapFieldKind::ALL.map(MapFieldKind::label), ["minimum", "default", "maximum"]);
    }

    #[test]
    fn the_state_round_trips_through_json() {
        let map = map();
        let state = OverrideState {
            gpu: GpuId::new("g0"),
            status: OverrideStatus::None,
            image: Some(FirmwareImageInfo {
                sha256: "ab".repeat(32),
                bytes: 666_624,
                stored: true,
                taken_at_unix_s: 1_794_690_000,
                source: ImageSource::Driver,
            }),
            key_values: vec![KeyValue::explain(value("romOverride00", 0x9_731B, 250_000), Some(&map))],
            map: Some(map),
            no_map_reason: None,
            key_error: None,
            own: None,
            check: None,
            proof: None,
            reload_begun_at_unix_s: None,
            keep_possible_in_s: None,
            foreign_removed: None,
            image_read: ImageRead::possible(),
        };
        let text = serde_json::to_string(&state).unwrap();
        assert_eq!(serde_json::from_str::<OverrideState>(&text).unwrap(), state);
        assert!(!text.contains("foreign_removed"), "left out while there is none");
        assert!(!text.contains("keep_possible_in_s"), "left out while nothing is waited for");
        // Inside the two minutes after a reload: the seconds until Keep.
        let mut waiting = state.clone();
        waiting.status = OverrideStatus::OnTrial;
        waiting.keep_possible_in_s = Some(115);
        let text = serde_json::to_string(&waiting).unwrap();
        assert!(text.contains("\"keep_possible_in_s\":115"), "{text}");
        assert_eq!(serde_json::from_str::<OverrideState>(&text).unwrap(), waiting);
        // An answer of an older service has none.
        let older = serde_json::to_value(&state).unwrap();
        assert_eq!(serde_json::from_value::<OverrideState>(older).unwrap().keep_possible_in_s, None);
        let mut foreign = state.clone();
        foreign.foreign_removed = Some(ForeignRemoved {
            removed_at_unix_s: 1_794_690_100,
            names: vec!["romOverride00".into()],
            load_needed: false,
            after_load: Some(ForeignAfterLoad { at_factory: true, text: "back".into() }),
        });
        let text = serde_json::to_string(&foreign).unwrap();
        assert_eq!(serde_json::from_str::<OverrideState>(&text).unwrap(), foreign);
        // An answer of an older service has none.
        let older = serde_json::to_value(&state).unwrap();
        assert_eq!(serde_json::from_value::<OverrideState>(older).unwrap().foreign_removed, None);
        // An answer of an older service has no `image_read`.
        let mut older = serde_json::to_value(&state).unwrap();
        older.as_object_mut().unwrap().remove("image_read");
        let older = serde_json::from_value::<OverrideState>(older).unwrap();
        assert_eq!(older.image_read, ImageRead::default());
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(json["image_read"], serde_json::json!({ "possible": true, "reason": null }));
        assert_eq!(json["image"]["source"], "driver");
        assert_eq!(json["map"]["policies"][0]["max"]["factory"], 175_000);
        assert_eq!(json["key_values"][0]["touches"]["field"], "maximum");
        assert!(json["key_values"][0]["record"]["version_hex"].is_null());
    }

    #[test]
    fn the_images_source_and_the_read_are_always_on_the_wire_and_default_for_an_older_answer() {
        let info = FirmwareImageInfo {
            sha256: "ab".repeat(32),
            bytes: 666_624,
            stored: false,
            taken_at_unix_s: 7,
            source: ImageSource::File,
        };
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(json["source"], "file");
        let driver = FirmwareImageInfo { source: ImageSource::Driver, ..info.clone() };
        assert_eq!(serde_json::to_value(&driver).unwrap()["source"], "driver");
        // An answer or a record written before the source was recorded is a
        // file's.
        let mut older = json.clone();
        older.as_object_mut().unwrap().remove("source");
        assert_eq!(serde_json::from_value::<FirmwareImageInfo>(older).unwrap(), info);
        // Not possible: with its sentence; possible: the reason is null, and
        // still written.
        let no = serde_json::to_value(ImageRead::not_possible("the key holds values")).unwrap();
        assert_eq!(no, serde_json::json!({ "possible": false, "reason": "the key holds values" }));
        let yes = serde_json::to_value(ImageRead::possible()).unwrap();
        assert_eq!(yes, serde_json::json!({ "possible": true, "reason": null }));
        // An older service sends no `image_read`: not possible, no reason.
        assert_eq!(ImageRead::default(), ImageRead { possible: false, reason: None });
    }

    #[test]
    fn only_an_image_that_is_not_this_gpus_is_refused() {
        assert!(MapError::NotThisGpu("x".into()).refuses_image());
        assert!(!MapError::DoesNotReconcile("x".into()).refuses_image());
        assert!(!MapError::CannotRead("x".into()).refuses_image());
        assert!(!MapError::NotSupported("x".into()).refuses_image());
        assert_eq!(MapError::DoesNotReconcile("it does not fit".into()).to_string(), "it does not fit");
    }
}
