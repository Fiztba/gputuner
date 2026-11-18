//! What `gputuner override` prints for people. Values are shown as
//! `gputuner policies` shows a policy's values: watts and amperes, exactly,
//! to the thousandth. The offsets are left to `--json`.

use std::fmt::Write as _;

use gt_core::{
    FirmwareImageInfo, KeyEffect, KeyValue, MapPolicy, OverrideState, OverrideStatus, PowerMap,
    PowerPolicyRole, TouchedField,
};

use super::Shown;
use crate::policies::text::{in_unit, role_words};
use crate::tune::when;

/// The line that ends the text: where the offsets are.
pub(crate) const JSON_NOTE: &str =
    "The offsets are in the output of: gputuner override --json";

/// How to give a firmware image, where none has been given.
pub(crate) const HOW_TO_GIVE: &str = "give one with 'gputuner override image <file>' from an \
                                      administrator terminal";

/// What "not confirmed by the driver" means, said once under the factory
/// values when any of them is.
pub(crate) const UNCONFIRMED_NOTE: &str = "not confirmed by the driver: a value in the GPU's \
                                           driver key covers the field, so the driver could not \
                                           be seen to report the factory value; only the \
                                           firmware image vouches for it";

/// The roles that get a line of their own, in the order they are shown.
const ROLES: [PowerPolicyRole; 4] = [
    PowerPolicyRole::TotalBoardPower,
    PowerPolicyRole::BoardInputCurrent,
    PowerPolicyRole::CoreRail,
    PowerPolicyRole::MemoryRail,
];

/// What this app has done, in words.
fn status_words(status: OverrideStatus) -> &'static str {
    match status {
        OverrideStatus::None => "it has written no power-ceiling override",
    }
}

/// A firmware image in words: size, SHA-256, when it was taken and where
/// it is kept.
pub(crate) fn image_words(image: &FirmwareImageInfo) -> String {
    let kept = if image.stored {
        "kept in the data folder"
    } else {
        "held in memory only, not stored"
    };
    format!(
        "{} bytes, SHA-256 {}, taken {}, {kept}",
        image.bytes,
        image.sha256,
        when::utc(image.taken_at_unix_s)
    )
}

/// A policy's name in a sentence: `the total board power policy`, or
/// `policy 5` for one without a role.
fn policy_name(role: PowerPolicyRole, index: u32) -> String {
    match role {
        PowerPolicyRole::Other => format!("policy {index}"),
        role => format!("the {} policy", role_words(role)),
    }
}

/// The line of one policy's factory values. Returns whether any of them is
/// not confirmed.
fn policy_line(out: &mut String, policy: &MapPolicy) -> bool {
    let mut unconfirmed = false;
    let fields: Vec<String> = gt_core::MapFieldKind::ALL
        .iter()
        .map(|kind| {
            let field = policy.field(*kind);
            let value = in_unit(policy.unit, Some(field.factory));
            if field.confirmed {
                format!("{} {value}", kind.label())
            } else {
                unconfirmed = true;
                format!("{} {value} (not confirmed by the driver)", kind.label())
            }
        })
        .collect();
    let _ = writeln!(out, "    {}: {}", role_words(policy.role), fields.join(", "));
    unconfirmed
}

/// The factory values of a map.
fn factory_lines(out: &mut String, map: &PowerMap) {
    let _ = writeln!(out, "  factory values (firmware version {}):", map.firmware_version);
    let mut unconfirmed = false;
    for role in ROLES {
        if let Some(policy) = map.policy_with_role(role) {
            unconfirmed |= policy_line(out, policy);
        }
    }
    let without = map.policies.iter().filter(|p| p.role == PowerPolicyRole::Other).count();
    match without {
        0 => {}
        1 => {
            let _ = writeln!(out, "    1 more policy, without a role");
        }
        count => {
            let _ = writeln!(out, "    {count} more policies, without a role");
        }
    }
    if unconfirmed {
        let _ = writeln!(out, "    {UNCONFIRMED_NOTE}");
    }
}

/// The firmware version a decoded value names, in words.
fn version_words(version_hex: Option<&str>) -> String {
    match version_hex {
        None => "for any firmware version".to_owned(),
        Some(hex) => format!("only for the firmware version whose bytes are {hex}"),
    }
}

/// What a value that touches a policy field does.
fn touch_words(touched: &TouchedField, value: u32) -> String {
    format!(
        "sets the {} of {} to {}; the factory value is {}",
        touched.field.label(),
        policy_name(touched.role, touched.policy),
        in_unit(touched.unit, Some(value)),
        in_unit(touched.unit, Some(touched.factory)),
    )
}

