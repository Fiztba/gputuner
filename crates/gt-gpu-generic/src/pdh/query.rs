//! The PDH query behind [`GpuCounters`].

use windows::core::{w, PCWSTR};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW, PDH_FMT, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_FMT_LARGE,
    PDH_HCOUNTER, PDH_HQUERY,
};

use super::{usage_for, GpuUsage};
use crate::dxgi::Luid;
use crate::GenericError;

const PDH_MORE_DATA: u32 = 0x8000_07D2;
const PDH_CSTATUS_VALID_DATA: u32 = 0;
const PDH_CSTATUS_NEW_DATA: u32 = 1;

pub(super) fn check(call: &'static str, status: u32) -> Result<(), GenericError> {
    if status == 0 { Ok(()) } else { Err(GenericError::Pdh { call, status }) }
}

/// An open PDH query on the GPU engine and adapter memory counters.
///
/// Utilisation is a rate: it needs two collections, so the first `sample`
/// shortly after `open` may have no utilisation to report (`None`).
pub struct GpuCounters {
    query: PDH_HQUERY,
    engine: Option<PDH_HCOUNTER>,
    memory: Option<PDH_HCOUNTER>,
}

// SAFETY: PDH query and counter handles are not tied to the thread that
// opened them; `GpuCounters` owns them exclusively and every use goes
// through `&mut self`, so moving the owner to another thread is sound.
unsafe impl Send for GpuCounters {}

pub(super) enum Value {
    Double(f64),
    Large(i64),
}

impl GpuCounters {
    /// Opens the query. A counter set missing on this machine is tolerated
    /// (its value then reads as `None`, never as zero); both missing is an
    /// error.
    pub fn open() -> Result<Self, GenericError> {
        let mut query = PDH_HQUERY::default();
        // SAFETY: a null data source selects live data; `query` is a valid
        // out pointer for the duration of the call.
        check("PdhOpenQueryW", unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) })?;
        let mut this = GpuCounters { query, engine: None, memory: None };
        let engine = this.add(w!(r"\GPU Engine(*)\Utilization Percentage"));
        let memory = this.add(w!(r"\GPU Adapter Memory(*)\Dedicated Usage"));
        if let (Err(e), Err(_)) = (&engine, &memory) {
            return Err(GenericError::Pdh { call: "PdhAddEnglishCounterW", status: pdh_status(e) });
        }
        this.engine = engine.ok();
        this.memory = memory.ok();
        // Prime the rate counter; a failure here surfaces on the first sample.
        // SAFETY: `this.query` is the open query handle created above.
        let _ = unsafe { PdhCollectQueryData(this.query) };
        Ok(this)
    }

    fn add(&self, path: PCWSTR) -> Result<PDH_HCOUNTER, GenericError> {
        let mut counter = PDH_HCOUNTER::default();
        // SAFETY: `self.query` is open, `path` is a static NUL-terminated
        // wide string and `counter` is a valid out pointer.
        let status = unsafe { PdhAddEnglishCounterW(self.query, path, 0, &mut counter) };
        check("PdhAddEnglishCounterW", status).map(|()| counter)
    }

    /// Collects once and returns the usage of every adapter in `luids`,
    /// in the same order.
    pub fn sample(&mut self, luids: &[Luid]) -> Result<Vec<GpuUsage>, GenericError> {
        // SAFETY: `self.query` is an open query handle owned by `self`.
        check("PdhCollectQueryData", unsafe { PdhCollectQueryData(self.query) })?;
        // `None` for a counter set this machine does not have: that is "no
        // data", which must not turn into a reading of zero.
        let engine = self.engine.map(|c| read_array(c, PDH_FMT_DOUBLE)).transpose()?;
        let memory = self.memory.map(|c| read_array(c, PDH_FMT_LARGE)).transpose()?;
        Ok(luids
            .iter()
            .map(|&luid| {
                let engine = engine.as_ref().map(|items| {
                    items.iter().filter_map(|(n, v)| match v {
                        Value::Double(d) => Some((n.as_str(), *d)),
                        Value::Large(_) => None,
                    })
                });
                let memory = memory.as_ref().map(|items| {
                    items.iter().filter_map(|(n, v)| match v {
                        Value::Large(l) => Some((n.as_str(), *l)),
                        Value::Double(_) => None,
                    })
                });
                usage_for(engine, memory, luid)
            })
            .collect())
    }
}

