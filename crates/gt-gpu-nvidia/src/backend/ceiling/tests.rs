//! Tests of the map as the backend builds it: which reason comes first,
//! and how the trait's two reads are wired. The images are assembled in
//! memory and the driver's answers are slice 1's fixture, so no test needs
//! an NVIDIA GPU; the tests that ask this machine hold whatever is fitted.

use std::cell::Cell;
use std::sync::Arc;

use gt_core::backend::GpuBackend;
use gt_core::ceiling::KeyEffect;
use gt_core::identity::GpuId;
use gt_core::power_policy::PowerPolicyRole;
use gt_platform::adapter_registry::name_has_prefix;

use super::*;
use crate::backend::policies::{policy_entries, POLICY_LIMITS_ITEM};
use crate::backend::{Libs, PlatformUnavailable};
use crate::firmware::fixture::{Parts, BIOS_TOKEN, OTHER_TOKEN, PERFORMANCE_TOKEN};
use crate::firmware_map::decode_value;
use crate::nvapi::power::fixture::{info_buffer, monitor_buffer, LAPTOP_CHANNELS, LAPTOP_POLICIES};
use crate::nvapi::power::{decode_monitor_info, decode_policy_info};
use crate::nvapi::NvapiError;
use crate::nvml::NvmlError;

/// The driver's policies of slice 1's fixture, read without a failure.
fn laptop_policies() -> Partial<Vec<PowerPolicyEntry>> {
    let info = decode_policy_info(&info_buffer(&LAPTOP_POLICIES)).unwrap();
    let monitor = decode_monitor_info(&monitor_buffer(&LAPTOP_CHANNELS)).unwrap();
    policy_entries(&info, Ok(monitor), None)
}

/// What a machine with the laptop's policies, the GPU and the firmware
/// version of `parts` and an empty key reads.
fn inputs_for(parts: &Parts) -> MapInputs {
    MapInputs {
        device_id: Some(parts.device_id),
        firmware_version: Some(parts.version_text()),
        policies: laptop_policies(),
        values: Ok(Vec::new()),
    }
}

/// The laptop-like file, and what its machine reads.
fn laptop() -> (Vec<u8>, MapInputs) {
    let parts = Parts::laptop();
    (parts.build().bytes, inputs_for(&parts))
}

/// The map of `image` against `inputs`.
fn map_of(image: &[u8], inputs: &MapInputs) -> Result<PowerMap, MapError> {
    power_map(image, || inputs.clone())
}

/// A read of the policies that failed at `item`.
fn failed(item: &str) -> Partial<Vec<PowerPolicyEntry>> {
    Partial::failed(item, GpuError::DeviceNotFound)
}

#[test]
fn the_map_is_built_from_the_image_the_identity_the_policies_and_the_key() {
    use PowerPolicyRole::{BoardInputCurrent, CoreRail, TotalBoardPower};
    let (image, inputs) = laptop();
    let map = map_of(&image, &inputs).unwrap();
    assert_eq!((map.firmware_version.as_str(), map.field_position), ("95.03.40.00.12", 2));
    assert_eq!(map.policies.len(), 13);
    assert!(map.proves_factory());
    // The roles and units are those of the power reading.
    let board = map.policy_with_role(TotalBoardPower).unwrap();
    assert_eq!((board.index, board.max.offset, board.max.factory), (2, 0x9_731B, 175_000));
    assert_eq!(map.policy_with_role(CoreRail).unwrap().max.offset, 0x9_7704);
    assert_eq!(map.policy_with_role(BoardInputCurrent).unwrap().max.offset, 0x9_7598);
    // The driver's version text is compared without regard to case.
    let version = Some("95.03.40.00.12".to_lowercase());
    let lower = MapInputs { firmware_version: version, ..inputs.clone() };
    assert_eq!(map_of(&image, &lower).unwrap(), map);
    // A value in the key is part of the comparison.
    let mut data = vec![0u8; 5];
    data.extend(0x9_7368u32.to_le_bytes());
    data.push(4);
    data.extend(250_000u32.to_le_bytes());
    let values = Ok(vec![decode_value("romOverride00", &data)]);
    let with_value = MapInputs { values, ..inputs };
    assert_eq!(map_of(&image, &with_value).unwrap().key_effect, KeyEffect::Undecided);
}

#[test]
fn a_file_that_is_no_image_is_refused_before_the_machine_is_asked() {
    let asked = Cell::new(0);
    let read = || {
        asked.set(asked.get() + 1);
        laptop().1
    };
    let no_images: [&[u8]; 3] = [&[], &[0x55, 0xAA], &[0u8; 4096]];
    for garbage in no_images {
        let refused = power_map(garbage, read).unwrap_err();
        assert!(matches!(refused, MapError::NotThisGpu(_)), "{refused:?}");
        assert!(refused.refuses_image());
    }
    assert_eq!(asked.get(), 0);
    // A readable image asks once.
    let (image, _) = laptop();
    assert!(power_map(&image, read).is_ok());
    assert_eq!(asked.get(), 1);
}