/// What one value in the key does, as far as the map can tell.
pub(crate) fn key_value_words(value: &KeyValue, has_map: bool) -> String {
    let Some(record) = &value.record else {
        return format!("not in a form this build decodes; its bytes are {}", value.data_hex);
    };
    let version = version_words(record.version_hex.as_deref());
    let what = match &value.touches {
        Some(touched) => touch_words(touched, record.value),
        None if has_map => format!(
            "puts {} at offset 0x{:X}, a place the map does not describe",
            record.value, record.offset
        ),
        None => format!(
            "puts {} at offset 0x{:X}; with no map, what is there is not known",
            record.value, record.offset
        ),
    };
    format!("{what} ({version})")
}

/// Whether the values in the key are in effect, in words; `None` when the
/// map says the key holds none.
fn effect_words(effect: KeyEffect) -> Option<&'static str> {
    Some(match effect {
        KeyEffect::NoValues => return None,
        KeyEffect::InEffect => "they are in effect: the driver reports what the firmware image \
                                holds with every value applied",
        KeyEffect::NotInEffect => "they are not in effect: the driver reports the factory values, \
                                   because it has not loaded them since they were written, or it \
                                   passes them over",
        KeyEffect::UnversionedOnly => "only the values that name no firmware version are in \
                                       effect: the driver passes over those that name one",
        KeyEffect::Undecided => "whether they are in effect cannot be told: they change nothing \
                                 the driver reports",
    })
}

/// The values in the GPU's driver key.
fn key_lines(out: &mut String, state: &OverrideState) {
    if let Some(why) = &state.key_error {
        let _ = writeln!(out, "  values in the GPU's driver key: could not be read ({why})");
        return;
    }
    if state.key_values.is_empty() {
        let _ = writeln!(out, "  values in the GPU's driver key: none");
        return;
    }
    let _ = writeln!(out, "  values in the GPU's driver key:");
    let map = state.map.as_ref();
    for value in &state.key_values {
        let _ = writeln!(out, "    {}: {}", value.name, key_value_words(value, map.is_some()));
    }
    let effect = match map {
        Some(map) => effect_words(map.key_effect),
        None => Some("whether they are in effect cannot be told without a map"),
    };
    if let Some(effect) = effect {
        let _ = writeln!(out, "    {effect}");
    }
}

/// The lines of one GPU's state, under a heading with its label.
pub(crate) fn state_lines(out: &mut String, label: &str, state: &OverrideState) {
    let _ = writeln!(out, "\nGPU {label}");
    let _ = writeln!(out, "  what this app has done: {}", status_words(state.status));
    match &state.image {
        Some(image) => {
            let _ = writeln!(out, "  firmware image: {}", image_words(image));
        }
        None => {
            let _ = writeln!(out, "  firmware image: none has been given; {HOW_TO_GIVE}");
        }
    }
    match (&state.map, &state.no_map_reason) {
        (Some(map), _) => factory_lines(out, map),
        (None, Some(why)) => {
            let _ = writeln!(out, "  factory values: no map ({why})");
        }
        (None, None) => {
            let _ = writeln!(out, "  factory values: no map, and no reason was given");
        }
    }
    key_lines(out, state);
}

/// `override`: every GPU in `gpus`, read through `source`, then where the
/// offsets are.
pub fn show(source: &str, gpus: &[Shown]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "GPUTuner power-ceiling override (source: {source})");
    if gpus.is_empty() {
        let _ = writeln!(out, "No GPUs found.");
        return out;
    }
    for gpu in gpus {
        state_lines(&mut out, &gpu.label, &gpu.state);
    }
    let _ = writeln!(out, "\n{JSON_NOTE}");
    out
}

/// What became of an image handed over, then the state as `override`
/// prints it. `direct` says that the in-process engine took it, which
/// stores nothing.
pub fn taken(direct: bool, label: &str, state: &OverrideState) -> String {
    let mut out = String::new();
    if direct {
        let _ = writeln!(
            out,
            "Nothing was stored and the service was not asked: the in-process engine built what \
             this firmware image gives, in memory, for this command only."
        );
    }
    match &state.image {
        Some(image) if image.stored => {
            let _ = writeln!(out, "The firmware image was taken and kept in the data folder.");
        }
        Some(_) => {
            let _ = writeln!(out, "The firmware image was taken and is held in memory only.");
        }
        None => {
            let _ = writeln!(out, "The firmware image was taken, but the state shows no image.");
        }
    }
    match (&state.map, &state.no_map_reason) {
        (Some(_), _) => {
            let _ = writeln!(out, "It gives a map: the factory values are below.");
        }
        (None, Some(why)) => {
            let _ = writeln!(out, "It gives no map: {why}");
        }
        (None, None) => {
            let _ = writeln!(out, "It gives no map, and no reason was given.");
        }
    }
    state_lines(&mut out, label, state);
    let _ = writeln!(out, "\n{JSON_NOTE}");
    out
}
