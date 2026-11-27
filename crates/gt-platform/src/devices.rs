//! Enumeration of present display adapters (and of the monitors attached
//! to them) through SetupAPI, and a device node's status and problem
//! number from the configuration manager ([`device_status`]). Read-only; a
//! driver key is opened for writing only by [`crate::adapter_registry`]
//! (found through SetupAPI) and [`crate::class_key`] (found under the
//! display class key).

use gt_core::{BusLocation, PciIds};
use windows::core::GUID;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_Status, CM_Get_Device_IDW, CM_Get_Parent, CM_Locate_DevNodeW,
    CM_DEVNODE_STATUS_FLAGS, CM_LOCATE_DEVNODE_NORMAL, CM_PROB, CR_SUCCESS,
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
    SetupDiGetDeviceInstanceIdW, SetupDiGetDeviceRegistryPropertyW, SetupDiOpenDevRegKey,
    DICS_FLAG_GLOBAL, DIGCF_PRESENT, DIREG_DRV, HDEVINFO, SETUP_DI_REGISTRY_PROPERTY,
    SPDRP_ADDRESS, SPDRP_BUSNUMBER, SPDRP_DEVICEDESC, SP_DEVINFO_DATA,
};
use windows::Win32::System::Registry::{HKEY, KEY_QUERY_VALUE};

use crate::adapter_registry::{read_string_value, KeyGuard};

/// Device setup class GUID of display adapters,
/// `{4d36e968-e325-11ce-bfc1-08002be10318}`.
pub const DISPLAY_CLASS_GUID: GUID = GUID::from_u128(0x4d36e968_e325_11ce_bfc1_08002be10318);

/// Failure of a Windows device or registry call.
#[derive(Debug, thiserror::Error)]
pub enum DeviceError {
    /// A Windows API call failed.
    #[error("{call} failed with code {code:#010x}")]
    Api {
        /// Name of the failing function.
        call: &'static str,
        /// HRESULT or Win32 error code.
        code: u32,
    },
    /// No present display adapter has this instance id. The text is the id,
    /// with the reason where there is one.
    #[error("display adapter not found: {0}")]
    NotFound(String),
    /// A registry write was refused before any key was opened, or a restart
    /// of a display adapter before Windows was asked anything. The text is
    /// the whole sentence.
    #[error("{0}")]
    Refused(String),
    /// A registry change of more than one step failed part way (the Safe
    /// Mode registration), or a restart of a display adapter whose answer
    /// could not be read. The text is the whole sentence, with what was
    /// undone and what was left.
    #[error("{0}")]
    Failed(String),
}

pub(crate) fn api_err(call: &'static str, e: &windows::core::Error) -> DeviceError {
    DeviceError::Api { call, code: e.code().0 as u32 }
}

/// One present display adapter as SetupAPI describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayAdapter {
    /// Device instance id, e.g. `PCI\VEN_10DE&DEV_2860&SUBSYS_...&REV_A1\4&...`.
    pub instance_id: String,
    /// Ids parsed from the instance id; `None` for non-PCI adapters.
    pub pci: Option<PciIds>,
    /// PCI bus location, when the bus driver reports one.
    pub bus: Option<BusLocation>,
    /// Device description shown by Device Manager.
    pub description: Option<String>,
    /// `DriverVersion` from the driver key, e.g. `32.0.15.6094`.
    pub driver_version: Option<String>,
    /// `DriverDate` from the driver key, as stored (`M-D-YYYY`).
    pub driver_date: Option<String>,
}

