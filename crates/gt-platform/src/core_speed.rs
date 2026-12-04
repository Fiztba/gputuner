//! The speed each logical processor runs at, from Windows' counter
//! `\Processor Information(*)\Actual Frequency`, in MHz
//! (`docs/ARCHITECTURE.md`, "CPU limits, one for each group of cores", rule
//! 20). Only reads; needs no rights.
//!
//! There is one instance for each logical processor, named
//! `<group>,<number>`, and `_Total` instances (`_Total` and `<group>,_Total`)
//! that are skipped. On the development laptop it read 3000 exactly under a
//! limit of 3000 MHz; `% Processor Performance` times `Processor Frequency`
//! read the efficiency cores a quarter too low and is not used. Where the
//! counter does not exist there is no reading, never an estimate.
//!
//! References (Microsoft Learn): `PdhOpenQueryW`, `PdhAddEnglishCounterW`,
//! `PdhCollectQueryData`, `PdhGetFormattedCounterArrayW`, `PdhCloseQuery`;
//! "Checking PDH Interface Return Values".

use gt_core::cpu_cap::{LogicalProcessor, CPU_CAP_SANITY_MHZ};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW, PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT, PDH_FMT_COUNTERVALUE_ITEM_W,
    PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
};

/// The counter's path, in English, which Windows accepts on a Windows in
/// any language.
pub const SPEED_COUNTER: &str = r"\Processor Information(*)\Actual Frequency";

/// `PDH_FMT_NOSCALE` from pdh.h, which the `windows` crate does not bind.
const PDH_FMT_NOSCALE: u32 = 0x0000_1000;

/// The logical processor an instance names: `0,5` is processor 5 of group
/// 0. `None` for a `_Total` instance and anything else. Pure.
pub fn instance_processor(name: &str) -> Option<LogicalProcessor> {
    let (group, number) = name.trim().split_once(',')?;
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    if !digits(group) || !digits(number) {
        return None;
    }
    Some(LogicalProcessor { group: group.parse().ok()?, number: number.parse().ok()? })
}

/// One instance's value in whole MHz, or `None` when it is no speed: not a
/// finite number, not above 0, or above the sanity bound. Pure.
pub fn speed_mhz(value: f64) -> Option<u32> {
    if !value.is_finite() || value <= 0.0 || value > f64::from(CPU_CAP_SANITY_MHZ) {
        return None;
    }
    let rounded = value.round();
    (rounded >= 1.0).then(|| rounded as u32)
}

/// An open reading of the logical processors' speeds, closed when dropped.
pub struct CoreSpeeds {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}

// SAFETY: PDH query and counter handles are not tied to the thread that
// opened them; `CoreSpeeds` owns them exclusively and every collection goes
// through `&mut self`, so moving the owner to another thread is sound.
unsafe impl Send for CoreSpeeds {}

