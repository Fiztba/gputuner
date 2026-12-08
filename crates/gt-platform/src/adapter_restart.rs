//! Restarting a display adapter's device, so that its driver loads again.
//!
//! **This changes the machine:** [`restart_display_adapter`] asks Windows to
//! stop one display adapter and start it again. The screen may go black for a
//! moment, and a program that is using the GPU can lose its picture. The
//! service calls it for the power-ceiling override alone, on request, after
//! it has closed the vendor's libraries (`docs/ARCHITECTURE.md`, "Without a
//! restart of Windows"). Nothing else in this crate stops or starts a
//! device, and no test calls it.
//!
//! The restart is Windows' own documented way of restarting one device: the
//! class installer is called with `DIF_PROPERTYCHANGE` and a
//! `DICS_PROPCHANGE` state change ("the device's properties changed"), for
//! one device instance in the current hardware profile. The device
//! information set holds that one instance and nothing else; nothing is
//! applied to a class or to a set of devices, and nothing is disabled,
//! enabled, removed or uninstalled.
//!
//! Before anything is asked of Windows that could change something,
//! [`check_display_adapter`] makes sure the instance id is that of a
//! present device of the display class. That check only reads.

use windows::core::{GUID, HSTRING};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiCreateDeviceInfoList, SetupDiDestroyDeviceInfoList, SetupDiOpenDeviceInfoW,
    DICS_FLAG_CONFIGSPECIFIC, DICS_PROPCHANGE, DIF_PROPERTYCHANGE, DI_NEEDREBOOT, DI_NEEDRESTART,
    HDEVINFO, SETUP_DI_DEVICE_INSTALL_FLAGS, SP_CLASSINSTALL_HEADER, SP_DEVINFO_DATA,
    SP_PROPCHANGE_PARAMS,
};
// The calls that change something exist only outside a test build.
#[cfg(not(test))]
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiCallClassInstaller, SetupDiGetDeviceInstallParamsW, SetupDiSetClassInstallParamsW,
    SP_DEVINSTALL_PARAMS_W,
};

use crate::devices::{api_err, DevInfoSet, DeviceError, DISPLAY_CLASS_GUID};

#[cfg(test)]
mod tests;

/// What Windows answered to the request to restart a display adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestartOutcome {
    /// Windows restarted the device. The call returns before the adapter's
    /// interface has arrived again: [`crate::adapter_watch`] says when.
    Restarted,
    /// Windows could not stop the device now and asks for a restart of the
    /// computer instead. The device is as it was.
    WindowsRestartNeeded,
}

/// **Restarts the display adapter with this device instance id.**
///
/// Before anything is asked of Windows, it refuses an instance id that is
/// not a present device of the display class.
pub fn restart_display_adapter(instance_id: &str) -> Result<RestartOutcome, DeviceError> {
    let device = open_display_adapter(instance_id)?;
    ask_windows(&device)
}

/// Checks, reading only, that `instance_id` names a device that is present
/// now and whose setup class is the display class: the check
/// [`restart_display_adapter`] makes before it asks Windows anything.
///
/// An empty id, an id no device has, a device that is not present and a
/// device of any other class are refused with a sentence that names the id
/// and the reason ([`DeviceError::NotFound`] or [`DeviceError::Refused`]).
pub fn check_display_adapter(instance_id: &str) -> Result<(), DeviceError> {
    open_display_adapter(instance_id).map(drop)
}

/// A device information set that holds exactly one device instance, with
/// that instance's data. The set is destroyed when this is dropped.
struct OneDevice {
    set: HDEVINFO,
    data: SP_DEVINFO_DATA,
}

impl Drop for OneDevice {
    fn drop(&mut self) {
        // SAFETY: the set came from SetupDiCreateDeviceInfoList, is owned by
        // this value alone and is destroyed once, here.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.set) };
    }
}

/// Opens the one device `instance_id` names, after the refusals; reads only.
fn open_display_adapter(instance_id: &str) -> Result<OneDevice, DeviceError> {
    if instance_id.trim().is_empty() {
        return Err(DeviceError::Refused(
            "No display adapter was restarted: the device instance id given is empty.".to_owned(),
        ));
    }
    if instance_id.contains('\0') {
        return Err(DeviceError::Refused(format!(
            "No display adapter was restarted: the device instance id {instance_id:?} \
             contains a NUL character."
        )));
    }

    // An empty set of no particular class, so that a device of another
    // class is opened and named rather than failing as a class mismatch.
    // SAFETY: no class GUID and no window; the call only allocates a set.
    let set = unsafe { SetupDiCreateDeviceInfoList(None, None) }
        .map_err(|e| api_err("SetupDiCreateDeviceInfoList", &e))?;
    let mut device = OneDevice {
        set,
        data: SP_DEVINFO_DATA {
            cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        },
    };
    let id = HSTRING::from(instance_id);
    // SAFETY: the set is valid, `id` is a NUL-terminated wide string that
    // lives through the call, and `data` is a correctly sized, writable
    // SP_DEVINFO_DATA. Opening adds the one instance to this set; it reads
    // the device's information and changes nothing.
    let opened =
        unsafe { SetupDiOpenDeviceInfoW(device.set, &id, None, 0, Some(&mut device.data)) };
    if opened.is_err() {
        return Err(DeviceError::NotFound(format!(
            "{instance_id} (no device on this machine has this instance id)"
        )));
    }

    let class = device.data.ClassGuid;
    if class != DISPLAY_CLASS_GUID {
        return Err(DeviceError::Refused(format!(
            "The device {instance_id} is not restarted: its setup class is {}, not the \
             display class {}.",
            guid_text(&class),
            guid_text(&DISPLAY_CLASS_GUID)
        )));
    }
    if !display_adapter_present(instance_id)? {
        return Err(DeviceError::NotFound(format!(
            "{instance_id} (the display adapter is not present now)"
        )));
    }
    Ok(device)
}