#[test]
fn an_image_for_another_gpu_or_of_another_version_is_not_this_gpus() {
    let (image, inputs) = laptop();
    let not_this_gpus = |inputs: MapInputs| match map_of(&image, &inputs).unwrap_err() {
        MapError::NotThisGpu(text) => text,
        other => panic!("{other:?}"),
    };
    let other_device = not_this_gpus(MapInputs { device_id: Some(0x4321), ..inputs.clone() });
    assert!(other_device.contains("another GPU"), "{other_device}");
    let version = Some("95.03.40.00.13".to_owned());
    let other_version = not_this_gpus(MapInputs { firmware_version: version.clone(), ..inputs });
    assert!(other_version.contains("95.03.40.00.13"), "{other_version}");
    // Whatever was read and differs settles it, even when nothing else
    // could be read.
    let nothing_else = MapInputs {
        device_id: Some(0x4321),
        firmware_version: None,
        policies: failed(POLICY_INFO_ITEM),
        values: Err(GpuError::DeviceNotFound),
    };
    assert!(not_this_gpus(nothing_else.clone()).contains("another GPU"));
    let only_version = MapInputs { device_id: None, firmware_version: version, ..nothing_else };
    assert!(not_this_gpus(only_version).contains("95.03.40.00.13"));
}

#[test]
fn what_could_not_be_read_is_said_and_the_image_is_not_blamed() {
    let (image, inputs) = laptop();
    let cannot_read = |inputs: MapInputs| match map_of(&image, &inputs).unwrap_err() {
        MapError::CannotRead(text) => text,
        other => panic!("{other:?}"),
    };
    let no_device = cannot_read(MapInputs { device_id: None, ..inputs.clone() });
    assert!(no_device.contains("the GPU's PCI device id could not be read"), "{no_device}");
    let no_version = cannot_read(MapInputs { firmware_version: None, ..inputs.clone() });
    let said = "the firmware version the GPU runs could not be read";
    assert!(no_version.contains(said), "{no_version}");
    // The policy table, or what its channels measure.
    for item in [POLICY_INFO_ITEM, MONITOR_INFO_ITEM] {
        let text = cannot_read(MapInputs { policies: failed(item), ..inputs.clone() });
        let said = "the driver's power policies could not be read (GPU not found)";
        assert!(text.contains(said), "{text}");
    }
    let mut partly = laptop_policies();
    partly.push_error(MONITOR_INFO_ITEM, GpuError::DeviceNotFound);
    let text = cannot_read(MapInputs { policies: partly, ..inputs.clone() });
    assert!(text.contains("power policies"), "{text}");
    // A policy with one of its three numbers missing.
    let mut holed = laptop_policies();
    holed.value[2].max_raw = None;
    let text = cannot_read(MapInputs { policies: holed, ..inputs.clone() });
    assert!(text.contains("of power policy 2,"), "{text}");
    // No policy at all.
    let none = Partial::complete(Vec::new());
    let text = cannot_read(MapInputs { policies: none, ..inputs.clone() });
    assert!(text.contains("the driver reports no power policies"), "{text}");
    // The key.
    let values = Err(GpuError::other("the display adapter was not found"));
    let text = cannot_read(MapInputs { values, ..inputs.clone() });
    let said = "the GPU's driver key could not be read (the display adapter was not found)";
    assert!(text.contains(said), "{text}");

    // The limits in force are no part of a map: a failed read of those
    // alone does not stand in the way.
    let mut no_limits = laptop_policies();
    no_limits.push_error(POLICY_LIMITS_ITEM, GpuError::DeviceNotFound);
    no_limits.push_error("policy_2", GpuError::other("the driver returned no limit"));
    assert!(map_of(&image, &MapInputs { policies: no_limits, ..inputs }).is_ok());
}

#[test]
fn an_image_that_is_this_gpus_and_gives_no_map_does_not_reconcile() {
    // No performance token: this GPU's image, and no table to compare,
    // whether or not the driver could be read.
    let parts = Parts { tokens: vec![OTHER_TOKEN, BIOS_TOKEN], ..Parts::laptop() };
    let image = parts.build().bytes;
    for policies in [laptop_policies(), failed(POLICY_INFO_ITEM)] {
        let refused = map_of(&image, &MapInputs { policies, ..inputs_for(&parts) }).unwrap_err();
        assert!(matches!(refused, MapError::DoesNotReconcile(_)), "{refused:?}");
        assert!(!refused.refuses_image());
    }
    // No BIOS data: the file cannot be told to be this GPU's.
    let parts = Parts { tokens: vec![PERFORMANCE_TOKEN], ..Parts::laptop() };
    let refused = map_of(&parts.build().bytes, &inputs_for(&parts)).unwrap_err();
    assert!(matches!(refused, MapError::NotThisGpu(_)), "{refused:?}");
    // A driver that reports other numbers than the image holds.
    let (image, inputs) = laptop();
    let mut raised = laptop_policies();
    raised.value[2].max_raw = Some(250_000);
    let refused = map_of(&image, &MapInputs { policies: raised, ..inputs }).unwrap_err();
    assert!(matches!(&refused, MapError::DoesNotReconcile(text) if text.contains("12 of the 13")));
    assert!(!refused.refuses_image());
}