impl CoreSpeeds {
    /// Opens the counter. An error is the reason, in a sentence: on a
    /// Windows without it there is no reading.
    pub fn open() -> Result<Self, String> {
        let mut query = PDH_HQUERY::default();
        // SAFETY: a null data source selects live data; `query` is a valid
        // out pointer for the duration of the call.
        let status = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) };
        if status != 0 {
            return Err(format!(
                "Windows' processor counters could not be opened (PDH status 0x{status:08X})"
            ));
        }
        let path = HSTRING::from(SPEED_COUNTER);
        let mut counter = PDH_HCOUNTER::default();
        // SAFETY: `query` is open; `path` is a NUL-terminated wide string
        // alive until the call returns; `counter` is a valid out pointer.
        let status = unsafe { PdhAddEnglishCounterW(query, &path, 0, &mut counter) };
        if status != 0 {
            // SAFETY: `query` was opened above and is closed once, here.
            let _ = unsafe { PdhCloseQuery(query) };
            return Err(format!(
                "Windows has no counter {SPEED_COUNTER} here (PDH status 0x{status:08X})"
            ));
        }
        Ok(Self { query, counter })
    }

    /// One reading: each logical processor's speed in MHz. `None` when the
    /// reading could not be made or gave no speed at all.
    pub fn read(&mut self) -> Option<Vec<(LogicalProcessor, u32)>> {
        // SAFETY: `self.query` is an open query owned by `self`.
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return None;
        }
        let read = self.items()?;
        (!read.is_empty()).then_some(read)
    }

    /// The counter's instances after a collection, each with its speed.
    fn items(&self) -> Option<Vec<(LogicalProcessor, u32)>> {
        let format = PDH_FMT(PDH_FMT_DOUBLE.0 | PDH_FMT_NOSCALE);
        // u64 storage keeps the buffer aligned for the items.
        let mut buf: Vec<u64> = Vec::new();
        for _ in 0..4 {
            let mut size = u32::try_from(buf.len() * 8).unwrap_or(u32::MAX);
            let mut count = 0u32;
            let ptr = if buf.is_empty() {
                None
            } else {
                Some(buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>())
            };
            // SAFETY: the counter belongs to the open query; `ptr` is null
            // with a size of 0, or points at `size` writable aligned bytes.
            let status = unsafe {
                PdhGetFormattedCounterArrayW(self.counter, format, &mut size, &mut count, ptr)
            };
            if status == PDH_MORE_DATA {
                buf = vec![0u64; (size as usize).div_ceil(8) + 64];
                continue;
            }
            if status != 0 || buf.is_empty() {
                return None;
            }
            let room = buf.len().saturating_mul(8) / std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            let count = usize::try_from(count).ok().filter(|&count| count <= room)?;
            // SAFETY: PDH succeeded and wrote `count` items at the start of
            // `buf`, which is aligned, holds that many (checked) and lives on.
            let items = unsafe {
                std::slice::from_raw_parts(buf.as_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>(), count)
            };
            let read = items
                .iter()
                .filter(|item| {
                    !item.szName.is_null()
                        && (item.FmtValue.CStatus == PDH_CSTATUS_VALID_DATA
                            || item.FmtValue.CStatus == PDH_CSTATUS_NEW_DATA)
                })
                .filter_map(|item| {
                    // SAFETY: szName points at a NUL-terminated string PDH
                    // placed inside `buf`, which is still alive.
                    let name = String::from_utf16_lossy(unsafe { item.szName.as_wide() });
                    // SAFETY: a double was asked for and the item is valid.
                    let value = unsafe { item.FmtValue.Anonymous.doubleValue };
                    Some((instance_processor(&name)?, speed_mhz(value)?))
                })
                .collect();
            return Some(read);
        }
        None
    }
}

impl Drop for CoreSpeeds {
    fn drop(&mut self) {
        // SAFETY: the query was opened by `open` and is closed exactly once,
        // here; closing also frees its counter.
        let _ = unsafe { PdhCloseQuery(self.query) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_instance_names_its_group_and_number_and_totals_are_skipped() {
        assert_eq!(instance_processor("0,5"), Some(LogicalProcessor { group: 0, number: 5 }));
        assert_eq!(instance_processor("1,63"), Some(LogicalProcessor { group: 1, number: 63 }));
        for skipped in ["_Total", "0,_Total", "", "0", ",1", "a,b", "0,300"] {
            assert_eq!(instance_processor(skipped), None, "{skipped:?}");
        }
    }

    #[test]
    fn a_value_is_a_speed_only_within_bounds() {
        assert_eq!(speed_mhz(3_000.0), Some(3_000));
        assert_eq!(speed_mhz(4_372.6), Some(4_373));
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY, 20_001.0] {
            assert_eq!(speed_mhz(bad), None, "{bad}");
        }
    }

    /// One reading of this machine's speeds, printed. Run by the lead:
    /// `cargo test -p gt-platform core_speed::tests::this_machines_speeds -- --ignored --nocapture`.
    #[test]
    #[ignore = "reads this machine's performance counter"]
    fn this_machines_speeds() {
        let mut speeds = CoreSpeeds::open().expect("the counter opens");
        let mut read = speeds.read();
        if read.is_none() {
            // A first collection of a counter that averages has nothing to
            // compare with.
            std::thread::sleep(std::time::Duration::from_millis(500));
            read = speeds.read();
        }
        let read = read.expect("a reading");
        for (processor, mhz) in &read {
            println!("{},{}: {mhz} MHz", processor.group, processor.number);
        }
        assert!(!read.is_empty());
    }
}
