//! Machine and CPU identity, read from the registry and from the processor
//! topology Windows reports. Read-only.

use gt_core::identity::{CpuInfo, CpuVendor, MachineInfo};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ};
use windows::Win32::System::SystemInformation::{GetLogicalProcessorInformationEx, RelationProcessorCore};

const BIOS_KEY: &str = r"HARDWARE\DESCRIPTION\System\BIOS";
const CPU_KEY: &str = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0";
const OS_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

/// Placeholder strings firmware vendors leave in unfilled fields.
const PLACEHOLDERS: [&str; 5] = [
    "to be filled by o.e.m.",
    "default string",
    "system manufacturer",
    "system product name",
    "not specified",
];

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Trims a registry string; empty and placeholder values become `None`.
pub fn clean_string(raw: &str) -> Option<String> {
    let trimmed = raw.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    let lower = trimmed.to_ascii_lowercase();
    (!trimmed.is_empty() && !PLACEHOLDERS.contains(&lower.as_str())).then(|| trimmed.to_owned())
}

/// Maps a CPUID vendor identifier string to a [`CpuVendor`].
pub fn vendor_from_identifier(identifier: &str) -> CpuVendor {
    match identifier.trim() {
        "GenuineIntel" => CpuVendor::Intel,
        "AuthenticAMD" => CpuVendor::Amd,
        _ => CpuVendor::Other,
    }
}

fn read_string(key: &str, name: &str) -> Option<String> {
    let (key, name) = (wide(key), wide(name));
    let mut buffer = [0u16; 512];
    let mut bytes = size_of_val(&buffer) as u32;
    // SAFETY: both names are NUL-terminated and outlive the call; `buffer`
    // is writable and `bytes` holds its exact size in bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let units = (bytes as usize / 2).min(buffer.len());
    clean_string(&String::from_utf16_lossy(&buffer[..units]))
}

fn read_dword(key: &str, name: &str) -> Option<u32> {
    let (key, name) = (wide(key), wide(name));
    let mut value = 0u32;
    let mut bytes = size_of::<u32>() as u32;
    // SAFETY: both names are NUL-terminated and outlive the call; `value`
    // is a writable u32 and `bytes` holds its exact size.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(std::ptr::from_mut(&mut value).cast()),
            Some(&mut bytes),
        )
    };
    (status == ERROR_SUCCESS).then_some(value)
}

fn os_version() -> Option<String> {
    let build = read_string(OS_KEY, "CurrentBuild")?;
    // Windows 11 still reports a "Windows 10" product name; builds from
    // 22000 on are Windows 11.
    let family = match build.parse::<u32>() {
        Ok(number) if number >= 22000 => "Windows 11",
        _ => "Windows 10",
    };
    let mut text = family.to_owned();
    if let Some(edition) = read_string(OS_KEY, "EditionID") {
        text.push_str(&format!(" {edition}"));
    }
    if let Some(display) = read_string(OS_KEY, "DisplayVersion") {
        text.push_str(&format!(" {display}"));
    }
    text.push_str(&format!(" (build {build}"));
    if let Some(revision) = read_dword(OS_KEY, "UBR") {
        text.push_str(&format!(".{revision}"));
    }
    text.push(')');
    Some(text)
}

/// Manufacturer, model, SKU, firmware version and OS description.
pub fn machine_info() -> MachineInfo {
    MachineInfo {
        manufacturer: read_string(BIOS_KEY, "SystemManufacturer"),
        model: read_string(BIOS_KEY, "SystemProductName"),
        sku: read_string(BIOS_KEY, "SystemSKU").or_else(|| read_string(BIOS_KEY, "SystemFamily")),
        bios_version: read_string(BIOS_KEY, "BIOSVersion"),
        os_version: os_version(),
    }
}

