//! GPU utilisation and dedicated memory from the Windows performance counters.
//!
//! Instance names look like
//! `pid_1234_luid_0x00000000_0x0000D3B5_phys_0_eng_3_engtype_VideoDecode`
//! (GPU Engine) and `luid_0x00000000_0x0000D3B5_phys_0` (GPU Adapter Memory).

use std::collections::HashMap;

use crate::dxgi::Luid;

mod engine_use;
mod query;
pub use engine_use::EngineUse;
pub use query::GpuCounters;

/// Usage of one adapter at one sampling instant. A reading is `None` when
/// its counter set is missing on this machine or holds no instance for the
/// adapter (the adapter's LUID changes when its driver is updated or the
/// device is re-enabled). "No data" is never reported as zero.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GpuUsage {
    /// Busiest engine type's summed utilisation, clamped to 0..=100.
    pub utilization_percent: Option<f64>,
    /// Dedicated video memory currently in use, in bytes.
    pub dedicated_memory_used_bytes: Option<u64>,
}

/// The usage of the adapter `luid` from one collection of both counter
/// sets. `engine` and `memory` are the instances read from the "GPU Engine"
/// and "GPU Adapter Memory" sets as (instance name, value), or `None` for a
/// set that is missing on this machine. Pure.
pub fn usage_for<'a, E, M>(engine: Option<E>, memory: Option<M>, luid: Luid) -> GpuUsage
where
    E: IntoIterator<Item = (&'a str, f64)>,
    M: IntoIterator<Item = (&'a str, i64)>,
{
    GpuUsage {
        utilization_percent: engine.and_then(|items| busiest_engine_percent(items, luid)),
        dedicated_memory_used_bytes: memory.and_then(|items| dedicated_bytes(items, luid)),
    }
}

/// Parsed parts of a counter instance name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceName<'a> {
    pub luid: Luid,
    /// Engine type (`3D`, `VideoDecode`, ...); `None` for memory instances.
    pub engine_type: Option<&'a str>,
}

fn parse_hex_u32(s: &str) -> Option<u32> {
    let digits = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X"))?;
    if digits.is_empty() || digits.len() > 8 {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

/// Parses the LUID (high part first) and engine type out of an instance name.
pub fn parse_instance_name(name: &str) -> Option<InstanceName<'_>> {
    let start = name.find("luid_")? + "luid_".len();
    let mut parts = name[start..].splitn(3, '_');
    let high = parse_hex_u32(parts.next()?)?;
    let low = parse_hex_u32(parts.next()?)?;
    let engine_type = name
        .find("engtype_")
        .map(|i| name[i + "engtype_".len()..].trim())
        .filter(|t| !t.is_empty());
    Some(InstanceName { luid: Luid { high: high as i32, low }, engine_type })
}

/// Sums utilisation per engine type for `luid` and returns the busiest
/// type. `None` when no instance with a usable value belongs to `luid`:
/// nothing was measured, which is not the same as an idle adapter.
pub fn busiest_engine_percent<'a, I>(items: I, luid: Luid) -> Option<f64>
where
    I: IntoIterator<Item = (&'a str, f64)>,
{
    let mut per_type: HashMap<&str, f64> = HashMap::new();
    for (name, value) in items {
        let Some(parsed) = parse_instance_name(name) else { continue };
        if parsed.luid != luid || !value.is_finite() {
            continue;
        }
        *per_type.entry(parsed.engine_type.unwrap_or("")).or_insert(0.0) += value.max(0.0);
    }
    per_type.values().copied().reduce(f64::max).map(|busiest| busiest.min(100.0))
}

/// Sums dedicated usage over every memory instance belonging to `luid`.
/// `None` when no instance with a usable (non-negative) value belongs to
/// `luid`.
pub fn dedicated_bytes<'a, I>(items: I, luid: Luid) -> Option<u64>
where
    I: IntoIterator<Item = (&'a str, i64)>,
{
    items
        .into_iter()
        .filter(|(name, _)| parse_instance_name(name).is_some_and(|p| p.luid == luid))
        .filter_map(|(_, value)| u64::try_from(value).ok())
        .reduce(u64::saturating_add)
}

#[cfg(test)]
mod tests {
    use super::*;

    const L: Luid = Luid { high: 0, low: 0xD3B5 };

    #[test]
    fn parses_engine_instance() {
        let p = parse_instance_name("pid_1234_luid_0x00000000_0x0000D3B5_phys_0_eng_3_engtype_VideoDecode").unwrap();
        assert_eq!(p.luid, L);
        assert_eq!(p.engine_type, Some("VideoDecode"));
    }

    #[test]
    fn parses_memory_instance_and_high_part() {
        let p = parse_instance_name("luid_0x00000001_0x0001A2B3_phys_0").unwrap();
        assert_eq!(p.luid, Luid { high: 1, low: 0x1A2B3 });
        assert_eq!(p.engine_type, None);
        let p = parse_instance_name("luid_0xFFFFFFFF_0x00000002_phys_0").unwrap();
        assert_eq!(p.luid, Luid { high: -1, low: 2 });
    }

    #[test]
    fn keeps_engine_type_with_spaces_and_empty_type() {
        let p = parse_instance_name("pid_4_luid_0x00000000_0x0000D3B5_phys_0_eng_1_engtype_High Priority 3D").unwrap();
        assert_eq!(p.engine_type, Some("High Priority 3D"));
        let p = parse_instance_name("pid_4_luid_0x00000000_0x0000D3B5_phys_0_eng_9_engtype_").unwrap();
        assert_eq!(p.engine_type, None);
    }

    #[test]
    fn rejects_malformed_names() {
        for bad in ["", "_Total", "pid_1_phys_0", "luid_0x00000000", "luid_00000000_0x1_phys_0",
            "luid_0xZZ_0x1_phys_0", "luid_0x000000001_0x1_phys_0", "luid_0x_0x1"] {
            assert_eq!(parse_instance_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn busiest_engine_type_wins_and_other_adapters_are_ignored() {
        let items = [
            ("pid_1_luid_0x00000000_0x0000D3B5_phys_0_eng_0_engtype_3D", 20.0),
            ("pid_2_luid_0x00000000_0x0000D3B5_phys_0_eng_0_engtype_3D", 15.5),
            ("pid_2_luid_0x00000000_0x0000D3B5_phys_0_eng_3_engtype_VideoDecode", 30.0),
            ("pid_2_luid_0x00000000_0x0000AAAA_phys_0_eng_0_engtype_3D", 90.0),
            ("pid_3_luid_0x00000000_0x0000D3B5_phys_0_eng_0_engtype_3D", f64::NAN),
            ("garbage", 99.0),
        ];
        assert_eq!(busiest_engine_percent(items, L), Some(35.5));
        let over = [("pid_1_luid_0x00000000_0x0000D3B5_phys_0_eng_0_engtype_3D", 70.0); 2];
        assert_eq!(busiest_engine_percent(over, L), Some(100.0));
    }

    #[test]
    fn an_adapter_with_no_instance_reads_as_none_not_zero() {
        const OTHER: Luid = Luid { high: 9, low: 9 };
        let engine = [
            ("pid_1_luid_0x00000000_0x0000D3B5_phys_0_eng_0_engtype_3D", 20.0),
            ("garbage", 99.0),
        ];
        let memory = [("luid_0x00000000_0x0000D3B5_phys_0", 1000_i64)];
        // The LUID the backend holds no longer exists (driver update).
        assert_eq!(busiest_engine_percent(engine, OTHER), None);
        assert_eq!(dedicated_bytes(memory, OTHER), None);
        // Nothing collected at all.
        assert_eq!(busiest_engine_percent([], L), None);
        assert_eq!(dedicated_bytes([], L), None);
        // An instance whose value cannot be used measures nothing either.
        let unusable = [("pid_3_luid_0x00000000_0x0000D3B5_phys_0_eng_0_engtype_3D", f64::NAN)];
        assert_eq!(busiest_engine_percent(unusable, L), None);
        assert_eq!(dedicated_bytes([("luid_0x00000000_0x0000D3B5_phys_0", -1_i64)], L), None);
        // A real zero stays a zero.
        let idle = [("pid_1_luid_0x00000000_0x0000D3B5_phys_0_eng_0_engtype_3D", 0.0)];
        assert_eq!(busiest_engine_percent(idle, L), Some(0.0));
        assert_eq!(dedicated_bytes([("luid_0x00000000_0x0000D3B5_phys_0", 0_i64)], L), Some(0));
    }

    #[test]
    fn a_missing_counter_set_reads_as_none_and_leaves_the_other_alone() {
        let engine = [("pid_1_luid_0x00000000_0x0000D3B5_phys_0_eng_0_engtype_3D", 12.5)];
        let memory = [("luid_0x00000000_0x0000D3B5_phys_0", 4096_i64)];
        type NoEngine = Option<[(&'static str, f64); 0]>;
        type NoMemory = Option<[(&'static str, i64); 0]>;
        let both = usage_for(Some(engine), Some(memory), L);
        assert_eq!(both.utilization_percent, Some(12.5));
        assert_eq!(both.dedicated_memory_used_bytes, Some(4096));
        let no_engine = usage_for(None as NoEngine, Some(memory), L);
        assert_eq!(no_engine.utilization_percent, None);
        assert_eq!(no_engine.dedicated_memory_used_bytes, Some(4096));
        let no_memory = usage_for(Some(engine), None as NoMemory, L);
        assert_eq!(no_memory.utilization_percent, Some(12.5));
        assert_eq!(no_memory.dedicated_memory_used_bytes, None);
        let neither = usage_for(None as NoEngine, None as NoMemory, L);
        assert_eq!((neither.utilization_percent, neither.dedicated_memory_used_bytes), (None, None));
        // Both sets present, but neither knows this adapter.
        let gone = usage_for(Some(engine), Some(memory), Luid { high: 0, low: 0xAAAA });
        assert_eq!((gone.utilization_percent, gone.dedicated_memory_used_bytes), (None, None));
    }

    #[test]
    fn dedicated_memory_sums_matching_instances() {
        let items = [("luid_0x00000000_0x0000D3B5_phys_0", 1000), ("luid_0x00000000_0x0000D3B5_phys_1", 24),
            ("luid_0x00000000_0x0000AAAA_phys_0", 5000), ("luid_0x00000000_0x0000D3B5_phys_2", -1)];
        assert_eq!(dedicated_bytes(items, L), Some(1024));
    }
}
