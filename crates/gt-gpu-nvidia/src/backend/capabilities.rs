//! What an NVIDIA GPU can do on this machine, found by reading. Nothing is
//! reported as writable here: controls carry the write state.

use gt_core::capability::{CapabilityId, CapabilitySet, CapabilityState};

use super::{NvidiaBackend, NO_FANS_OF_ITS_OWN};

impl NvidiaBackend {
    /// Detects the capabilities: each is readable when its read works now,
    /// and otherwise unavailable with the reason.
    pub(super) fn read_capabilities(&self) -> CapabilitySet {
        use CapabilityId as C;
        let read_only_if = |ok: bool, reason: String| {
            if ok {
                CapabilityState::ReadOnly
            } else {
                CapabilityState::unavailable(reason)
            }
        };
        let mut set = CapabilitySet::new();
        let identity = self.identity().value;
        let known = identity.name.is_some() || identity.vbios_version.is_some();
        set.set(C::Identity, read_only_if(known, "neither NVAPI nor NVML answered".into()));

        let sample = self.read_sample(0);
        let limits = self.read_all_limits();
        for id in [C::PowerDraw, C::TempCore, C::TempHotspot, C::Clocks, C::Voltage] {
            let err = sample.error_for(id.as_str());
            set.set(id, read_only_if(err.is_none(), err.map(ToString::to_string).unwrap_or_default()));
        }
        for id in [C::Utilisation, C::MemoryUse, C::LimiterReasons] {
            let err = sample.error_for(id.as_str());
            set.set(id, read_only_if(err.is_none(), err.map(ToString::to_string).unwrap_or_default()));
        }
        // A limit counts as readable only when the whole range and the limit
        // in force could be read, from whichever source gives them.
        for id in [C::PowerLimit, C::ThermalLimit] {
            let err = sample.error_for(id.as_str()).or(limits.error_for(id.as_str()));
            set.set(id, read_only_if(err.is_none(), err.map(ToString::to_string).unwrap_or_default()));
        }
        let fans = match sample.error_for(C::Fans.as_str()) {
            Some(e) => CapabilityState::unavailable(e.to_string()),
            None if sample.value.fans.is_empty() => CapabilityState::unavailable(NO_FANS_OF_ITS_OWN),
            None => CapabilityState::ReadOnly,
        };
        set.set(C::Fans, fans);
        set.set(C::TempMemory, CapabilityState::unavailable("no memory temperature query is used"));
        set.set(C::PlatformPowerBudget, self.read_platform_capability());
        let curve = match self.read_vf_curve() {
            Ok(c) if c.is_empty() => {
                CapabilityState::unavailable("the driver returned no usable curve points")
            }
            Ok(_) => CapabilityState::ReadOnly,
            Err(e) => CapabilityState::unavailable(e.to_string()),
        };
        set.set(C::VfCurve, curve);
        // One read of the driver key answers both: the modifications are
        // the override values found in it, and the override can be read
        // when the key can be opened for reading on this GPU.
        let mods = self.read_modifications();
        let reason = mods.errors.first().map(|e| e.error.to_string()).unwrap_or_default();
        let key = read_only_if(mods.is_complete(), reason);
        set.set(C::ExternalModifications, key.clone());
        set.set(C::PowerPolicies, self.read_policies_capability());
        set.set(C::PowerCeilingOverride, key);
        set
    }
}
