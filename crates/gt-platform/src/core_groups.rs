//! The machine's groups of cores, one for each efficiency class, and the
//! highest frequency the processor names for a core of a class
//! (`docs/ARCHITECTURE.md`, "CPU limits, one for each group of cores",
//! rules 1 and 3). Only reads; needs no rights.
//!
//! References (Microsoft Learn): `GetLogicalProcessorInformationEx` with
//! `RelationProcessorCore`, which gives one `PROCESSOR_RELATIONSHIP` for each
//! core with its `EfficiencyClass` and a `GroupMask` of `GroupCount`
//! `GROUP_AFFINITY` entries (the core's logical processors); records follow
//! each other at their own `Size`. `SetThreadGroupAffinity` to hold a thread
//! on one logical processor. Intel's Software Developer's Manual for CPUID:
//! leaf 0 gives the highest basic leaf in EAX; leaf 16h gives the base, the
//! maximum and the bus frequency in MHz in EAX, EBX and ECX, and is valid only
//! where the highest basic leaf is at least 16h and the value is not 0.

use gt_core::cpu_cap::{CoreGroup, LogicalProcessor};
use windows::Win32::System::SystemInformation::{
    GetLogicalProcessorInformationEx, RelationProcessorCore, GROUP_AFFINITY,
    PROCESSOR_RELATIONSHIP, SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
};
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadGroupAffinity};

/// The largest buffer asked for, in bytes: a sanity bound far above any
/// machine's list of cores.
const MAX_BYTES: u32 = 4 * 1024 * 1024;

/// One core as Windows lists it: its efficiency class and its logical
/// processors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Core {
    /// The efficiency class.
    pub class: u8,
    /// Its logical processors.
    pub logical_processors: Vec<LogicalProcessor>,
}

/// The groups the cores `cores` come to: one for each class, from the
/// highest class down, each with its number of cores and its logical
/// processors in order. Pure.
pub fn groups_of(cores: &[Core]) -> Vec<CoreGroup> {
    let mut groups: Vec<CoreGroup> = Vec::new();
    for core in cores {
        let class = usize::from(core.class);
        let at = match groups.iter().position(|group| group.class == class) {
            Some(at) => at,
            None => {
                groups.push(CoreGroup { class, cores: 0, logical_processors: Vec::new() });
                groups.len() - 1
            }
        };
        groups[at].cores += 1;
        groups[at].logical_processors.extend(core.logical_processors.iter().copied());
    }
    for group in &mut groups {
        group.logical_processors.sort();
        group.logical_processors.dedup();
    }
    groups.sort_by(|a, b| b.class.cmp(&a.class));
    groups
}

/// The logical processors of one `GROUP_AFFINITY`: each bit of `mask` set
/// is one, numbered by the bit. Pure.
pub fn processors_of(group: u16, mask: usize) -> Vec<LogicalProcessor> {
    (0..usize::BITS)
        .filter(|bit| mask & (1usize << bit) != 0)
        .filter_map(|bit| u8::try_from(bit).ok())
        .map(|number| LogicalProcessor { group, number })
        .collect()
}

/// The machine's groups of cores. An error is the reason, in a sentence.
/// Only reads.
pub fn core_groups() -> Result<Vec<CoreGroup>, String> {
    read_cores().map(|cores| groups_of(&cores))
}

/// Every core Windows lists, with its class and logical processors.
fn read_cores() -> Result<Vec<Core>, String> {
    let failed = |what: String| format!("the processor's cores could not be listed: {what}");
    let mut size = 0u32;
    // SAFETY: a null buffer with a size of 0 asks only for the size needed;
    // `size` is a valid out pointer.
    let _ = unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut size) };
    if size == 0 || size > MAX_BYTES {
        return Err(failed(format!("Windows asked for a buffer of {size} bytes")));
    }
    for _ in 0..4 {
        // u64 storage keeps the records aligned.
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let mut got = u32::try_from(buf.len() * 8).unwrap_or(u32::MAX);
        // SAFETY: `buf` holds `got` writable, aligned bytes and lives through
        // the call; `got` is a valid in/out pointer.
        let answer = unsafe {
            GetLogicalProcessorInformationEx(
                RelationProcessorCore,
                Some(buf.as_mut_ptr().cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>()),
                &mut got,
            )
        };
        match answer {
            Ok(()) => return Ok(parse(&buf, got as usize)),
            Err(_) if got > size && got <= MAX_BYTES => size = got,
            Err(error) => return Err(failed(error.message())),
        }
    }
    Err(failed("the list kept growing while it was read".to_owned()))
}