/// Counts (physical cores, logical processors) in a buffer of processor-core
/// records as `GetLogicalProcessorInformationEx` lays them out: a u32
/// relationship, a u32 record size, then a PROCESSOR_RELATIONSHIP whose u16
/// group count sits at offset 30 and whose 16-byte GROUP_AFFINITY entries
/// (leading with a pointer-sized mask) start at offset 32.
pub fn count_cores(records: &[u8]) -> Option<(u32, u32)> {
    const HEADER: usize = 32;
    const GROUP_SIZE: usize = 16;
    let (mut cores, mut logical, mut offset) = (0u32, 0u32, 0usize);
    while offset < records.len() {
        let record = records.get(offset..)?;
        let relationship = u32::from_ne_bytes(record.get(0..4)?.try_into().ok()?);
        let size = u32::from_ne_bytes(record.get(4..8)?.try_into().ok()?) as usize;
        if size < 8 || size > record.len() {
            return None;
        }
        if relationship == RelationProcessorCore.0 as u32 {
            let groups = u16::from_ne_bytes(record.get(30..32)?.try_into().ok()?) as usize;
            for group in 0..groups {
                let start = HEADER + group * GROUP_SIZE;
                let mask = u64::from_ne_bytes(record.get(start..start + 8)?.try_into().ok()?);
                logical += mask.count_ones();
            }
            cores += 1;
        }
        offset += size;
    }
    (cores > 0 && logical > 0).then_some((cores, logical))
}

fn core_counts() -> Option<(u32, u32)> {
    let mut needed = 0u32;
    // SAFETY: a null buffer with a zero length only asks for the needed size,
    // which Windows writes to `needed`.
    let probe = unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut needed) };
    match probe {
        Err(error) if error.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() => {}
        _ => return None,
    }
    // u64 storage keeps the records aligned as Windows expects.
    let mut storage = vec![0u64; (needed as usize).div_ceil(8)];
    let mut length = (storage.len() * 8) as u32;
    // SAFETY: `storage` is writable, 8-byte aligned and `length` bytes long.
    unsafe {
        GetLogicalProcessorInformationEx(
            RelationProcessorCore,
            Some(storage.as_mut_ptr().cast()),
            &mut length,
        )
    }
    .ok()?;
    let bytes: Vec<u8> = storage.iter().flat_map(|word| word.to_ne_bytes()).collect();
    count_cores(bytes.get(..length as usize)?)
}

/// CPU brand string, vendor and core counts.
pub fn cpu_info() -> CpuInfo {
    let counts = core_counts();
    CpuInfo {
        vendor: read_string(CPU_KEY, "VendorIdentifier").map(|id| vendor_from_identifier(&id)),
        name: read_string(CPU_KEY, "ProcessorNameString"),
        physical_cores: counts.map(|(cores, _)| cores),
        logical_processors: counts.map(|(_, logical)| logical),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core_record(masks: &[u64]) -> Vec<u8> {
        let size = 32 + masks.len() * 16;
        let mut record = vec![0u8; size];
        record[0..4].copy_from_slice(&(RelationProcessorCore.0 as u32).to_ne_bytes());
        record[4..8].copy_from_slice(&(size as u32).to_ne_bytes());
        record[30..32].copy_from_slice(&(masks.len() as u16).to_ne_bytes());
        for (index, mask) in masks.iter().enumerate() {
            let start = 32 + index * 16;
            record[start..start + 8].copy_from_slice(&mask.to_ne_bytes());
        }
        record
    }

    #[test]
    fn counts_cores_and_threads() {
        let mut buffer = core_record(&[0b11]);
        buffer.extend(core_record(&[0b100]));
        assert_eq!(count_cores(&buffer), Some((2, 3)));
        assert_eq!(count_cores(&buffer[..40]), None);
        assert_eq!(count_cores(&[]), None);
    }

    #[test]
    fn cleans_strings_and_maps_vendors() {
        assert_eq!(clean_string("  Acme \0"), Some("Acme".to_owned()));
        assert_eq!(clean_string("To Be Filled By O.E.M."), None);
        assert_eq!(clean_string(" "), None);
        assert_eq!(vendor_from_identifier("GenuineIntel"), CpuVendor::Intel);
        assert_eq!(vendor_from_identifier("AuthenticAMD"), CpuVendor::Amd);
        assert_eq!(vendor_from_identifier("Other"), CpuVendor::Other);
    }

    #[test]
    fn live_cpu_read_is_consistent() {
        let cpu = cpu_info();
        assert!(cpu.name.is_some());
        assert!(cpu.physical_cores.unwrap_or(0) >= 1);
        assert!(cpu.logical_processors >= cpu.physical_cores);
        assert!(machine_info().os_version.is_some());
    }
}