/// Parses the vendor, device, subsystem and revision ids out of a PCI device
/// instance id. Returns `None` unless the id is on the `PCI` enumerator and
/// carries valid `VEN_` and `DEV_` fields.
pub fn parse_pci_instance_id(instance_id: &str) -> Option<PciIds> {
    let mut parts = instance_id.split(char::from(0x5Cu8));
    if !parts.next()?.eq_ignore_ascii_case("PCI") {
        return None;
    }
    let (mut ven, mut dev, mut subsys, mut rev) = (None, None, None, None);
    for field in parts.next()?.split('&') {
        let Some((key, value)) = field.split_once('_') else { continue };
        match key.to_ascii_uppercase().as_str() {
            "VEN" if value.len() == 4 => ven = u16::from_str_radix(value, 16).ok(),
            "DEV" if value.len() == 4 => dev = u16::from_str_radix(value, 16).ok(),
            "SUBSYS" if value.len() == 8 => subsys = u32::from_str_radix(value, 16).ok(),
            "REV" if value.len() == 2 => rev = u8::from_str_radix(value, 16).ok(),
            _ => {}
        }
    }
    Some(PciIds {
        vendor_id: ven?,
        device_id: dev?,
        // SUBSYS is ssssvvvv: subsystem id in the high word, its vendor in the low.
        subsystem_vendor_id: subsys.map(|s| (s & 0xFFFF) as u16),
        subsystem_device_id: subsys.map(|s| (s >> 16) as u16),
        revision_id: rev,
    })
}

/// Builds a bus location from the `SPDRP_BUSNUMBER` and `SPDRP_ADDRESS`
/// property values. For PCI the address is `device << 16 | function`; a bus
/// number above 255 carries the segment in its upper bits.
pub fn bus_location(bus_number: u32, address: u32) -> BusLocation {
    BusLocation {
        domain: bus_number >> 8,
        bus: (bus_number & 0xFF) as u8,
        device: ((address >> 16) & 0xFF) as u8,
        function: (address & 0xFF) as u8,
    }
}

/// Decodes a UTF-16 buffer up to its first NUL.
pub(crate) fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Owned SetupAPI device information set holding the present display adapters.
pub(crate) struct DevInfoSet(HDEVINFO);

impl Drop for DevInfoSet {
    fn drop(&mut self) {
        // SAFETY: the handle came from SetupDiGetClassDevsW and is destroyed once.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

impl DevInfoSet {
    pub(crate) fn present_display_adapters() -> Result<Self, DeviceError> {
        Self::present_of_class(&DISPLAY_CLASS_GUID)
    }

    fn present_of_class(class: &GUID) -> Result<Self, DeviceError> {
        // SAFETY: the GUID pointer is valid for the call; no window, no enumerator.
        let set = unsafe { SetupDiGetClassDevsW(Some(class), None, None, DIGCF_PRESENT) };
        set.map(Self).map_err(|e| api_err("SetupDiGetClassDevsW", &e))
    }

    /// Returns the device at `index`, or `None` past the end of the set.
    pub(crate) fn device(&self, index: u32) -> Option<SP_DEVINFO_DATA> {
        let mut data = SP_DEVINFO_DATA {
            cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: `data` is a correctly sized, writable SP_DEVINFO_DATA.
        unsafe { SetupDiEnumDeviceInfo(self.0, index, &mut data) }.ok().map(|()| data)
    }

    pub(crate) fn instance_id(&self, dev: &SP_DEVINFO_DATA) -> Result<String, DeviceError> {
        let mut buf = [0u16; 512];
        // SAFETY: `dev` belongs to this set; the buffer length is passed by the slice.
        unsafe { SetupDiGetDeviceInstanceIdW(self.0, dev, Some(&mut buf), None) }
            .map_err(|e| api_err("SetupDiGetDeviceInstanceIdW", &e))?;
        Ok(wide_to_string(&buf))
    }

    /// Raw bytes of a device registry property; `None` when it is absent.
    fn property(&self, dev: &SP_DEVINFO_DATA, prop: SETUP_DI_REGISTRY_PROPERTY) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; 1024];
        let mut needed = 0u32;
        // SAFETY: `dev` belongs to this set; buffer and size pointer are valid.
        unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                self.0, dev, prop, None, Some(&mut buf), Some(&mut needed),
            )
        }
        .ok()?;
        buf.truncate(needed as usize);
        Some(buf)
    }

    fn property_u32(&self, dev: &SP_DEVINFO_DATA, prop: SETUP_DI_REGISTRY_PROPERTY) -> Option<u32> {
        let bytes = self.property(dev, prop)?;
        Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?))
    }

    fn property_string(
        &self,
        dev: &SP_DEVINFO_DATA,
        prop: SETUP_DI_REGISTRY_PROPERTY,
    ) -> Option<String> {
        let bytes = self.property(dev, prop)?;
        let wide: Vec<u16> =
            bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        Some(wide_to_string(&wide)).filter(|s| !s.is_empty())
    }

    /// Opens the device's driver (software) key with the given access. It
    /// opens an existing key and never creates one. Every caller passes
    /// `KEY_QUERY_VALUE`, except the two override writes in
    /// [`crate::adapter_registry`], which pass `KEY_SET_VALUE`.
    pub(crate) fn open_driver_key(
        &self,
        dev: &SP_DEVINFO_DATA,
        access: u32,
    ) -> Result<KeyGuard, DeviceError> {
        // SAFETY: `dev` belongs to this set and the call takes plain values;
        // `SetupDiOpenDevRegKey` opens the key and never creates it.
        let key: Result<HKEY, _> =
            unsafe { SetupDiOpenDevRegKey(self.0, dev, DICS_FLAG_GLOBAL.0, 0, DIREG_DRV, access) };
        key.map(KeyGuard).map_err(|e| api_err("SetupDiOpenDevRegKey", &e))
    }
}

