//! The performance-counter queries behind [`super::EnergyMeter`]. Read-only.
//!
//! References (Microsoft Learn):
//! - `PdhOpenQueryW`, `PdhAddEnglishCounterW` (the counter path in English,
//!   whatever the language of Windows), `PdhCollectQueryData`,
//!   `PdhGetFormattedCounterValue`, `PdhGetRawCounterArrayW` and
//!   `PdhCloseQuery` (pdh.h).
//!   <https://learn.microsoft.com/en-us/windows/win32/api/pdh/>
//! - `PdhGetFormattedCounterValue`: the format flag `PDH_FMT_NOSCALE`
//!   (`0x00001000`) "Do not apply the counter's default scaling factor".
//!   <https://learn.microsoft.com/en-us/windows/win32/api/pdh/nf-pdh-pdhgetformattedcountervalue>
//! - Checking PDH data for validity: a value is usable when its `CStatus` is
//!   `PDH_CSTATUS_VALID_DATA` or `PDH_CSTATUS_NEW_DATA`.
//!   <https://learn.microsoft.com/en-us/windows/win32/perfctrs/checking-pdh-interface-return-values>

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterValue,
    PdhGetRawCounterArrayW, PdhOpenQueryW, PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_NO_COUNTER,
    PDH_CSTATUS_NO_OBJECT, PDH_CSTATUS_VALID_DATA, PDH_FMT, PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE,
    PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PDH_RAW_COUNTER_ITEM_W,
};

use super::COUNTER_SET;

/// `PDH_FMT_NOSCALE` from pdh.h, which the `windows` crate does not bind.
const PDH_FMT_NOSCALE: u32 = 0x0000_1000;

/// The counter read, in the set's English names.
const POWER_COUNTER: &str = "Power";

/// The reason, in a sentence, for a PDH call that failed while opening.
///
/// A machine without the counter set is told which Windows has it: the app
/// supports Windows 10 and 11 (owner, 2026-11-26), and the set came with
/// Windows 11's own processor driver, so on Windows 10 this is the usual
/// answer and not a fault of the machine. The Windows it runs on is not
/// looked up: the sentence says what is usual, not what this machine is.
pub(super) fn open_failure(status: u32) -> String {
    if status == PDH_CSTATUS_NO_OBJECT || status == PDH_CSTATUS_NO_COUNTER {
        format!(
            "this machine has no \"{COUNTER_SET}\" performance counters with a \
             \"{POWER_COUNTER}\" counter, so the CPU package's draw cannot be read \
             (Windows 11 provides them on most machines; Windows 10 usually does not)"
        )
    } else {
        format!(
            "Windows' \"{COUNTER_SET}\" performance counters could not be opened \
             (PDH status 0x{status:08X}), so the CPU package's draw cannot be read"
        )
    }
}

/// An open PDH query, closed when dropped.
struct QueryHandle(PDH_HQUERY);

impl QueryHandle {
    fn open() -> Result<Self, String> {
        let mut query = PDH_HQUERY::default();
        // SAFETY: a null data source selects live data; `query` is a valid
        // out pointer for the duration of the call.
        let status = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) };
        if status != 0 {
            return Err(open_failure(status));
        }
        Ok(Self(query))
    }

    /// Adds the counter at the English `path` to this query.
    fn add(&self, path: &str) -> Result<PDH_HCOUNTER, String> {
        let path = HSTRING::from(path);
        let mut counter = PDH_HCOUNTER::default();
        // SAFETY: `self.0` is an open query; `path` is a NUL-terminated wide
        // string that lives until the call returns; `counter` is a valid out
        // pointer.
        let status = unsafe { PdhAddEnglishCounterW(self.0, &path, 0, &mut counter) };
        if status != 0 {
            return Err(open_failure(status));
        }
        Ok(counter)
    }

    /// Collects one sample of every counter of the query. True on success.
    fn collect(&self) -> bool {
        // SAFETY: `self.0` is an open query handle owned by `self`.
        unsafe { PdhCollectQueryData(self.0) == 0 }
    }
}

impl Drop for QueryHandle {
    fn drop(&mut self) {
        // SAFETY: `self.0` was opened by PdhOpenQueryW and is closed exactly
        // once, here; closing also frees its counters.
        let _ = unsafe { PdhCloseQuery(self.0) };
    }
}

/// The names of the counter set's instances that have a `Power` counter,
/// from one collection of a wildcard counter. Only reads.
pub(super) fn instance_names() -> Result<Vec<String>, String> {
    let query = QueryHandle::open()?;
    let counter = query.add(&format!(r"\{COUNTER_SET}(*)\{POWER_COUNTER}"))?;
    if !query.collect() {
        return Err(format!(
            "Windows' \"{COUNTER_SET}\" performance counters could not be collected, so the CPU \
             package's draw cannot be read"
        ));
    }
    raw_names(counter)
}

