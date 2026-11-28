//! A ceiling of this app's in force, made up in memory: an override journal
//! of ceilings whose check after the driver loaded has passed, and the
//! values it names as the driver key holds them. For tests that need a
//! control with a ceiling without walking the whole path of the override
//! (the engine's own tests walk it with `tests_ceiling_path`). Nothing here
//! touches hardware or the registry: the journal is a value, and saving it
//! is the test's business, in a folder of its own.

use gt_core::{
    GpuId, MapFieldKind, OverrideCheck, OverrideRequest, OverrideValue, PlannedValue,
    PowerPolicyRole, PowerPolicyUnit, TouchedField,
};

use super::ceiling::fake_key_value;
use crate::ceiling::journal::{JournalIdentity, JournalStatus, OverrideJournal};

/// A value written for the maximum of the policy `policy` with `role` and
/// `unit`: `value` in place of the factory `factory`, under the name
/// `romOverride` and two hexadecimal digits of `policy`, in the form
/// [`fake_key_value`] gives.
pub fn fake_raised_value(
    policy: u32,
    role: PowerPolicyRole,
    unit: PowerPolicyUnit,
    factory: u32,
    value: u32,
) -> PlannedValue {
    let name = format!("romOverride{policy:02X}");
    let offset = 0x100A + policy * 0x40;
    let touches = TouchedField { policy, role, unit, field: MapFieldKind::Maximum, factory };
    PlannedValue { data_hex: fake_key_value(&name, offset, value).data_hex, name, touches, value }
}

/// What the driver key holds while `written` is in it, byte for byte.
pub fn fake_key_of(written: &[PlannedValue]) -> Vec<OverrideValue> {
    written
        .iter()
        .map(|value| {
            let offset = 0x100A + value.touches.policy * 0x40;
            fake_key_value(&value.name, offset, value.value)
        })
        .collect()
}

/// An override journal of ceilings on `gpu` that writes `written`, whose
/// check after the driver loaded has passed: on trial while the key holds
/// [`fake_key_of`] `written`. It names no run of Windows, so it is never
/// taken for one written in the run that is going on.
pub fn fake_ceiling_on_trial(gpu: &str, written: Vec<PlannedValue>) -> OverrideJournal {
    let request = OverrideRequest { power_ceiling_mw: None, ..OverrideRequest::default() };
    let factory = written.iter().map(|value| value.touches).collect();
    OverrideJournal {
        gpu: GpuId::new(gpu),
        identity: JournalIdentity {
            pci: None,
            firmware_version: "1.0".into(),
            vbios_version: Some("1.0".into()),
            driver_version: Some("1.0".into()),
        },
        proof: false,
        request,
        written,
        key_before: Vec::new(),
        factory,
        policies: Vec::new(),
        platform: None,
        boot_session: None,
        written_at_unix_s: 1_763_467_200,
        who: "MACHINE\\owner".into(),
        status: JournalStatus::Written,
        first_run: None,
        check: Some(OverrideCheck {
            at_unix_s: 1_763_467_500,
            passed: true,
            text: "The check after the driver loaded passed.".into(),
            platform_before: None,
            platform_after: None,
            enforced_limit_mw: None,
        }),
        owed: None,
        deleted_after_load: None,
        kept: None,
        reload: None,
        image_sha256: None,
    }
}
