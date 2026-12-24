//! Windows' record of an adapter's device: where its bus address and its
//! driver's version are, which DXGI does not give.

use gt_platform::devices::DisplayAdapter;

use crate::dxgi::AdapterInfo;
use crate::kmt::adapter_place;

/// The device of the adapter `info` among those `present`.
pub fn device_of(info: &AdapterInfo, present: &[DisplayAdapter]) -> Option<DisplayAdapter> {
    record_of(info, present, || adapter_place(info.luid).ok())
}

/// The record with the adapter's PCI ids, and with several GPUs of one model
/// the one at the bus address `place` gives. Pure but for `place`.
fn record_of(
    info: &AdapterInfo,
    present: &[DisplayAdapter],
    place: impl FnOnce() -> Option<(u32, u32, u32)>,
) -> Option<DisplayAdapter> {
    let same_model = |device: &&DisplayAdapter| {
        device.pci.is_some_and(|pci| (pci.vendor_id, pci.device_id) == (info.vendor_id, info.device_id))
    };
    let models: Vec<&DisplayAdapter> = present.iter().filter(same_model).collect();
    match models[..] {
        [] => return None,
        [only] => return Some(only.clone()),
        _ => {}
    }
    let place = place()?;
    let at = |device: &&&DisplayAdapter| {
        device.bus.is_some_and(|bus| {
            (u32::from(bus.bus), u32::from(bus.device), u32::from(bus.function)) == place
        })
    };
    let mut there = models.iter().filter(at);
    let found = there.next()?;
    there.next().is_none().then(|| (*found).clone())
}

#[cfg(test)]
mod tests {
    use gt_core::{BusLocation, PciIds};

    use super::*;
    use crate::dxgi::Luid;

    fn info() -> AdapterInfo {
        AdapterInfo {
            description: "Test Graphics".into(),
            vendor_id: 0x1002,
            device_id: 0x1234,
            subsystem_vendor_id: 1,
            subsystem_device_id: 2,
            revision: 4,
            luid: Luid { high: 0x7FFF_FFFF, low: 0xFFFF_FFFE },
            dedicated_video_memory_bytes: 0,
        }
    }

    fn device(bus: u8) -> DisplayAdapter {
        let pci = PciIds {
            vendor_id: 0x1002,
            device_id: 0x1234,
            subsystem_vendor_id: None,
            subsystem_device_id: None,
            revision_id: None,
        };
        DisplayAdapter {
            instance_id: format!("PCI\\TEST\\{bus}"),
            pci: Some(pci),
            bus: Some(BusLocation { domain: 0, bus, device: 0, function: 0 }),
            description: None,
            driver_version: None,
            driver_date: None,
        }
    }

    #[test]
    fn of_two_gpus_of_one_model_the_bus_address_tells_which() {
        let found = |place: Option<(u32, u32, u32)>, present: &[DisplayAdapter]| {
            record_of(&info(), present, || place).and_then(|device| device.bus).map(|bus| bus.bus)
        };
        let both = [device(2), device(3)];
        assert_eq!(found(Some((3, 0, 0)), &both), Some(3));
        assert_eq!(found(Some((3, 1, 0)), &both), None);
        assert_eq!(found(None, &both), None);
        assert_eq!(found(Some((3, 0, 0)), &[device(3), device(3)]), None);
        assert_eq!(found(Some((3, 0, 0)), &[]), None);
        let mut other = device(3);
        other.pci = None;
        assert_eq!(found(Some((3, 0, 0)), &[other]), None);
        // The only one of its model is not asked for its address.
        let asked = record_of(&info(), &[device(2)], || panic!("it was asked"));
        assert_eq!(asked, Some(device(2)));
        // An adapter no machine has gives no address.
        assert_eq!(device_of(&info(), &both), None);
    }

    /// Only for adapters that drive a display: the question opens the
    /// adapter, which may wake one that Windows has switched off.
    #[test]
    fn windows_two_ways_to_the_bus_address_agree_on_this_machine() {
        let adapters = crate::enumerate_adapters_with_outputs(&|_| true).unwrap_or_default();
        let present = gt_platform::devices::enumerate_display_adapters().unwrap_or_default();
        for (info, outputs) in adapters {
            if !matches!(outputs, Some(1..)) {
                continue;
            }
            let Some(bus) = record_of(&info, &present, || None).and_then(|device| device.bus) else {
                continue;
            };
            let place = (u32::from(bus.bus), u32::from(bus.device), u32::from(bus.function));
            assert_eq!(adapter_place(info.luid).unwrap(), place);
        }
    }
}
