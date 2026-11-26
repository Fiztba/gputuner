//! How busy the machine's logical processors are, from Windows' own
//! performance counters, for the check that a calibration's load reached
//! every processor (`docs/ARCHITECTURE.md`, "The calibration"). Only reads;
//! needs no rights.
//!
//! The counter read is `\Processor Information(_Total)\% Processor Time`:
//! Microsoft documents `% Processor Time` as the share of elapsed time the
//! processors spent running a thread other than the idle thread, which is
//! exactly "how much of the logical processors' time was busy", whatever
//! speed they ran at. `% Processor Utility` was not taken: it is scaled by
//! the frequency against the nominal one, so under the cap on the
//! processor's frequency a machine whose every processor is busy reads far
//! below 100 %, and the check would refuse a good load. The `Processor
//! Information` set is used rather than `Processor`, because it covers
//! every processor group of a machine with more than 64.
//!
//! References (Microsoft Learn): `PdhOpenQueryW`, `PdhAddEnglishCounterW`,
//! `PdhCollectQueryData`, `PdhGetFormattedCounterValue`, `PdhCloseQuery`;
//! "Checking PDH Interface Return Values".

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterValue,
    PdhOpenQueryW, PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE,
    PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY,
};

/// The counter's path, in English, which Windows accepts on a Windows in
/// any language.
pub const BUSY_COUNTER: &str = r"\Processor Information(_Total)\% Processor Time";

/// An open reading of how busy the logical processors are.
pub struct ProcessorBusy {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
    /// Whether a collection has been made since opening.
    primed: bool,
}

// SAFETY: PDH query and counter handles are not tied to the thread that
// opened them; `ProcessorBusy` owns them exclusively, and every collection
// goes through `&mut self`, so moving the owner to another thread is sound.
unsafe impl Send for ProcessorBusy {}

impl ProcessorBusy {
    /// Opens the counter. An error is the reason, in a sentence.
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
        let path = HSTRING::from(BUSY_COUNTER);
        let mut counter = PDH_HCOUNTER::default();
        // SAFETY: `query` is open; `path` is a NUL-terminated wide string
        // alive until the call returns; `counter` is a valid out pointer.
        let status = unsafe { PdhAddEnglishCounterW(query, &path, 0, &mut counter) };
        if status != 0 {
            // SAFETY: `query` was opened above and is closed once, here.
            let _ = unsafe { PdhCloseQuery(query) };
            return Err(format!(
                "Windows' counter {BUSY_COUNTER} could not be opened (PDH status 0x{status:08X})"
            ));
        }
        Ok(Self { query, counter, primed: false })
    }

    /// How busy the logical processors were since the reading before, in
    /// percent of their time (0 to 100). `None` for the first reading after
    /// opening, which has nothing to compare with, and for a reading that
    /// failed.
    pub fn busy_percent(&mut self) -> Option<f64> {
        // SAFETY: `self.query` is an open query owned by `self`.
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return None;
        }
        if !self.primed {
            self.primed = true;
            return None;
        }
        let mut value = PDH_FMT_COUNTERVALUE::default();
        // SAFETY: `self.counter` belongs to the open query; `value` is a
        // valid out pointer and the type out pointer may be null.
        let status =
            unsafe { PdhGetFormattedCounterValue(self.counter, PDH_FMT_DOUBLE, None, &mut value) };
        if status != 0
            || (value.CStatus != PDH_CSTATUS_VALID_DATA && value.CStatus != PDH_CSTATUS_NEW_DATA)
        {
            return None;
        }
        // SAFETY: a double was asked for and the call succeeded.
        let percent = unsafe { value.Anonymous.doubleValue };
        (percent.is_finite() && (0.0..=100.0).contains(&percent)).then_some(percent)
    }
}

impl Drop for ProcessorBusy {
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
    fn the_counter_opens_and_reads_a_share_after_its_first_collection() {
        // Only reads; nothing is made busy.
        let mut busy = ProcessorBusy::open().expect("the processor counters open");
        assert_eq!(busy.busy_percent(), None, "the first reading has nothing to compare with");
        // On a nearly idle machine a single short interval can give a value
        // Windows will not format (seen on the development laptop, about
        // one reading in three at 200 ms); a failed reading is `None`, and
        // one of several must come.
        let percent = (0..10)
            .find_map(|_| {
                std::thread::sleep(std::time::Duration::from_millis(200));
                busy.busy_percent()
            })
            .expect("a reading within two seconds");
        assert!((0.0..=100.0).contains(&percent), "{percent}");
    }
}