/// A backend whose two libraries did not load and that has no adapter
/// record. It touches no hardware.
pub(super) fn without_libraries() -> NvidiaBackend {
    let libs = Libs {
        platform: Err(PlatformUnavailable::NvapiNotLoaded(NvapiError::LibraryUnavailable)),
        nvml: Err(NvmlError::LibraryUnavailable),
        nvapi: Err(NvapiError::LibraryUnavailable),
    };
    NvidiaBackend::new(Arc::new(crate::backend::Shared::new(libs)), 0, None)
}

#[test]
fn a_backend_that_can_read_nothing_refuses_without_blaming_a_good_image() {
    let b = without_libraries();
    let id = b.id().clone();
    let no_adapter = GpuError::other("the display adapter was not found");
    assert_eq!(b.read_override_values(&id), Err(no_adapter));
    let refused = b.build_power_map(&id, &[0x55, 0xAA]).unwrap_err();
    assert!(matches!(refused, MapError::NotThisGpu(_)), "{refused:?}");
    let (image, _) = laptop();
    let refused = b.build_power_map(&id, &image).unwrap_err();
    assert!(matches!(&refused, MapError::CannotRead(text) if text.contains("device id")));
    assert!(!refused.refuses_image());
    // Another GPU's id is refused before anything is read or parsed.
    let other = GpuId::new("someone-else");
    assert_eq!(b.read_override_values(&other), Err(GpuError::DeviceNotFound));
    let refused = b.build_power_map(&other, &image).unwrap_err();
    assert_eq!(refused, MapError::CannotRead("GPU not found".into()));
}

/// The five bytes of a version text like `95.03.40.00.12`.
fn version_bytes(text: &str) -> Option<(u32, u8)> {
    let parts = text.split('.').map(|part| u8::from_str_radix(part, 16).ok());
    let bytes: Vec<u8> = parts.collect::<Option<_>>()?;
    let [a, b, c, d, oem] = bytes.as_slice() else { return None };
    Some((u32::from_be_bytes([*a, *b, *c, *d]), *oem))
}

#[test]
fn the_key_of_this_machine_is_read_sorted_and_agrees_with_the_modification_check() {
    for b in NvidiaBackend::open_all() {
        let Ok(values) = b.read_override_values(b.id()) else { continue };
        assert!(values.iter().all(|value| name_has_prefix(&value.name, ROM_OVERRIDE_PREFIX)));
        let names: Vec<String> = values.iter().map(|value| value.name.to_ascii_lowercase()).collect();
        assert!(names.windows(2).all(|pair| pair[0] <= pair[1]), "{names:?}");
        for value in &values {
            let hex = &value.data_hex;
            assert!(hex.len() % 2 == 0, "{}", value.name);
            assert!(hex.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')), "{}", value.name);
            let known_form = hex.len() == 28 && &hex[18..20] == "04";
            assert_eq!(value.record.is_some(), known_form, "{}", value.name);
        }
        // The modification check reads the same key.
        let modifications = b.detect_modifications(b.id());
        if modifications.is_complete() {
            assert_eq!(modifications.value.is_empty(), values.is_empty());
        }
    }
}

#[test]
fn an_image_made_up_for_this_machine_is_never_mapped() {
    assert_eq!(version_bytes("95.03.40.00.12"), Some((0x9503_4000, 0x12)));
    assert_eq!(version_bytes("95.03.40.00"), None);
    for b in NvidiaBackend::open_all() {
        let id = b.id().clone();
        let refused = b.build_power_map(&id, &[]).unwrap_err();
        assert!(matches!(refused, MapError::NotThisGpu(_)), "{refused:?}");
        let identity = b.identity().value;
        let Some(device_id) = identity.pci.map(|pci| pci.device_id) else { continue };
        // Made up for another device: never this GPU's.
        let other = Parts { device_id: device_id ^ 1, ..Parts::small() };
        let refused = b.build_power_map(&id, &other.build().bytes).unwrap_err();
        assert!(matches!(refused, MapError::NotThisGpu(_)), "{refused:?}");
        // Made up for this device and its firmware version, with a table of
        // made-up numbers: this GPU's by its ids, and it does not reconcile
        // (or the driver could not be read). Never a map, never a panic.
        let reported = identity.vbios_version.as_deref();
        let Some(version) = reported.and_then(version_bytes) else { continue };
        let own = Parts { device_id, version, ..Parts::small() };
        let refused = b.build_power_map(&id, &own.build().bytes).unwrap_err();
        let kept = matches!(refused, MapError::DoesNotReconcile(_) | MapError::CannotRead(_));
        assert!(kept && !refused.refuses_image(), "{refused:?}");
    }
}