/// Whether a present device of the display class has this instance id.
fn display_adapter_present(instance_id: &str) -> Result<bool, DeviceError> {
    let present = DevInfoSet::present_display_adapters()?;
    let mut index = 0;
    while let Some(dev) = present.device(index) {
        index += 1;
        if present.instance_id(&dev)?.eq_ignore_ascii_case(instance_id) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A GUID in the registry's form, `{4d36e968-e325-11ce-bfc1-08002be10318}`.
fn guid_text(guid: &GUID) -> String {
    let d4 = guid.data4;
    format!(
        "{{{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}}}",
        guid.data1, guid.data2, guid.data3, d4[0], d4[1], d4[2], d4[3], d4[4], d4[5], d4[6], d4[7]
    )
}

/// The class install parameters of the restart: a property change of one
/// device instance, in the current hardware profile.
fn property_change_params() -> SP_PROPCHANGE_PARAMS {
    SP_PROPCHANGE_PARAMS {
        ClassInstallHeader: SP_CLASSINSTALL_HEADER {
            cbSize: std::mem::size_of::<SP_CLASSINSTALL_HEADER>() as u32,
            InstallFunction: DIF_PROPERTYCHANGE,
        },
        StateChange: DICS_PROPCHANGE,
        // Only this device in this hardware profile; 0 is the current one.
        Scope: DICS_FLAG_CONFIGSPECIFIC,
        HwProfile: 0,
    }
}

/// What the device's install parameters say after the property change.
fn outcome_from_flags(flags: SETUP_DI_DEVICE_INSTALL_FLAGS) -> RestartOutcome {
    if flags.0 & (DI_NEEDREBOOT.0 | DI_NEEDRESTART.0) != 0 {
        RestartOutcome::WindowsRestartNeeded
    } else {
        RestartOutcome::Restarted
    }
}

/// **Asks Windows to restart the one device in `device`.** Returns as soon
/// as Windows has answered. Never compiled into a test build.
#[cfg(not(test))]
fn ask_windows(device: &OneDevice) -> Result<RestartOutcome, DeviceError> {
    let params = property_change_params();
    // SAFETY: the set and the device data are valid and belong together;
    // the header pointer is the first field of `params`, which lives
    // through the call, and the size passed is that of the whole structure.
    unsafe {
        SetupDiSetClassInstallParamsW(
            device.set,
            Some(&device.data),
            Some(&params.ClassInstallHeader),
            std::mem::size_of::<SP_PROPCHANGE_PARAMS>() as u32,
        )
    }
    .map_err(|e| api_err("SetupDiSetClassInstallParamsW", &e))?;

    // SAFETY: the set holds the one device `device.data` names, and the
    // class install parameters set above are those of DIF_PROPERTYCHANGE.
    unsafe { SetupDiCallClassInstaller(DIF_PROPERTYCHANGE, device.set, Some(&device.data)) }
        .map_err(|e| class_installer_failed(e.code().0 as u32))?;

    read_outcome(device)
}

/// What an error from `SetupDiCallClassInstaller` itself is: the restart
/// was asked for, and Windows may have stopped the device before the call
/// failed (its documentation does not say that it cannot), so it is
/// [`DeviceError::Failed`], "may have restarted", exactly as an answer
/// that could not be read. Only a failure before that call (opening the
/// device, setting the parameters) means that nothing was asked. Pure;
/// public so that the service's tests feed its seam the very error.
pub fn class_installer_failed(code: u32) -> DeviceError {
    DeviceError::Failed(format!(
        "Windows was asked to restart the display adapter, and the call failed \
         (SetupDiCallClassInstaller failed with code {code:#010x}); the device may have been \
         stopped before it failed, so the adapter may be restarting."
    ))
}

/// The test build's stand-in: no test ever reaches the class installer.
#[cfg(test)]
fn ask_windows(_device: &OneDevice) -> Result<RestartOutcome, DeviceError> {
    Err(DeviceError::Refused("a test build never restarts a device".to_owned()))
}

/// Reads the device's install parameters and maps their flags.
#[cfg(not(test))]
fn read_outcome(device: &OneDevice) -> Result<RestartOutcome, DeviceError> {
    let mut install = SP_DEVINSTALL_PARAMS_W {
        cbSize: std::mem::size_of::<SP_DEVINSTALL_PARAMS_W>() as u32,
        ..Default::default()
    };
    // SAFETY: the set and the device data are valid and belong together;
    // `install` is a correctly sized, writable SP_DEVINSTALL_PARAMS_W.
    unsafe { SetupDiGetDeviceInstallParamsW(device.set, Some(&device.data), &mut install) }.map_err(
        |e| {
            DeviceError::Failed(format!(
                "Windows was asked to restart the display adapter, but whether it needs a \
                 restart of the computer to finish could not be read \
                 (SetupDiGetDeviceInstallParamsW failed with code {:#010x}).",
                e.code().0 as u32
            ))
        },
    )?;
    Ok(outcome_from_flags(install.Flags))
}
