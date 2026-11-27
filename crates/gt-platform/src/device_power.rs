//! Whether a device is switched on, as Windows' configuration manager keeps
//! it ("The idle GPU" in `docs/ARCHITECTURE.md`). Read-only.
//!
//! The device property "power data" (`DEVPKEY_Device_PowerData`) holds a
//! `CM_POWER_DATA`, whose `PD_MostRecentPowerState` is the device power
//! state the device was last put in (D0 is working, D1 to D3 are lower
//! states). Reading it asks the configuration manager for what it has on
//! record, not the device or its driver, so it cannot wake a GPU that
//! Windows has switched off.
//!
//! References (Microsoft Learn): `CM_Locate_DevNodeW`,
//! `CM_Get_DevNode_PropertyW`, `DEVPKEY_Device_PowerData` ("the power data
//! of a device instance", type `DEVPROP_TYPE_BINARY`, a `CM_POWER_DATA`),
//! `CM_POWER_DATA` and `DEVICE_POWER_STATE` (`PowerDeviceUnspecified` = 0,
//! `PowerDeviceD0` = 1 to `PowerDeviceD3` = 4).

use windows::core::HSTRING;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_PropertyW, CM_Locate_DevNodeW, CM_LOCATE_DEVNODE_NORMAL, CR_SUCCESS,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_PowerData, DEVPROPTYPE, DEVPROP_TYPE_BINARY,
};

/// `PowerDeviceD0`: the device is working.
const POWER_DEVICE_D0: u32 = 1;
/// `PowerDeviceD3`: the deepest device power state.
const POWER_DEVICE_D3: u32 = 4;
/// Bytes of `CM_POWER_DATA` up to and including `PD_MostRecentPowerState`:
/// `PD_Size` (a `ULONG`) and the state itself (an enum of 32 bits).
const UP_TO_STATE: usize = 8;
/// The whole `CM_POWER_DATA`: six `ULONG`s and enums before the mapping,
/// seven entries of `PD_PowerStateMapping` (`POWER_SYSTEM_MAXIMUM`) and
/// `PD_DeepestSystemWake`, 4 bytes each.
const POWER_DATA_BYTES: usize = 4 * (6 + 7 + 1);

/// Whether the device is on, from the bytes of its "power data" property.
/// `Some(true)` for D0, `Some(false)` for D1 to D3, `None` for a buffer too
/// short to hold the state, one whose own size field says it does not hold
/// it, and a state that says nothing (unspecified, or a value outside D0 to
/// D3). Pure.
pub fn decode_power_data(bytes: &[u8]) -> Option<bool> {
    let word = |at: usize| -> Option<u32> {
        Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    let size = usize::try_from(word(0)?).ok()?;
    if size < UP_TO_STATE {
        return None;
    }
    match word(4)? {
        POWER_DEVICE_D0 => Some(true),
        state if (POWER_DEVICE_D0 + 1..=POWER_DEVICE_D3).contains(&state) => Some(false),
        _ => None,
    }
}

/// The raw "power data" property of the device instance `instance_id`;
/// `None` when the device is not known to Windows or the property cannot
/// be read as binary data. Read-only.
fn power_data(instance_id: &str) -> Option<Vec<u8>> {
    if instance_id.is_empty() {
        // An empty id names the root of the device tree.
        return None;
    }
    let id = HSTRING::from(instance_id);
    let mut devinst = 0u32;
    // SAFETY: `devinst` is a writable u32 and `id` a NUL-terminated wide
    // string; both outlive the call, which only looks the instance up.
    let found = unsafe { CM_Locate_DevNodeW(&mut devinst, &id, CM_LOCATE_DEVNODE_NORMAL) };
    if found != CR_SUCCESS {
        return None;
    }
    let mut buf = [0u8; POWER_DATA_BYTES * 2];
    let mut size = buf.len() as u32;
    let mut kind = DEVPROPTYPE(0);
    // SAFETY: the key is a static DEVPROPKEY, `kind` and `size` are writable
    // and `buf` holds `size` writable bytes; all outlive the call, which
    // copies the property into `buf` and changes nothing.
    let read = unsafe {
        CM_Get_DevNode_PropertyW(
            devinst,
            &DEVPKEY_Device_PowerData,
            &mut kind,
            Some(buf.as_mut_ptr()),
            &mut size,
            0,
        )
    };
    if read != CR_SUCCESS || kind != DEVPROP_TYPE_BINARY {
        return None;
    }
    let len = usize::try_from(size).ok()?.min(buf.len());
    Some(buf[..len].to_vec())
}

/// Whether Windows has the device instance `instance_id` switched on, by
/// its most recent device power state ([`decode_power_data`]). `None` where
/// that cannot be read or says nothing. Asks the configuration manager
/// only, never the device or a vendor library. Read-only.
pub fn device_is_on(instance_id: &str) -> Option<bool> {
    decode_power_data(&power_data(instance_id)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up `CM_POWER_DATA` whose most recent state is `state`.
    fn data(state: u32) -> Vec<u8> {
        let mut bytes = vec![0u8; POWER_DATA_BYTES];
        bytes[..4].copy_from_slice(&(POWER_DATA_BYTES as u32).to_le_bytes());
        bytes[4..8].copy_from_slice(&state.to_le_bytes());
        // Capabilities and latencies, which say nothing of the state.
        bytes[8..12].copy_from_slice(&0x0000_00ffu32.to_le_bytes());
        bytes
    }

    #[test]
    fn d0_is_on_and_d1_to_d3_are_off() {
        assert_eq!(decode_power_data(&data(1)), Some(true));
        assert_eq!(decode_power_data(&data(2)), Some(false));
        assert_eq!(decode_power_data(&data(3)), Some(false));
        assert_eq!(decode_power_data(&data(4)), Some(false));
        assert_eq!(POWER_DATA_BYTES, 56);
    }

    #[test]
    fn a_state_that_says_nothing_is_not_known() {
        // PowerDeviceUnspecified, PowerDeviceMaximum, and nonsense.
        for state in [0, 5, 0xffff_ffff] {
            assert_eq!(decode_power_data(&data(state)), None, "{state}");
        }
    }

    #[test]
    fn a_buffer_that_does_not_hold_the_state_is_not_known() {
        assert_eq!(decode_power_data(&[]), None);
        assert_eq!(decode_power_data(&data(1)[..7]), None);
        // Its own size says the state is not there.
        let mut short = data(1);
        short[..4].copy_from_slice(&4u32.to_le_bytes());
        assert_eq!(decode_power_data(&short), None);
        // Only the size and the state: enough.
        let mut two = data(1)[..8].to_vec();
        two[..4].copy_from_slice(&8u32.to_le_bytes());
        assert_eq!(decode_power_data(&two), Some(true));
    }

    #[test]
    fn an_unknown_device_is_not_known() {
        assert_eq!(device_is_on(""), None);
        assert_eq!(device_is_on(r"PCI\VEN_FFFF&DEV_FFFF\GPUTUNER-NO-SUCH-DEVICE"), None);
    }

    /// Reads this machine's own display adapters' power state: a read of
    /// the configuration manager's record, which asks nothing of a device.
    #[test]
    fn this_machines_display_adapters_power_state_can_be_read() {
        for adapter in crate::devices::enumerate_display_adapters().unwrap() {
            let on = device_is_on(&adapter.instance_id);
            println!("{}: {on:?}", adapter.instance_id);
        }
    }
}