/// The instance names of a wildcard counter after a collection.
fn raw_names(counter: PDH_HCOUNTER) -> Result<Vec<String>, String> {
    // u64 storage keeps the buffer aligned for PDH_RAW_COUNTER_ITEM_W.
    let mut buf: Vec<u64> = Vec::new();
    for _ in 0..4 {
        let mut size = u32::try_from(buf.len() * 8).unwrap_or(u32::MAX);
        let mut count = 0u32;
        let ptr = if buf.is_empty() {
            None
        } else {
            Some(buf.as_mut_ptr().cast::<PDH_RAW_COUNTER_ITEM_W>())
        };
        // SAFETY: `counter` belongs to an open query; `ptr` is either null
        // with size 0 or points at `size` writable, 8-byte aligned bytes.
        let status = unsafe { PdhGetRawCounterArrayW(counter, &mut size, &mut count, ptr) };
        if status == PDH_MORE_DATA {
            // The instance list can grow between calls, so leave headroom.
            buf = vec![0u64; (size as usize).div_ceil(8) + 64];
            continue;
        }
        if status != 0 {
            return Err(format!(
                "the instances of Windows' \"{COUNTER_SET}\" performance counters could not be \
                 listed (PDH status 0x{status:08X}), so the CPU package's draw cannot be read"
            ));
        }
        if buf.is_empty() {
            return Ok(Vec::new());
        }
        // What Windows says it wrote is read from `buf`: it has to fit.
        let room = buf.len().saturating_mul(8) / std::mem::size_of::<PDH_RAW_COUNTER_ITEM_W>();
        if usize::try_from(count).map_or(true, |count| count > room) {
            return Err(format!(
                "Windows listed {count} instances of its \"{COUNTER_SET}\" performance counters \
                 into a buffer that holds {room}, so the CPU package's draw cannot be read"
            ));
        }
        // SAFETY: PDH succeeded and wrote `count` items at the start of
        // `buf`, which is aligned, holds at least that many (checked
        // above) and outlives this borrow.
        let items = unsafe {
            std::slice::from_raw_parts(
                buf.as_ptr().cast::<PDH_RAW_COUNTER_ITEM_W>(),
                count as usize,
            )
        };
        let names = items
            .iter()
            .filter(|item| !item.szName.is_null())
            // SAFETY: szName points at a NUL-terminated string PDH placed
            // inside `buf`, which is still alive.
            .map(|item| String::from_utf16_lossy(unsafe { item.szName.as_wide() }))
            .collect();
        return Ok(names);
    }
    Err(format!(
        "the instances of Windows' \"{COUNTER_SET}\" performance counters kept changing while \
         they were listed, so the CPU package's draw cannot be read"
    ))
}

/// A query on the `Power` counter of each package instance.
pub(super) struct Query {
    handle: QueryHandle,
    counters: Vec<PDH_HCOUNTER>,
}

// SAFETY: PDH query and counter handles are not tied to the thread that
// opened them; `Query` owns them exclusively and every use that collects
// goes through `&mut EnergyMeter`, so moving the owner to another thread is
// sound.
unsafe impl Send for Query {}

impl Query {
    /// Opens a query with one `Power` counter per instance in `packages`.
    pub(super) fn open(packages: &[String]) -> Result<Self, String> {
        let handle = QueryHandle::open()?;
        let counters = packages
            .iter()
            .map(|name| handle.add(&format!(r"\{COUNTER_SET}({name})\{POWER_COUNTER}")))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self { handle, counters })
    }

    /// Collects one sample of every package's counter. True on success.
    pub(super) fn collect(&self) -> bool {
        self.handle.collect()
    }

    /// Each package's value from the last two collections, in the
    /// counter's own unit, or `None` for a counter that reports an error.
    pub(super) fn values(&self) -> impl Iterator<Item = Option<f64>> + '_ {
        self.counters.iter().map(|&counter| formatted(counter))
    }
}

/// One counter's value as a double with no display scale applied.
fn formatted(counter: PDH_HCOUNTER) -> Option<f64> {
    let mut value = PDH_FMT_COUNTERVALUE::default();
    let format = PDH_FMT(PDH_FMT_DOUBLE.0 | PDH_FMT_NOSCALE);
    // SAFETY: `counter` belongs to an open query owned by the caller;
    // `value` is a valid out pointer and the type out pointer is null,
    // which the call allows.
    let status = unsafe { PdhGetFormattedCounterValue(counter, format, None, &mut value) };
    if status != 0
        || (value.CStatus != PDH_CSTATUS_VALID_DATA && value.CStatus != PDH_CSTATUS_NEW_DATA)
    {
        return None;
    }
    // SAFETY: PDH_FMT_DOUBLE was requested and the call succeeded, so the
    // union holds a double.
    Some(unsafe { value.Anonymous.doubleValue })
}
