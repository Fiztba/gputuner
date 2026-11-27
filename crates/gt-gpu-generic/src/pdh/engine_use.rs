//! How busy each adapter's engines were, from Windows' own counters alone,
//! for any GPU of any backend ("The idle GPU" in `docs/ARCHITECTURE.md`).
//!
//! The counters are the operating system's bookkeeping of the work it gave
//! each engine: reading them asks nothing of the device. Utilisation is a
//! rate, so it needs two collections: the reader lives across the passes
//! of whoever asks, and the first collection after it was opened measures
//! nothing.

use windows::core::{w, PCWSTR};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhOpenQueryW, PDH_FMT_DOUBLE,
    PDH_HCOUNTER, PDH_HQUERY,
};

use super::busiest_engine_percent;
use super::query::{check, read_array, Value};
use crate::dxgi::Luid;
use crate::GenericError;

/// An open query on the "GPU Engine" utilisation counters of every adapter.
pub struct EngineUse {
    query: PDH_HQUERY,
    engine: PDH_HCOUNTER,
    /// Whether a collection has been made since the query was opened: the
    /// first one has nothing to compare with.
    primed: bool,
}

// SAFETY: PDH query and counter handles are not tied to the thread that
// opened them; `EngineUse` owns them exclusively and every use goes through
// `&mut self`, so moving the owner to another thread is sound.
unsafe impl Send for EngineUse {}

impl EngineUse {
    /// Opens the query. Fails when this machine has no "GPU Engine" counter
    /// set. Read-only.
    pub fn open() -> Result<Self, GenericError> {
        let mut query = PDH_HQUERY::default();
        // SAFETY: a null data source selects live data; `query` is a valid
        // out pointer for the duration of the call.
        check("PdhOpenQueryW", unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) })?;
        let mut engine = PDH_HCOUNTER::default();
        let path = w!(r"\GPU Engine(*)\Utilization Percentage");
        // SAFETY: `query` is open, `path` is a static NUL-terminated wide
        // string and `engine` is a valid out pointer.
        let added = unsafe { PdhAddEnglishCounterW(query, path, 0, &mut engine) };
        if let Err(error) = check("PdhAddEnglishCounterW", added) {
            // SAFETY: `query` was opened above and is closed once, here.
            let _ = unsafe { PdhCloseQuery(query) };
            return Err(error);
        }
        Ok(Self { query, engine, primed: false })
    }

    /// Collects once and returns, for every adapter of `luids` in the same
    /// order, the utilisation of its busiest engine type in percent since
    /// the collection before ([`busiest_engine_percent`]); `None` for an
    /// adapter the counters hold no instance for. `Ok(None)` for the first
    /// collection after the query was opened, which has nothing to compare
    /// with: nothing is known yet.
    pub fn busiest(&mut self, luids: &[Luid]) -> Result<Option<Vec<Option<f64>>>, GenericError> {
        // SAFETY: `self.query` is an open query handle owned by `self`.
        check("PdhCollectQueryData", unsafe { PdhCollectQueryData(self.query) })?;
        if !std::mem::replace(&mut self.primed, true) {
            return Ok(None);
        }
        let items = read_array(self.engine, PDH_FMT_DOUBLE)?;
        let doubles = || {
            items.iter().filter_map(|(name, value)| match value {
                Value::Double(d) => Some((name.as_str(), *d)),
                Value::Large(_) => None,
            })
        };
        Ok(Some(luids.iter().map(|&luid| busiest_engine_percent(doubles(), luid)).collect()))
    }
}

impl Drop for EngineUse {
    fn drop(&mut self) {
        // SAFETY: `self.query` was opened by PdhOpenQueryW and is closed
        // exactly once, here; closing also frees its counter.
        let _ = unsafe { PdhCloseQuery(self.query) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads Windows' own counters for this machine's adapters: the
    /// operating system's bookkeeping, which asks nothing of a device.
    #[test]
    fn the_first_collection_knows_nothing_and_the_second_reads_every_adapter() {
        let Ok(mut counters) = EngineUse::open() else {
            // A machine without the counter set: nothing to read.
            return;
        };
        let adapters = crate::enumerate_adapters().unwrap_or_default();
        let luids: Vec<Luid> = adapters.iter().map(|a| a.luid).collect();
        assert_eq!(counters.busiest(&luids).unwrap(), None);
        std::thread::sleep(std::time::Duration::from_millis(200));
        let read = counters.busiest(&luids).unwrap().expect("known after two collections");
        assert_eq!(read.len(), luids.len());
        for (adapter, percent) in adapters.iter().zip(&read) {
            println!("{}: {percent:?}", adapter.description);
            assert!(percent.is_none_or(|p| (0.0..=100.0).contains(&p)));
        }
        // An adapter that does not exist has no instance: not known, not 0.
        let none = counters.busiest(&[Luid { high: -7, low: 7 }]).unwrap().unwrap();
        assert_eq!(none, vec![None]);
    }
}