/// Device setup class GUID of monitors,
/// `{4d36e96e-e325-11ce-bfc1-08002be10318}`.
pub const MONITOR_CLASS_GUID: GUID = GUID::from_u128(0x4d36e96e_e325_11ce_bfc1_08002be10318);

/// The device instance id of the parent of every monitor present: the
/// display adapter it is attached to, one entry per monitor. From the
/// configuration manager's device tree alone, which works in session 0
/// (where DXGI enumerates no outputs) and asks nothing of a device or a
/// driver. A monitor whose parent cannot be told is left out. Read-only.
pub fn monitor_parents() -> Result<Vec<String>, DeviceError> {
    let set = DevInfoSet::present_of_class(&MONITOR_CLASS_GUID)?;
    let mut parents = Vec::new();
    let mut index = 0;
    while let Some(dev) = set.device(index) {
        index += 1;
        let mut parent = 0u32;
        // SAFETY: `parent` is a writable u32 and `dev.DevInst` a device
        // instance handle of this set; the call only reads the device tree.
        if unsafe { CM_Get_Parent(&mut parent, dev.DevInst, 0) } != CR_SUCCESS {
            continue;
        }
        let mut buf = [0u16; 512];
        // SAFETY: `parent` was just returned by CM_Get_Parent and the
        // buffer's length is passed with the slice.
        if unsafe { CM_Get_Device_IDW(parent, &mut buf, 0) } == CR_SUCCESS {
            let id = wide_to_string(&buf);
            if !id.is_empty() {
                parents.push(id);
            }
        }
    }
    Ok(parents)
}

/// What Windows' configuration manager says of a device node's state:
/// whether Device Manager would show it with a problem (the yellow mark).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceStatus {
    /// The device node has no problem.
    NoProblem,
    /// The device node has a problem, with its problem number (`CM_PROB_*`,
    /// the "Code N" Device Manager shows).
    Problem(u32),
    /// The status could not be read, with why. This is **not** a problem:
    /// nothing is known.
    Unread(String),
}

/// `DN_HAS_PROBLEM` (`cfg.h`): the device node has a problem, and the
/// problem number is set.
const DN_HAS_PROBLEM: u32 = 0x0000_0400;

/// The status of a device node from what `CM_Get_DevNode_Status` returned:
/// its `DN_*` flags and its problem number, which is used only when
/// `DN_HAS_PROBLEM` is among the flags (Microsoft: "Used only if
/// DN_HAS_PROBLEM is set in pulStatus"). Nothing else is looked at: a
/// device's power state is not part of these flags, and a device that
/// Windows has merely switched to a low power state (D1 to D3, the idle
/// GPU of a hybrid laptop) is not a device with a problem. Pure.
pub fn decode_devnode_status(status: u32, problem: u32) -> DeviceStatus {
    if status & DN_HAS_PROBLEM != 0 {
        DeviceStatus::Problem(problem)
    } else {
        DeviceStatus::NoProblem
    }
}

