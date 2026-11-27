//! What Windows says of each GPU's device, for the override's decisions at
//! start ("At start" in `docs/ARCHITECTURE.md`: "its device reports a
//! problem"): the seam [`gt_engine::ceiling::at_start::DeviceProblems`]
//! that the service gives every engine it starts ([`PlatformDevices`]).
//!
//! Which adapter a GPU is: the display adapter by the same matching as the
//! adapter's restart and the idle GPU ([`crate::adapters::adapter_of`]): by
//! its bus location, or by its PCI ids when exactly one present adapter has
//! them. A GPU that matches no single adapter has no known status.
//!
//! The status is the configuration manager's record of the device node
//! ([`gt_platform::devices::device_status`]): it asks nothing of the device
//! or a vendor library and changes nothing. A status that cannot be read is
//! no problem: the rule fires only on what is known. It is read only when
//! an engine decides about a journal whose values are meant to be in the
//! key, never in the sampler's passes.

use std::sync::Arc;

use gt_core::GpuIdentity;
use gt_engine::ceiling::at_start::DeviceProblems;
use gt_platform::devices::{DeviceStatus, DisplayAdapter};

use crate::adapters::adapter_of;

/// The display adapters present now.
type Present = dyn Fn() -> Result<Vec<DisplayAdapter>, String> + Send + Sync;
/// The status of one device instance.
type Status = dyn Fn(&str) -> DeviceStatus + Send + Sync;

/// The seam of the installed service, over two reads of Windows (the real
/// ones, or a test's).
pub struct PlatformDevices {
    present: Box<Present>,
    status: Box<Status>,
}

impl PlatformDevices {
    /// The seam over Windows itself: SetupAPI's present display adapters
    /// and the configuration manager's status of their device nodes. Only
    /// reads.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::with_reads(
            Box::new(|| {
                gt_platform::devices::enumerate_display_adapters()
                    .map_err(|error| error.to_string())
            }),
            Box::new(gt_platform::devices::device_status),
        ))
    }

    /// The seam over `present` and `status`.
    pub fn with_reads(present: Box<Present>, status: Box<Status>) -> Self {
        Self { present, status }
    }
}

impl DeviceProblems for PlatformDevices {
    fn problem_of(&self, gpu: &GpuIdentity) -> Option<u32> {
        let present = (self.present)().ok()?;
        let adapter = adapter_of(gpu, &present)?;
        match (self.status)(&adapter.instance_id) {
            DeviceStatus::Problem(code) => Some(code),
            DeviceStatus::NoProblem | DeviceStatus::Unread(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use gt_core::{BusLocation, DriverInfo, GpuId, GpuVendor, PciIds};

    use super::*;

    fn pci(device_id: u16) -> PciIds {
        PciIds {
            vendor_id: 0x10de,
            device_id,
            subsystem_vendor_id: Some(0x1d05),
            subsystem_device_id: Some(0x138f),
            revision_id: Some(0xa1),
        }
    }

    fn gpu(device_id: u16, bus: Option<u8>) -> GpuIdentity {
        GpuIdentity {
            id: GpuId::new("g0"),
            vendor: GpuVendor::Nvidia,
            name: None,
            pci: Some(pci(device_id)),
            bus: bus.map(|bus| BusLocation { domain: 0, bus, device: 0, function: 0 }),
            vbios_version: None,
            driver: DriverInfo { version: None, branch: None, date: None },
            memory_total_bytes: None,
            is_mobile: None,
        }
    }

    /// A seam over `adapters` whose every device reads `status`, and the
    /// instance ids it was asked about.
    fn seam(
        adapters: Vec<DisplayAdapter>,
        status: DeviceStatus,
    ) -> (PlatformDevices, Arc<Mutex<Vec<String>>>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&asked);
        let seam = PlatformDevices::with_reads(
            Box::new(move || Ok(adapters.clone())),
            Box::new(move |id| {
                log.lock().unwrap().push(id.to_owned());
                status.clone()
            }),
        );
        (seam, asked)
    }

    fn adapter(id: &str, device_id: u16, bus: u8) -> DisplayAdapter {
        crate::testing::adapter_at(id, bus, Some(pci(device_id)))
    }

    #[test]
    fn a_problem_of_the_one_matched_adapter_is_told_with_its_code() {
        let (seam, asked) = seam(vec![adapter("A", 0x2757, 1)], DeviceStatus::Problem(43));
        assert_eq!(seam.problem_of(&gpu(0x2757, Some(1))), Some(43));
        assert_eq!(*asked.lock().unwrap(), ["A"]);
        // By its PCI ids alone, when one adapter has them.
        assert_eq!(seam.problem_of(&gpu(0x2757, None)), Some(43));
    }

    #[test]
    fn no_problem_an_unread_status_and_no_single_adapter_are_not_known() {
        let (none, _) = seam(vec![adapter("A", 0x2757, 1)], DeviceStatus::NoProblem);
        assert_eq!(none.problem_of(&gpu(0x2757, Some(1))), None);
        let (unread, _) = seam(vec![adapter("A", 0x2757, 1)], DeviceStatus::Unread("x".into()));
        assert_eq!(unread.problem_of(&gpu(0x2757, Some(1))), None);
        // No adapter matches; two adapters of the same model and no bus.
        let (other, asked) = seam(vec![adapter("A", 0x2757, 1)], DeviceStatus::Problem(10));
        assert_eq!(other.problem_of(&gpu(0x2860, None)), None);
        let two = vec![adapter("A", 0x2757, 1), adapter("B", 0x2757, 2)];
        let (both, asked2) = seam(two, DeviceStatus::Problem(10));
        assert_eq!(both.problem_of(&gpu(0x2757, None)), None);
        assert!(asked.lock().unwrap().is_empty() && asked2.lock().unwrap().is_empty(), "no status read");
        // The adapters cannot be listed.
        let failing = PlatformDevices::with_reads(
            Box::new(|| Err("SetupDiGetClassDevsW failed".into())),
            Box::new(|_| DeviceStatus::Problem(10)),
        );
        assert_eq!(failing.problem_of(&gpu(0x2757, Some(1))), None);
    }

    /// Reads this machine's own adapters through the real seam: a read of
    /// SetupAPI and the configuration manager, which changes nothing.
    #[test]
    fn the_real_seam_reads_this_machines_adapters() {
        let seam = PlatformDevices::new();
        for adapter in gt_platform::devices::enumerate_display_adapters().unwrap() {
            let mut gpu = gpu(0, None);
            gpu.pci = adapter.pci;
            gpu.bus = adapter.bus;
            println!("{}: {:?}", adapter.instance_id, seam.problem_of(&gpu));
        }
    }
}