fn pdh_status(e: &GenericError) -> u32 {
    match e {
        GenericError::Pdh { status, .. } | GenericError::Kmt { status, .. } => *status,
        GenericError::Dxgi { hresult, .. } => *hresult,
    }
}

impl Drop for GpuCounters {
    fn drop(&mut self) {
        // SAFETY: `self.query` was opened by PdhOpenQueryW and is closed
        // exactly once, here; closing also frees its counters.
        let _ = unsafe { PdhCloseQuery(self.query) };
    }
}

/// Whether `count` items of `T` fit a buffer of `words` 8-byte words. Pure.
pub(super) fn items_fit<T>(count: u32, words: usize) -> bool {
    let room = words.saturating_mul(8) / std::mem::size_of::<T>().max(1);
    usize::try_from(count).is_ok_and(|count| count <= room)
}

/// Reads every instance of a wildcard counter as (instance name, value).
pub(super) fn read_array(counter: PDH_HCOUNTER, format: PDH_FMT) -> Result<Vec<(String, Value)>, GenericError> {
    const CALL: &str = "PdhGetFormattedCounterArrayW";
    // u64 storage keeps the buffer aligned for PDH_FMT_COUNTERVALUE_ITEM_W.
    let mut buf: Vec<u64> = Vec::new();
    for _ in 0..4 {
        let mut size = (buf.len() * 8) as u32;
        let mut count = 0u32;
        let ptr = if buf.is_empty() {
            None
        } else {
            Some(buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>())
        };
        // SAFETY: `counter` belongs to an open query; `ptr` is either null
        // with size 0 or points at `size` writable, 8-byte aligned bytes.
        let status =
            unsafe { PdhGetFormattedCounterArrayW(counter, format, &mut size, &mut count, ptr) };
        if status == PDH_MORE_DATA {
            // The instance list can grow between calls, so leave headroom.
            buf = vec![0u64; (size as usize).div_ceil(8) + 64];
            continue;
        }
        check(CALL, status)?;
        if buf.is_empty() {
            return Ok(Vec::new());
        }
        // What Windows says it wrote is read from `buf`: it has to fit.
        if !items_fit::<PDH_FMT_COUNTERVALUE_ITEM_W>(count, buf.len()) {
            return Err(GenericError::Pdh { call: CALL, status: PDH_MORE_DATA });
        }
        let mut out = Vec::with_capacity(count as usize);
        // SAFETY: PDH succeeded and wrote `count` items at the start of
        // `buf`, which is aligned, holds at least that many (checked
        // above) and outlives this borrow.
        let items = unsafe {
            std::slice::from_raw_parts(buf.as_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>(), count as usize)
        };
        for item in items {
            let cstatus = item.FmtValue.CStatus;
            if item.szName.is_null()
                || (cstatus != PDH_CSTATUS_VALID_DATA && cstatus != PDH_CSTATUS_NEW_DATA)
            {
                continue;
            }
            // SAFETY: szName points at a NUL-terminated string PDH placed
            // inside `buf`, which is still alive.
            let name = String::from_utf16_lossy(unsafe { item.szName.as_wide() });
            let value = if format == PDH_FMT_DOUBLE {
                // SAFETY: PDH_FMT_DOUBLE was requested, so the union holds a double.
                Value::Double(unsafe { item.FmtValue.Anonymous.doubleValue })
            } else {
                // SAFETY: PDH_FMT_LARGE was requested, so the union holds an i64.
                Value::Large(unsafe { item.FmtValue.Anonymous.largeValue })
            };
            out.push((name, value));
        }
        return Ok(out);
    }
    Err(GenericError::Pdh { call: CALL, status: PDH_MORE_DATA })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Live smoke test: read-only, needs a real GPU and the counter sets.
    #[test]
    #[ignore = "needs GPU performance counters"]
    fn live_sample() {
        let adapters = crate::enumerate_adapters().unwrap();
        let luids: Vec<Luid> = adapters.iter().map(|a| a.luid).collect();
        let mut counters = GpuCounters::open().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(500));
        let usage = counters.sample(&luids).unwrap();
        for (a, u) in adapters.iter().zip(&usage) {
            println!("{a:?}\n  {u:?}");
        }
        assert_eq!(usage.len(), adapters.len());
    }
}