/// The name of a device problem number as `cfg.h` defines it, for a log
/// line; `None` for a number this build does not name. From Microsoft's
/// "Device Manager Error Messages".
pub fn problem_name(code: u32) -> Option<&'static str> {
    Some(match code {
        1 => "CM_PROB_NOT_CONFIGURED",
        3 => "CM_PROB_OUT_OF_MEMORY",
        9 => "CM_PROB_INVALID_DATA",
        10 => "CM_PROB_FAILED_START",
        12 => "CM_PROB_NORMAL_CONFLICT",
        14 => "CM_PROB_NEED_RESTART",
        16 => "CM_PROB_PARTIAL_LOG_CONF",
        18 => "CM_PROB_REINSTALL",
        19 => "CM_PROB_REGISTRY",
        21 => "CM_PROB_WILL_BE_REMOVED",
        22 => "CM_PROB_DISABLED",
        24 => "CM_PROB_DEVICE_NOT_THERE",
        28 => "CM_PROB_FAILED_INSTALL",
        29 => "CM_PROB_HARDWARE_DISABLED",
        31 => "CM_PROB_FAILED_ADD",
        32 => "CM_PROB_DISABLED_SERVICE",
        33 => "CM_PROB_TRANSLATION_FAILED",
        34 => "CM_PROB_NO_SOFTCONFIG",
        35 => "CM_PROB_BIOS_TABLE",
        36 => "CM_PROB_IRQ_TRANSLATION_FAILED",
        37 => "CM_PROB_FAILED_DRIVER_ENTRY",
        38 => "CM_PROB_DRIVER_FAILED_PRIOR_UNLOAD",
        39 => "CM_PROB_DRIVER_FAILED_LOAD",
        40 => "CM_PROB_DRIVER_SERVICE_KEY_INVALID",
        41 => "CM_PROB_LEGACY_SERVICE_NO_DEVICES",
        42 => "CM_PROB_DUPLICATE_DEVICE",
        43 => "CM_PROB_FAILED_POST_START",
        44 => "CM_PROB_HALTED",
        45 => "CM_PROB_PHANTOM",
        46 => "CM_PROB_SYSTEM_SHUTDOWN",
        47 => "CM_PROB_HELD_FOR_EJECT",
        48 => "CM_PROB_DRIVER_BLOCKED",
        49 => "CM_PROB_REGISTRY_TOO_LARGE",
        50 => "CM_PROB_SETPROPERTIES_FAILED",
        51 => "CM_PROB_WAITING_ON_DEPENDENCY",
        52 => "CM_PROB_UNSIGNED_DRIVER",
        53 => "CM_PROB_USED_BY_DEBUGGER",
        54 => "CM_PROB_DEVICE_RESET",
        55 => "CM_PROB_CONSOLE_LOCKED",
        56 => "CM_PROB_NEED_CLASS_CONFIG",
        57 => "CM_PROB_GUEST_ASSIGNMENT_FAILED",
        _ => return None,
    })
}

