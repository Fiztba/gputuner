//! `GpuBackend` for one adapter, using only what Windows itself exposes.

use std::sync::Mutex;

use gt_core::{
    BackendDescription, CapabilityId, CapabilitySet, CapabilityState, DriverInfo,
    ExternalModification, GpuBackend, GpuError, GpuId, GpuIdentity, GpuLimits, Partial, PciIds,
    PowerReading, TelemetrySample, VfCurve,
};

use crate::dxgi::{enumerate_adapters, AdapterInfo};
use crate::kmt::adapter_temperature_mc;
use crate::pdh::{GpuCounters, GpuUsage};
use crate::GenericError;

/// Reason given for everything Windows alone cannot provide.
pub const NEEDS_VENDOR: &str = "needs a vendor backend";
/// Reason given for the power-ceiling override on a GPU this backend serves.
pub const NVIDIA_ONLY: &str = "exists for NVIDIA GPUs only";

/// Read-only backend for a single DXGI adapter.
pub struct GenericBackend {
    adapter: AdapterInfo,
    id: GpuId,
    /// Opened lazily; `None` until the first sample or after a failed open.
    counters: Mutex<Option<GpuCounters>>,
}

impl GenericBackend {
    /// Wraps one adapter. `index` is its position **among the adapters of
    /// the same model** (PCI vendor and device id) in DXGI enumeration
    /// order ([`model_indices`]) and becomes part of the id (the LUID
    /// changes every boot).
    pub fn new(index: usize, adapter: AdapterInfo) -> Self {
        let id = GpuId::new(format!(
            "generic:{:04x}:{:04x}:{index}",
            adapter.vendor_id, adapter.device_id
        ));
        Self { adapter, id, counters: Mutex::new(None) }
    }

    /// One backend per hardware adapter present.
    pub fn open_all() -> Result<Vec<Self>, GenericError> {
        let adapters = enumerate_adapters()?;
        let indices = model_indices(&adapters);
        Ok(adapters.into_iter().zip(indices).map(|(a, i)| Self::new(i, a)).collect())
    }

    pub fn id(&self) -> &GpuId {
        &self.id
    }

    pub fn adapter(&self) -> &AdapterInfo {
        &self.adapter
    }

    /// Identity as DXGI describes it. Bus location, VBIOS and driver
    /// versions are not available from DXGI and stay `None`.
    pub fn identity(&self) -> GpuIdentity {
        let a = &self.adapter;
        GpuIdentity {
            id: self.id.clone(),
            vendor: a.vendor(),
            name: Some(a.description.clone()),
            pci: Some(PciIds {
                vendor_id: a.vendor_id,
                device_id: a.device_id,
                subsystem_vendor_id: Some(a.subsystem_vendor_id),
                subsystem_device_id: Some(a.subsystem_device_id),
                revision_id: Some(a.revision),
            }),
            bus: None,
            vbios_version: None,
            driver: DriverInfo { version: None, branch: None, date: None },
            memory_total_bytes: Some(a.dedicated_video_memory_bytes),
            is_mobile: None,
        }
    }

    fn owns(&self, gpu: &GpuId) -> bool {
        *gpu == self.id
    }
}

/// For each adapter, in order, how many adapters of the same model (PCI
/// vendor and device id) come before it. Pure.
///
/// DXGI lists the adapter that drives the primary display first (Microsoft
/// Learn, `IDXGIFactory1::EnumAdapters1`: index 0 is "the adapter with the
/// output on which the desktop primary is displayed"), so a position in the
/// whole list changes when the primary display moves to another GPU: on a
/// laptop with two GPUs, with the graphics mode. Until 2026-12-02 that
/// position was the id's last part, and a GPU's baseline and settings were
/// lost with such a change. Counted within its own model, a GPU that is the
/// only one of its model is always `0`. Two GPUs of the same model still
/// take their order from DXGI; telling those apart for good needs their bus
/// addresses, which this backend does not read yet.
/// <https://learn.microsoft.com/en-us/windows/win32/api/dxgi/nf-dxgi-idxgifactory1-enumadapters1>
pub fn model_indices(adapters: &[AdapterInfo]) -> Vec<usize> {
    let model = |adapter: &AdapterInfo| (adapter.vendor_id, adapter.device_id);
    adapters
        .iter()
        .enumerate()
        .map(|(at, adapter)| {
            adapters[..at].iter().filter(|before| model(before) == model(adapter)).count()
        })
        .collect()
}

/// Copies what the counters measured into `sample`. A reading the counters
/// did not have for this adapter stays `None`: "no data" is never zero.
fn apply_usage(sample: &mut TelemetrySample, usage: &GpuUsage) {
    sample.gpu_util_percent =
        usage.utilization_percent.map(|percent| percent.round().clamp(0.0, 100.0) as u32);
    sample.memory_used_bytes = usage.dedicated_memory_used_bytes;
}

