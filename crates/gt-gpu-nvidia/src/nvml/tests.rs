//! Tests of the NVML wrapper.

use super::*;

#[test]
fn bus_id_is_zero_padded_upper_hex() {
    let loc = BusLocation { domain: 0, bus: 1, device: 0, function: 0 };
    assert_eq!(format_pci_bus_id(&loc), "00000000:01:00.0");
    let loc = BusLocation { domain: 0x1_abcd, bus: 0xaf, device: 0x1f, function: 7 };
    assert_eq!(format_pci_bus_id(&loc), "0001ABCD:AF:1F.7");
}

#[test]
fn return_codes_map_to_typed_errors() {
    assert_eq!(map_return_code(0), Ok(()));
    assert_eq!(map_return_code(3), Err(NvmlError::NotSupported));
    assert_eq!(map_return_code(4), Err(NvmlError::NoPermission));
    assert_eq!(map_return_code(6), Err(NvmlError::DeviceNotFound));
    assert_eq!(map_return_code(13), Err(NvmlError::NotSupported));
    assert_eq!(map_return_code(15), Err(NvmlError::GpuLost));
    assert_eq!(map_return_code(2), Err(NvmlError::InvalidArgument));
    assert_eq!(map_return_code(25), Err(NvmlError::VersionNotAccepted));
    assert_eq!(map_return_code(1), Err(NvmlError::Other(1)));
    assert_eq!(map_return_code(999), Err(NvmlError::Other(999)));
}

#[test]
fn nvml_path_adds_one_separator_and_terminator() {
    let w = |s: &str| -> Vec<u16> {
        let mut v: Vec<u16> = s.encode_utf16().collect();
        v.iter_mut().filter(|c| **c == 0x7C).for_each(|c| *c = 0x5C);
        v
    };
    let mut expect = w("C:|Windows|System32|nvml.dll");
    expect.push(0);
    let dir = w("C:|Windows|System32");
    assert_eq!(nvml_path_wide(&dir), expect);
    let dir = w("C:|Windows|System32|");
    assert_eq!(nvml_path_wide(&dir), expect);
}

#[test]
fn utilization_decodes_and_rejects_bad_input() {
    let mut buf = [0u8; 8];
    buf[0] = 42;
    buf[4] = 7;
    let u = decode_utilization(&buf).unwrap();
    assert_eq!((u.gpu_percent, u.memory_percent), (42, 7));
    assert_eq!(decode_utilization(&buf[..7]), Err(NvmlError::MalformedData));
    buf[0] = 101;
    assert_eq!(decode_utilization(&buf), Err(NvmlError::MalformedData));
}

#[test]
fn memory_decodes_and_rejects_bad_input() {
    let mut buf = [0u8; 24];
    buf[..8].copy_from_slice(&1000u64.to_le_bytes());
    buf[8..16].copy_from_slice(&400u64.to_le_bytes());
    buf[16..].copy_from_slice(&600u64.to_le_bytes());
    let m = decode_memory(&buf).unwrap();
    assert_eq!((m.total_bytes, m.free_bytes, m.used_bytes), (1000, 400, 600));
    assert_eq!(decode_memory(&buf[..23]), Err(NvmlError::MalformedData));
    buf[16..].copy_from_slice(&1001u64.to_le_bytes());
    assert_eq!(decode_memory(&buf), Err(NvmlError::MalformedData));
}

/// Loading must never panic: with no NVIDIA driver it is just unavailable.
#[test]
fn load_does_not_panic() {
    if let Ok(nvml) = Nvml::load() {
        if let Ok(dev) = nvml.device(None, 0) {
            let _ = dev.power_usage_mw();
            let _ = dev.fan_count();
        }
    }
}