/// The cores in the first `len` bytes of `buf`, as Windows filled it.
fn parse(buf: &[u64], len: usize) -> Vec<Core> {
    let bytes = len.min(buf.len() * 8);
    let base = buf.as_ptr().cast::<u8>();
    let header = std::mem::offset_of!(SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX, Anonymous);
    let masks = std::mem::offset_of!(PROCESSOR_RELATIONSHIP, GroupMask);
    let fixed = header + masks;
    let mut cores = Vec::new();
    let mut at = 0usize;
    while at + fixed <= bytes {
        // SAFETY: `at + fixed <= bytes`, so the record's header and the
        // fixed part of its PROCESSOR_RELATIONSHIP lie inside `buf`; the
        // reads are unaligned-safe.
        let (relationship, size, class, count) = unsafe {
            let record = base.add(at);
            let head = record.cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>();
            let relationship = std::ptr::addr_of!((*head).Relationship).read_unaligned();
            let size = std::ptr::addr_of!((*head).Size).read_unaligned() as usize;
            let processor = record.add(header).cast::<PROCESSOR_RELATIONSHIP>();
            let class = std::ptr::addr_of!((*processor).EfficiencyClass).read_unaligned();
            let count = std::ptr::addr_of!((*processor).GroupCount).read_unaligned() as usize;
            (relationship, size, class, count)
        };
        if size == 0 || at + size > bytes {
            break;
        }
        if relationship == RelationProcessorCore {
            let end = at + fixed + count * std::mem::size_of::<GROUP_AFFINITY>();
            if end <= at + size {
                let mut logical_processors = Vec::new();
                for index in 0..count {
                    // SAFETY: entry `index` ends at or before `end`, inside
                    // this record and inside `buf`.
                    let affinity = unsafe {
                        base.add(at + fixed + index * std::mem::size_of::<GROUP_AFFINITY>())
                            .cast::<GROUP_AFFINITY>()
                            .read_unaligned()
                    };
                    logical_processors.extend(processors_of(affinity.Group, affinity.Mask));
                }
                cores.push(Core { class, logical_processors });
            }
        }
        at += size;
    }
    cores
}

/// What CPUID leaf 16h says of the maximum frequency, from the highest basic
/// leaf and leaf 16h's EBX: `None` where the leaf is not there or says 0.
/// Pure.
pub fn named_maximum(highest_leaf: u32, ebx: u32) -> Option<u32> {
    (highest_leaf >= 0x16 && ebx & 0xFFFF != 0).then_some(ebx & 0xFFFF)
}

/// The highest frequency the processor names for the core that runs
/// `processor`, in MHz (CPUID leaf 16h's maximum), read on a thread of its
/// own held on that logical processor for the moment and restored
/// afterwards. `None` where it is not named, or the thread could not be held
/// there. Only reads.
pub fn named_maximum_on(processor: LogicalProcessor) -> Option<u32> {
    std::thread::scope(|scope| {
        scope
            .spawn(move || {
                let mask = 1usize.checked_shl(u32::from(processor.number))?;
                let wanted = GROUP_AFFINITY { Mask: mask, Group: processor.group, Reserved: [0; 3] };
                let mut before = GROUP_AFFINITY::default();
                // SAFETY: the pseudo-handle of this thread; both structures
                // live through the call.
                let held = unsafe { SetThreadGroupAffinity(GetCurrentThread(), &wanted, Some(&mut before)) };
                if !held.as_bool() {
                    return None;
                }
                // Windows moves the thread there before the call returns.
                let named = read_leaf_16();
                // SAFETY: as above, putting back what the thread had.
                let _ = unsafe { SetThreadGroupAffinity(GetCurrentThread(), &before, None) };
                named
            })
            .join()
            .ok()
            .flatten()
    })
}