impl GpuBackend for GenericBackend {
    fn describe(&self) -> BackendDescription {
        BackendDescription {
            name: "generic".into(),
            vendor: self.adapter.vendor(),
            library_version: None,
            unavailable: None,
        }
    }

    fn capabilities(&self, gpu: &GpuId) -> Partial<CapabilitySet> {
        if !self.owns(gpu) {
            return Partial::failed("capabilities", GpuError::DeviceNotFound);
        }
        let mut set = CapabilitySet::new();
        for id in [CapabilityId::Identity, CapabilityId::Utilisation, CapabilityId::MemoryUse] {
            set.set(id, CapabilityState::ReadOnly);
        }
        // Core temperature is real only where the driver fills it in.
        let temp = match adapter_temperature_mc(self.adapter.luid) {
            Ok(Some(_)) => CapabilityState::ReadOnly,
            Ok(None) => CapabilityState::unavailable(
                "the display driver reports no temperature to Windows; needs a vendor backend",
            ),
            Err(e) => CapabilityState::unavailable(format!("{e}; {NEEDS_VENDOR}")),
        };
        set.set(CapabilityId::TempCore, temp);
        // On another vendor's GPU this is not a matter of a missing backend:
        // the mechanism is NVIDIA's. An NVIDIA GPU that runs here because its
        // own backend did not start needs that backend, like everything else.
        if self.adapter.vendor() != gt_core::GpuVendor::Nvidia {
            let only = CapabilityState::unavailable(NVIDIA_ONLY);
            set.set(CapabilityId::PowerCeilingOverride, only);
        }
        set.fill_missing(NEEDS_VENDOR);
        Partial::complete(set)
    }

    fn sample(&self, gpu: &GpuId, timestamp_ms: u64) -> Partial<TelemetrySample> {
        let mut out = Partial::complete(TelemetrySample::empty(timestamp_ms));
        if !self.owns(gpu) {
            out.push_error("sample", GpuError::DeviceNotFound);
            return out;
        }
        out.value.memory_total_bytes = Some(self.adapter.dedicated_video_memory_bytes);

        let mut guard = self.counters.lock().unwrap_or_else(|p| p.into_inner());
        if guard.is_none() {
            match GpuCounters::open() {
                Ok(c) => *guard = Some(c),
                Err(e) => out.push_error("counters", e.into()),
            }
        }
        if let Some(counters) = guard.as_mut() {
            match counters.sample(&[self.adapter.luid]) {
                Ok(usage) => {
                    if let Some(usage) = usage.first() {
                        apply_usage(&mut out.value, usage);
                    }
                }
                Err(e) => out.push_error("counters", e.into()),
            }
        }
        drop(guard);

        match adapter_temperature_mc(self.adapter.luid) {
            Ok(t) => out.value.core_temp_mc = t,
            Err(e) => out.push_error("core_temp", e.into()),
        }
        out
    }

    fn read_limits(&self, gpu: &GpuId) -> Partial<GpuLimits> {
        if !self.owns(gpu) {
            return Partial::failed("limits", GpuError::DeviceNotFound);
        }
        Partial::complete(GpuLimits::default())
    }

    fn read_curve(&self, gpu: &GpuId) -> Partial<Option<VfCurve>> {
        if !self.owns(gpu) {
            return Partial::failed("curve", GpuError::DeviceNotFound);
        }
        Partial::complete(None)
    }

    fn read_power(&self, _gpu: &GpuId) -> Partial<PowerReading> {
        Partial::complete(PowerReading::default())
    }

