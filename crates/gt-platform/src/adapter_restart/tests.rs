//! Tests of the restart's refusals, parameters and answer. No test restarts
//! a device: the class installer is not even compiled into a test build,
//! and every id given to `restart_display_adapter` here is one the check
//! refuses.

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
    SetupDiGetDeviceInstanceIdW, DIGCF_ALLCLASSES, DIGCF_PRESENT, DI_NEEDREBOOT, DI_NEEDRESTART,
    DI_QUIETINSTALL, SETUP_DI_DEVICE_INSTALL_FLAGS,
};

use super::*;
use crate::devices::{enumerate_display_adapters, wide_to_string};

#[test]
fn parameters_are_a_property_change_of_one_device_in_the_current_profile() {
    let p = property_change_params();
    assert_eq!(p.ClassInstallHeader.cbSize as usize, std::mem::size_of::<SP_CLASSINSTALL_HEADER>());
    assert_eq!(p.ClassInstallHeader.cbSize, 8);
    assert_eq!(p.ClassInstallHeader.InstallFunction, DIF_PROPERTYCHANGE);
    assert_eq!(p.ClassInstallHeader.InstallFunction.0, 0x12);
    assert_eq!(p.StateChange, DICS_PROPCHANGE);
    assert_eq!(p.StateChange.0, 3);
    assert_eq!(p.Scope, DICS_FLAG_CONFIGSPECIFIC);
    assert_eq!(p.Scope.0, 2);
    assert_eq!(p.HwProfile, 0);
    // The size passed with the header is that of the whole structure.
    assert_eq!(std::mem::size_of::<SP_PROPCHANGE_PARAMS>(), 20);
}

#[test]
fn install_flags_map_to_the_outcome() {
    let none = SETUP_DI_DEVICE_INSTALL_FLAGS(0);
    assert_eq!(outcome_from_flags(none), RestartOutcome::Restarted);
    assert_eq!(outcome_from_flags(DI_QUIETINSTALL), RestartOutcome::Restarted);
    assert_eq!(outcome_from_flags(DI_NEEDREBOOT), RestartOutcome::WindowsRestartNeeded);
    assert_eq!(outcome_from_flags(DI_NEEDRESTART), RestartOutcome::WindowsRestartNeeded);
    let both = SETUP_DI_DEVICE_INSTALL_FLAGS(DI_NEEDREBOOT.0 | DI_NEEDRESTART.0);
    assert_eq!(outcome_from_flags(both), RestartOutcome::WindowsRestartNeeded);
    let mixed = SETUP_DI_DEVICE_INSTALL_FLAGS(DI_QUIETINSTALL.0 | DI_NEEDREBOOT.0);
    assert_eq!(outcome_from_flags(mixed), RestartOutcome::WindowsRestartNeeded);
}

#[test]
fn an_error_of_the_class_installer_itself_is_a_restart_that_may_have_been_made() {
    // Windows may have stopped the device before the call failed: the same
    // kind as an answer that could not be read, which the service takes for
    // "may have restarted"; not `Api`, which it takes for "nothing asked".
    let error = class_installer_failed(0x8007_001F);
    assert!(matches!(error, DeviceError::Failed(_)), "{error:?}");
    let text = error.to_string();
    assert!(text.contains("SetupDiCallClassInstaller failed with code 0x8007001f"), "{text}");
    assert!(text.contains("may be restarting"), "{text}");
}

#[test]
fn guid_is_written_in_the_registry_form() {
    assert_eq!(guid_text(&DISPLAY_CLASS_GUID), "{4d36e968-e325-11ce-bfc1-08002be10318}");
}

#[test]
fn empty_id_is_refused() {
    for id in ["", "   "] {
        let err = check_display_adapter(id).unwrap_err();
        assert!(matches!(err, DeviceError::Refused(_)), "{err:?}");
        assert!(err.to_string().contains("empty"), "{err}");
        assert!(matches!(restart_display_adapter(id), Err(DeviceError::Refused(_))));
    }
}

#[test]
fn id_with_a_nul_is_refused() {
    let err = check_display_adapter("PCI\\VEN_0000\0ROOT").unwrap_err();
    assert!(matches!(err, DeviceError::Refused(_)), "{err:?}");
    assert!(err.to_string().contains("NUL"), "{err}");
}

#[test]
fn made_up_ids_are_not_found() {
    let ids = [
        r"GPUTUNER\NO_SUCH_DEVICE\0000",
        r"PCI\VEN_FFFE&DEV_FFFE&SUBSYS_FFFEFFFE&REV_FF\9&deadbeef&0&00FF",
    ];
    for id in ids {
        let err = check_display_adapter(id).unwrap_err();
        assert!(matches!(err, DeviceError::NotFound(_)), "{id}: {err:?}");
        let text = err.to_string();
        assert!(text.contains(id), "{text}");
        assert!(text.contains("no device"), "{text}");
        assert!(matches!(restart_display_adapter(id), Err(DeviceError::NotFound(_))));
    }
}

/// A present device of a class other than the display class, found by a
/// read-only enumeration of every class.
fn present_device_of_another_class() -> Option<(String, GUID)> {
    // SAFETY: no class, no enumerator, no window; the call builds a set.
    let set = unsafe { SetupDiGetClassDevsW(None, None, None, DIGCF_PRESENT | DIGCF_ALLCLASSES) }
        .ok()?;
    let mut found = None;
    let mut index = 0;
    loop {
        let mut data = SP_DEVINFO_DATA {
            cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: `data` is a correctly sized, writable SP_DEVINFO_DATA.
        if unsafe { SetupDiEnumDeviceInfo(set, index, &mut data) }.is_err() {
            break;
        }
        index += 1;
        let class = data.ClassGuid;
        if class == DISPLAY_CLASS_GUID || class == GUID::zeroed() {
            continue;
        }
        let mut buf = [0u16; 512];
        // SAFETY: `data` belongs to this set; the slice gives the length.
        if unsafe { SetupDiGetDeviceInstanceIdW(set, &data, Some(&mut buf), None) }.is_ok() {
            found = Some((wide_to_string(&buf), class));
            break;
        }
    }
    // SAFETY: the set came from SetupDiGetClassDevsW and is destroyed once.
    let _ = unsafe { SetupDiDestroyDeviceInfoList(set) };
    found
}

#[test]
fn present_device_of_another_class_is_refused() {
    let (id, class) = present_device_of_another_class()
        .expect("every Windows machine has a present device outside the display class");
    let err = check_display_adapter(&id).unwrap_err();
    assert!(matches!(err, DeviceError::Refused(_)), "{id}: {err:?}");
    let text = err.to_string();
    assert!(text.contains(&id), "{text}");
    assert!(text.contains(&guid_text(&class)), "{text}");
    assert!(text.contains("not the display class"), "{text}");
    assert!(matches!(restart_display_adapter(&id), Err(DeviceError::Refused(_))));
}

#[test]
fn every_present_display_adapter_passes_the_check() {
    // Only the check: `restart_display_adapter` is never called with these.
    for adapter in enumerate_display_adapters().unwrap() {
        check_display_adapter(&adapter.instance_id)
            .unwrap_or_else(|e| panic!("{}: {e}", adapter.instance_id));
        // Instance ids are not case sensitive.
        check_display_adapter(&adapter.instance_id.to_ascii_lowercase())
            .unwrap_or_else(|e| panic!("{}: {e}", adapter.instance_id));
    }
}