/// The status of the present device instance `instance_id`, as Windows'
/// configuration manager keeps it: `CM_Locate_DevNodeW` (normal: present
/// devices only) and `CM_Get_DevNode_Status`. Both read the device tree's
/// record and ask nothing of the device or its driver, so the call cannot
/// wake a GPU that Windows has switched off. A device that is not present,
/// an empty id (which would name the root of the tree) and a call that
/// fails are [`DeviceStatus::Unread`]. Read-only.
///
/// References (Microsoft Learn): `CM_Get_DevNode_Status` (cfgmgr32.h),
/// "Retrieving the Status and Problem Code for a Device Instance", "Device
/// Manager Error Messages", `CM_Locate_DevNodeW`.
pub fn device_status(instance_id: &str) -> DeviceStatus {
    if instance_id.is_empty() {
        return DeviceStatus::Unread("no device instance id was given".to_owned());
    }
    let id = windows::core::HSTRING::from(instance_id);
    let mut devinst = 0u32;
    // SAFETY: `devinst` is a writable u32 and `id` a NUL-terminated wide
    // string; both outlive the call, which only looks the instance up.
    let found = unsafe { CM_Locate_DevNodeW(&mut devinst, &id, CM_LOCATE_DEVNODE_NORMAL) };
    if found != CR_SUCCESS {
        return DeviceStatus::Unread(format!(
            "CM_Locate_DevNodeW answered {:#x} for {instance_id}",
            found.0
        ));
    }
    let (mut status, mut problem) = (CM_DEVNODE_STATUS_FLAGS(0), CM_PROB(0));
    // SAFETY: both out-pointers are writable values that outlive the call,
    // `devinst` was just returned for the local machine, and the flags must
    // be zero. The call copies the node's status and changes nothing.
    let read = unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, devinst, 0) };
    if read != CR_SUCCESS {
        return DeviceStatus::Unread(format!(
            "CM_Get_DevNode_Status answered {:#x} for {instance_id}",
            read.0
        ));
    }
    decode_devnode_status(status.0, problem.0)
}

