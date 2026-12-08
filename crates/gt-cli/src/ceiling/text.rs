//! What `gputuner override` prints for people. Values are shown as
//! `gputuner policies` shows a policy's values: watts and amperes, exactly,
//! to the thousandth. The offsets are left to `--json`. The status is said
//! in words with its wire name after it; a value in the key that this app
//! wrote is marked as its own; while an override is written, what was
//! written, when, and whether the driver still has to load them (with the
//! two ways to that: a reload now, or the next restart of Windows); while a
//! reload of the driver is under way, when it began; after the
//! driver has loaded the values, the check, the proof's record and, while
//! an override is in force, how to keep it or take it back (`check.rs`).
//! Above the GPUs, whether "allow unvalidated overrides" is on for the
//! machine (`switch.rs`).

use std::fmt::Write as _;

use gt_core::{
    FirmwareImageInfo, KeyEffect, KeyValue, MapPolicy, OverrideState, OverrideStatus, OwnOverride,
    PlannedValue, PowerMap, PowerPolicyRole, TouchedField,
};

use super::check::{after_write_lines, proof_on_trial};
use super::plan::text::field_words;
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

/// The mark after a value in the key that this app wrote.
pub(crate) const OWN_MARK: &str = " (GPUTuner's own)";

/// What this app has done, in words, with the wire name of the status
/// after it (but for `none`). An override on trial that is the proof is
/// said to be a proof that passed.
pub(crate) fn status_words(state: &OverrideState) -> &'static str {
    match state.status {
        OverrideStatus::None => "it has written no power-ceiling override",
        OverrideStatus::Written => {
            "written: its override values are in the GPU's driver key, byte for byte as it wrote \
             them (written)"
        }
        OverrideStatus::RemovalPending if state.foreign_removed.is_some() => {
            "removal pending: it has deleted override values it did not write, but the driver holds \
             what it loaded from them until it loads again: gputuner override reload, which \
             reloads the graphics driver now (the screen may go black for a moment), or the next \
             restart of Windows (removal_pending)"
        }
        OverrideStatus::RemovedExternally if state.key_values.iter().any(|value| value.own) => {
            "removed externally, in part: somebody else removed or changed some of the values it \
             wrote; the rest are still in the GPU's driver key as it wrote them, and gputuner \
             override remove deletes those and leaves alone what somebody else changed \
             (removed_externally)"
        }
        OverrideStatus::RemovalPending => {
            "removal pending: it has deleted its override values, but the driver holds the values \
             it loaded until it loads again: gputuner override reload, which reloads the graphics \
             driver now (the screen may go black for a moment), or the next restart of Windows \
             (removal_pending)"
        }
        OverrideStatus::OnTrial if proof_on_trial(state) => {
            "on trial: the proof passed: the driver loaded the value and reported exactly the \
             planned change (on_trial)"
        }
        OverrideStatus::OnTrial => {
            "on trial: the driver loaded its override values and reported exactly what was \
             planned, and no other change (on_trial)"
        }
        OverrideStatus::Kept => {
            "kept: the driver loaded its override values and reported exactly what was planned, \
             and the override was kept after its trial (kept)"
        }
        OverrideStatus::Ineffective => {
            "ineffective: the driver loaded its override values, but the maximum they set did not \
             move, so the override does not work on this machine; it deleted its values \
             (ineffective)"
        }
        OverrideStatus::Unexpected => {
            "unexpected: the driver loaded its override values and reported a change that was not \
             planned; it deleted its values, and a restart of Windows after that brings the \
             factory values back (unexpected)"
        }
        OverrideStatus::RemovedAtStart => {
            "removed at start: the first run of Windows under its override values did not end in \
             an orderly way, or the GPU was missing or reported a problem; it deleted its values \
             when the service started, and a restart of Windows after that brings the factory \
             values back (removed_at_start)"
        }
        OverrideStatus::IdentityChanged => {
            "identity changed: the GPU or its firmware version is no longer the one its override \
             values were written for; it deleted its values, and a restart of Windows after that \
             brings the factory values back (identity_changed)"
        }
        OverrideStatus::RemovedInSafeMode => {
            "removed in Safe Mode: Windows was started in Safe Mode, where the NVIDIA driver is \
             not loaded, and the service deleted its values there without being asked; the next \
             normal start of Windows brings the factory values back (removed_in_safe_mode)"
        }
        OverrideStatus::RemovedExternally => {
            "removed externally: the values it wrote are gone from the GPU's driver key, or \
             somebody else changed them; it does not write them again by itself \
             (removed_externally)"
        }
        OverrideStatus::ReloadFailed => {
            "reload failed: it restarted the display adapter to load or to unload its override \
             values, and the adapter did not come back as it should; it deleted its values and \
             restarted the adapter once more, and if the GPU is still not back, a restart of \
             Windows brings the factory values back (reload_failed)"
        }
        OverrideStatus::Unknown => {
            "not known: the override journal cannot be read, and nothing is written until that is \
             sorted out (unknown)"
        }
    }
}

/// Each of `values` as written to the key: name, field in words, factory
/// and new value, then the bytes, each line after `indent`.
pub(crate) fn written_value_lines(out: &mut String, values: &[PlannedValue], indent: &str) {
    for value in values {
        let unit = value.touches.unit;
        let _ = writeln!(
            out,
            "{indent}{}: {}: factory value {}, new value {}",
            value.name,
            field_words(value),
            in_unit(unit, Some(value.touches.factory)),
            in_unit(unit, Some(value.value)),
        );
        let _ = writeln!(out, "{indent}  bytes {}", value.data_hex);
    }
}