    fn detect_modifications(&self, _gpu: &GpuId) -> Partial<Vec<ExternalModification>> {
        Partial::complete(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dxgi::Luid;

    fn fake() -> GenericBackend {
        GenericBackend::new(
            1,
            AdapterInfo {
                description: "Test Adapter".into(),
                vendor_id: 0x10DE,
                device_id: 0x2860,
                subsystem_vendor_id: 0x1043,
                subsystem_device_id: 0x1234,
                revision: 0xA1,
                // A LUID no real adapter has, so nothing live is touched.
                luid: Luid { high: 0x7FFF_FFFF, low: 0xFFFF_FFFE },
                dedicated_video_memory_bytes: 8 << 30,
            },
        )
    }

    /// A GPU's id does not depend on where it stands in the whole list,
    /// which changes with the primary display: only on how many GPUs of
    /// its own model come before it.
    #[test]
    fn the_id_counts_within_the_model_and_not_in_the_whole_list() {
        let of = |vendor_id: u16, device_id: u16| AdapterInfo { vendor_id, device_id, ..fake().adapter };
        let (intel, nvidia) = (of(0x8086, 0xA788), of(0x10DE, 0x2757));
        let ids = |adapters: Vec<AdapterInfo>| -> Vec<String> {
            let indices = model_indices(&adapters);
            let backends = adapters.into_iter().zip(indices).map(|(a, i)| GenericBackend::new(i, a));
            backends.map(|backend| backend.id().as_str().to_owned()).collect()
        };
        // The same two GPUs, whichever drives the primary display.
        assert_eq!(ids(vec![intel.clone(), nvidia.clone()]), ["generic:8086:a788:0", "generic:10de:2757:0"]);
        assert_eq!(ids(vec![nvidia.clone(), intel.clone()]), ["generic:10de:2757:0", "generic:8086:a788:0"]);
        // Two of one model are told apart by their order, and a third GPU
        // between them does not change that.
        assert_eq!(
            ids(vec![nvidia.clone(), intel, nvidia]),
            ["generic:10de:2757:0", "generic:8086:a788:0", "generic:10de:2757:1"]
        );
        assert!(model_indices(&[]).is_empty());
    }

    #[test]
    fn identity_comes_from_the_adapter() {
        let b = fake();
        let id = b.identity();
        assert_eq!(b.id().as_str(), "generic:10de:2860:1");
        assert_eq!(id.vendor, gt_core::GpuVendor::Nvidia);
        assert_eq!(id.memory_total_bytes, Some(8 << 30));
        assert_eq!(id.pci.unwrap().subsystem_vendor_id, Some(0x1043));
        assert!(id.vbios_version.is_none() && id.bus.is_none());
    }

    #[test]
    fn capabilities_are_read_only_or_need_a_vendor_backend() {
        let b = fake();
        let caps = b.capabilities(b.id());
        assert!(caps.is_complete());
        assert_eq!(caps.value.len(), CapabilityId::GPU.len());
        assert!(caps.value.is_scoped_to(gt_core::CapabilityScope::Gpu));
        for c in caps.value.iter() {
            assert!(!c.state.is_writable(), "{} must not be writable", c.id);
            match c.id {
                CapabilityId::Identity | CapabilityId::Utilisation | CapabilityId::MemoryUse => {
                    assert_eq!(c.state, CapabilityState::ReadOnly)
                }
                _ => assert!(c.state.reason().unwrap().contains(NEEDS_VENDOR)),
            }
        }
    }

    #[test]
    fn the_override_is_nvidias_on_another_vendors_gpu() {
        let mut adapter = fake().adapter().clone();
        adapter.vendor_id = 0x8086;
        let b = GenericBackend::new(0, adapter);
        let caps = b.capabilities(b.id()).value;
        let state = caps.state(CapabilityId::PowerCeilingOverride).unwrap();
        assert_eq!(state.reason(), Some(NVIDIA_ONLY));
        // Everything else still waits for that vendor's backend.
        let policies = caps.state(CapabilityId::PowerPolicies).unwrap();
        assert_eq!(policies.reason(), Some(NEEDS_VENDOR));
    }

    #[test]
    fn foreign_gpu_id_is_rejected_and_static_reads_are_empty() {
        let b = fake();
        let other = GpuId::new("someone-else");
        assert_eq!(b.capabilities(&other).error_for("capabilities"), Some(&GpuError::DeviceNotFound));
        assert_eq!(b.sample(&other, 7).error_for("sample"), Some(&GpuError::DeviceNotFound));
        assert_eq!(b.read_limits(b.id()).value, GpuLimits::default());
        assert!(b.read_curve(b.id()).value.is_none());
        assert!(b.read_power(b.id()).value.is_empty());
        assert!(b.detect_modifications(b.id()).value.is_empty());
    }

    #[test]
    fn missing_counter_data_stays_none_in_the_sample() {
        let mut sample = TelemetrySample::empty(1);
        let nothing = GpuUsage { utilization_percent: None, dedicated_memory_used_bytes: None };
        apply_usage(&mut sample, &nothing);
        assert_eq!((sample.gpu_util_percent, sample.memory_used_bytes), (None, None));
        let busy =
            GpuUsage { utilization_percent: Some(41.6), dedicated_memory_used_bytes: Some(2048) };
        apply_usage(&mut sample, &busy);
        assert_eq!((sample.gpu_util_percent, sample.memory_used_bytes), (Some(42), Some(2048)));
        // A reading that goes missing later is not left at its old value.
        let partial = GpuUsage { utilization_percent: Some(0.0), dedicated_memory_used_bytes: None };
        apply_usage(&mut sample, &partial);
        assert_eq!((sample.gpu_util_percent, sample.memory_used_bytes), (Some(0), None));
    }

    #[test]
    fn a_luid_no_adapter_has_gives_no_utilisation_or_memory_use() {
        // The fake's LUID matches no counter instance, as after a driver
        // update. Whatever this machine's counters hold, the sample must not
        // claim a reading of zero for it.
        let b = fake();
        for _ in 0..2 {
            let sample = b.sample(b.id(), 5).value;
            assert_eq!(sample.gpu_util_percent, None);
            assert_eq!(sample.memory_used_bytes, None);
            assert_eq!(sample.memory_total_bytes, Some(8 << 30));
        }
    }

    #[test]
    fn backend_is_object_safe_send_sync() {
        let b: Box<dyn GpuBackend> = Box::new(fake());
        assert!(b.describe().is_available());
    }
}