/// CPUID leaf 16h's maximum on the processor this thread runs on.
#[cfg(target_arch = "x86_64")]
fn read_leaf_16() -> Option<u32> {
    use std::arch::x86_64::__cpuid;
    // CPUID only reads; leaf 0 is always there on x86-64.
    #[allow(unused_unsafe)]
    // SAFETY: CPUID is present on every x86-64 processor and changes nothing.
    let highest = unsafe { __cpuid(0) }.eax;
    if highest < 0x16 {
        return None;
    }
    #[allow(unused_unsafe)]
    // SAFETY: as above; the leaf is within the highest basic leaf.
    let leaf = unsafe { __cpuid(0x16) };
    named_maximum(highest, leaf.ebx)
}

/// No CPUID on this architecture.
#[cfg(not(target_arch = "x86_64"))]
fn read_leaf_16() -> Option<u32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lp(number: u8) -> LogicalProcessor {
        LogicalProcessor { group: 0, number }
    }

    #[test]
    fn cores_come_to_one_group_per_class_from_the_highest_down() {
        // The development laptop as measured: eight cores of class 1 with
        // two threads each, sixteen of class 0 with one.
        let mut cores: Vec<Core> =
            (0..8).map(|core| Core { class: 1, logical_processors: vec![lp(core * 2), lp(core * 2 + 1)] }).collect();
        cores.extend((16..32).map(|number| Core { class: 0, logical_processors: vec![lp(number)] }));
        let groups = groups_of(&cores);
        assert_eq!(groups.len(), 2);
        assert_eq!((groups[0].class, groups[0].cores, groups[0].logical_processors.len()), (1, 8, 16));
        assert_eq!((groups[1].class, groups[1].cores, groups[1].logical_processors.len()), (0, 16, 16));
        assert_eq!(groups[1].logical_processors[0], lp(16));
        assert!(groups_of(&[]).is_empty());
    }

    #[test]
    fn a_mask_names_its_processors_by_bit() {
        assert_eq!(processors_of(1, 0b1010), vec![
            LogicalProcessor { group: 1, number: 1 },
            LogicalProcessor { group: 1, number: 3 }
        ]);
        assert!(processors_of(0, 0).is_empty());
    }

    #[test]
    fn leaf_16h_counts_only_where_it_is_there_and_not_zero() {
        assert_eq!(named_maximum(0x16, 5_400), Some(5_400));
        assert_eq!(named_maximum(0x20, 4_000), Some(4_000));
        assert_eq!(named_maximum(0x15, 5_400), None);
        assert_eq!(named_maximum(0x16, 0), None);
        // Only the low sixteen bits are the frequency.
        assert_eq!(named_maximum(0x16, 0xABCD_0000 | 3_000), Some(3_000));
    }

    /// Reads this machine's groups of cores and prints them. Run by the
    /// lead: `cargo test -p gt-platform core_groups::tests::this_machines_groups -- --ignored --nocapture`.
    #[test]
    #[ignore = "reads this machine's processor"]
    fn this_machines_groups() {
        let groups = core_groups().expect("the cores can be listed");
        for group in &groups {
            let numbers: Vec<String> =
                group.logical_processors.iter().map(|p| format!("{},{}", p.group, p.number)).collect();
            println!("class {}: {} cores, logical processors {}", group.class, group.cores, numbers.join(" "));
        }
        assert!(!groups.is_empty());
    }

    /// Reads CPUID leaf 16h on one logical processor of each class and
    /// prints it. Run by the lead: `cargo test -p gt-platform
    /// core_groups::tests::this_machines_tops -- --ignored --nocapture`.
    #[test]
    #[ignore = "reads this machine's processor"]
    fn this_machines_tops() {
        let groups = core_groups().expect("the cores can be listed");
        for group in &groups {
            let first = group.logical_processors.first().copied().expect("a processor");
            let named = named_maximum_on(first);
            let top = gt_core::cpu_cap::group_top(named);
            println!("class {}: CPUID 16h maximum {named:?} MHz on {},{}; top {top} MHz", group.class, first.group, first.number);
        }
    }
}