/// What kind of override was written, in words.
pub(crate) fn own_kind(own: &OwnOverride) -> &'static str {
    if own.proof {
        "the proof, which raises nothing"
    } else {
        "raised ceilings"
    }
}

/// The two ways to have the graphics driver load again, in a sentence's
/// words: a reload now, or the next restart of Windows.
pub(crate) const BOTH_WAYS: &str = "gputuner override reload, which reloads the graphics driver \
                                    now (the screen may go black for a moment), or the next restart \
                                    of Windows";

/// The load of the driver that puts written values in effect, in words:
/// whether it is still needed, and if so the two ways to it.
pub(crate) fn restart_words(restart_needed: bool) -> String {
    if restart_needed {
        format!(
            "still needed: nothing has changed for the GPU yet, because the driver reads these \
             values only when it loads; it loads again with {BOTH_WAYS}"
        )
    } else {
        "done: the driver has loaded again since the values were written".to_owned()
    }
}

/// What this app wrote, while its override is written.
fn own_lines(out: &mut String, own: &OwnOverride) {
    let _ = writeln!(
        out,
        "  what was written: {}, at {}",
        own_kind(own),
        when::utc(own.written_at_unix_s)
    );
    written_value_lines(out, &own.values, "    ");
    let _ = writeln!(out, "  load of the driver: {}", restart_words(own.restart_needed));
}

/// A reload of the graphics driver that this app began and that is still
/// under way, when there is one.
fn reload_line(out: &mut String, state: &OverrideState) {
    if let Some(begun) = state.reload_begun_at_unix_s {
        let _ = writeln!(
            out,
            "  reload of the graphics driver: begun at {}, and under way: the display adapter is \
             being restarted, and what came of it is said here once the driver has loaded again",
            when::utc(begun)
        );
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
    let source = match image.source {
        gt_core::ImageSource::File => "",
        gt_core::ImageSource::Driver => ", read from the driver",
    };
    format!(
        "{} bytes, SHA-256 {}, taken {}{source}, {kept}",
        image.bytes,
        image.sha256,
        when::utc(image.taken_at_unix_s)
    )
}

/// Whether the service can read the firmware image from the driver now, in
/// the words of a state line; said where no image is held. Pure.
pub(crate) fn image_read_words(state: &OverrideState) -> String {
    match (&state.image_read.reason, state.image_read.possible) {
        (_, true) => "possible: 'gputuner override image' from an administrator terminal asks \
                      the service to read it"
            .to_owned(),
        (Some(why), false) => format!("not possible now: {why}"),
        (None, false) => "not known: the service did not say".to_owned(),
    }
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
        let mark = if value.own { OWN_MARK } else { "" };
        let words = key_value_words(value, map.is_some());
        let _ = writeln!(out, "    {}{mark}: {words}", value.name);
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
/// The removal of override values this app did not write that the state
/// names: when, which, and whether the driver has loaded again since.
fn foreign_removed_lines(out: &mut String, foreign: &gt_core::ForeignRemoved) {
    let names = if foreign.names.is_empty() { "none named".to_owned() } else { foreign.names.join(", ") };
    let _ = writeln!(
        out,
        "  values GPUTuner did not write, removed at {}: {names}",
        when::utc(foreign.removed_at_unix_s)
    );
    let after = match (&foreign.after_load, foreign.load_needed) {
        (_, true) => format!("still needed: the driver holds what it loaded from them until it loads again with {BOTH_WAYS}"),
        (Some(after), false) if after.at_factory => format!("done, and the driver reports the factory values: {}", after.text),
        (Some(after), false) => format!("done, and it could not be checked what the driver reports: {}", after.text),
        (None, false) => "done: Windows has been started again since".to_owned(),
    };
    let _ = writeln!(out, "  load of the driver after that removal: {after}");
}

pub(crate) fn state_lines(out: &mut String, label: &str, state: &OverrideState) {
    let _ = writeln!(out, "\nGPU {label}");
    let _ = writeln!(out, "  what this app has done: {}", status_words(state));
    reload_line(out, state);
    if let Some(own) = &state.own {
        own_lines(out, own);
    }
    if let Some(foreign) = &state.foreign_removed {
        foreign_removed_lines(out, foreign);
    }
    after_write_lines(out, state);
    match &state.image {
        Some(image) => {
            let _ = writeln!(out, "  firmware image: {}", image_words(image));
        }
        None => {
            let _ = writeln!(out, "  firmware image: none has been given; {HOW_TO_GIVE}");
            let _ = writeln!(out, "  read from the driver: {}", image_read_words(state));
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

/// `override`: whether "allow unvalidated overrides" is on for the machine
/// (`switch`: on, off, or why the settings could not be read; `None` when
/// they were not asked for), every GPU in `gpus`, read through `source`,
/// then where the offsets are.
pub fn show(source: &str, switch: Option<&Result<bool, String>>, gpus: &[Shown]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "GPUTuner power-ceiling override (source: {source})");
    if gpus.is_empty() {
        let _ = writeln!(out, "No GPUs found.");
        return out;
    }
    if let Some(switch) = switch {
        super::switch::state_line(&mut out, switch);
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