/// Lists the display adapters currently present on the machine.
pub fn enumerate_display_adapters() -> Result<Vec<DisplayAdapter>, DeviceError> {
    let set = DevInfoSet::present_display_adapters()?;
    let mut adapters = Vec::new();
    let mut index = 0;
    while let Some(dev) = set.device(index) {
        index += 1;
        let instance_id = set.instance_id(&dev)?;
        let bus = match (
            set.property_u32(&dev, SPDRP_BUSNUMBER),
            set.property_u32(&dev, SPDRP_ADDRESS),
        ) {
            (Some(bus), Some(address)) => Some(bus_location(bus, address)),
            _ => None,
        };
        // A missing driver key (no driver installed) is not an error.
        let key = set.open_driver_key(&dev, KEY_QUERY_VALUE.0).ok();
        let read = |name| key.as_ref().and_then(|k| read_string_value(k, name));
        adapters.push(DisplayAdapter {
            pci: parse_pci_instance_id(&instance_id),
            bus,
            description: set.property_string(&dev, SPDRP_DEVICEDESC),
            driver_version: read(windows::core::w!("DriverVersion")),
            driver_date: read(windows::core::w!("DriverDate")),
            instance_id,
        });
    }
    Ok(adapters)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_full_pci_instance_id() {
        let ids =
            parse_pci_instance_id(r"PCI\VEN_10DE&DEV_2860&SUBSYS_13CD1043&REV_A1\4&1c3d25b&0&0008")
                .unwrap();
        assert_eq!(ids.vendor_id, 0x10DE);
        assert_eq!(ids.device_id, 0x2860);
        assert_eq!(ids.subsystem_vendor_id, Some(0x1043));
        assert_eq!(ids.subsystem_device_id, Some(0x13CD));
        assert_eq!(ids.revision_id, Some(0xA1));
    }

    #[test]
    fn parses_lowercase_and_missing_optional_fields() {
        let ids = parse_pci_instance_id(r"pci\ven_8086&dev_a7a0\3&11583659&0&10").unwrap();
        assert_eq!((ids.vendor_id, ids.device_id), (0x8086, 0xA7A0));
        assert_eq!(ids.subsystem_vendor_id, None);
        assert_eq!(ids.subsystem_device_id, None);
        assert_eq!(ids.revision_id, None);
    }

    #[test]
    fn rejects_non_pci_and_malformed_ids() {
        assert_eq!(parse_pci_instance_id(r"ROOT\BASICDISPLAY\0000"), None);
        assert_eq!(parse_pci_instance_id(r"USB\VID_17E9&PID_6006\1234"), None);
        assert_eq!(parse_pci_instance_id(r"PCI\VEN_10DE"), None);
        assert_eq!(parse_pci_instance_id(r"PCI\VEN_ZZZZ&DEV_2860\1"), None);
        assert_eq!(parse_pci_instance_id(r"PCI\VEN_10D&DEV_2860\1"), None);
        assert_eq!(parse_pci_instance_id("PCI"), None);
        assert_eq!(parse_pci_instance_id(""), None);
    }

    #[test]
    fn builds_bus_location() {
        let loc = bus_location(1, 0);
        assert_eq!((loc.domain, loc.bus, loc.device, loc.function), (0, 1, 0, 0));
        let loc = bus_location(0x0102, 0x0002_0001);
        assert_eq!((loc.domain, loc.bus, loc.device, loc.function), (1, 2, 2, 1));
    }

    #[test]
    fn wide_string_stops_at_nul() {
        assert_eq!(wide_to_string(&[0x41, 0x42, 0, 0x43]), "AB");
        assert_eq!(wide_to_string(&[0x41]), "A");
    }

    /// Lists this machine's own monitors' adapters: a read of the device
    /// tree.
    #[test]
    fn monitors_name_a_parent() {
        for parent in monitor_parents().unwrap() {
            println!("a monitor on {parent}");
            assert!(!parent.is_empty());
        }
    }

    /// `DN_DRIVER_LOADED` and `DN_STARTED` (`cfg.h`).
    const LOADED_AND_STARTED: u32 = 0x0000_0002 | 0x0000_0008;

    #[test]
    fn only_the_problem_flag_makes_a_problem_and_its_number_is_kept() {
        // A working adapter: started, no problem; a problem number that is
        // left in the out-value without the flag means nothing.
        assert_eq!(decode_devnode_status(LOADED_AND_STARTED, 0), DeviceStatus::NoProblem);
        assert_eq!(decode_devnode_status(LOADED_AND_STARTED, 43), DeviceStatus::NoProblem);
        // A driver that failed to start (Code 10), one that Windows stopped
        // after it reported a failure (Code 43), a disabled device (22).
        for code in [10, 43, 22] {
            let status = DN_HAS_PROBLEM | 0x0000_0002;
            assert_eq!(decode_devnode_status(status, code), DeviceStatus::Problem(code));
        }
        assert_eq!(problem_name(43), Some("CM_PROB_FAILED_POST_START"));
        assert_eq!(problem_name(10), Some("CM_PROB_FAILED_START"));
        assert_eq!(problem_name(2), None);
    }

    /// A device that Windows has switched to a low power state: its power
    /// state is not in the flags, and a node with no problem flag is no
    /// problem whatever else its flags say (even with `DN_STARTED` clear,
    /// as while a device is being restarted).
    #[test]
    fn a_device_switched_off_to_save_power_is_no_problem() {
        assert_eq!(decode_devnode_status(LOADED_AND_STARTED, 0), DeviceStatus::NoProblem);
        assert_eq!(decode_devnode_status(0x0000_0002, 0), DeviceStatus::NoProblem);
        assert_eq!(decode_devnode_status(0, 0), DeviceStatus::NoProblem);
    }

    #[test]
    fn an_unknown_or_empty_instance_is_unread_not_a_problem() {
        assert!(matches!(device_status(""), DeviceStatus::Unread(_)));
        let none = device_status(r"PCI\VEN_FFFF&DEV_FFFF\GPUTUNER-NO-SUCH-DEVICE");
        assert!(matches!(none, DeviceStatus::Unread(_)), "{none:?}");
    }

    /// Reads the status of this machine's own display adapters: a read of
    /// the configuration manager's record, which changes nothing and asks
    /// nothing of a device.
    #[test]
    fn this_machines_display_adapters_status_can_be_read() {
        for adapter in enumerate_display_adapters().unwrap() {
            let status = device_status(&adapter.instance_id);
            println!("{}: {status:?}", adapter.instance_id);
            assert!(!matches!(status, DeviceStatus::Unread(_)), "a present adapter: {status:?}");
        }
    }

    #[test]
    fn enumeration_does_not_fail() {
        for a in enumerate_display_adapters().unwrap() {
            assert!(!a.instance_id.is_empty());
        }
    }
}
