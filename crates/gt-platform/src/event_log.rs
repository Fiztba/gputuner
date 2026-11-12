//! One error event in the Windows Application event log, so that a trace of
//! why the service stopped exists even when the data folder (and with it
//! the service log) cannot be used.
//!
//! The event source is not registered: that would need a registry key, and
//! this app writes none. Windows then shows the text after a note that the
//! source's message file was not found, which is accepted.
//!
//! References (Microsoft Learn):
//! - `RegisterEventSourceW`: a source name without its own registry key is
//!   logged to the Application log.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-registereventsourcew>
//! - `ReportEventW`: each string is limited to 31,839 characters.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-reporteventw>
//! - `DeregisterEventSource`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-deregistereventsource>

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::System::EventLog::{
    DeregisterEventSource, RegisterEventSourceW, ReportEventW, EVENTLOG_ERROR_TYPE,
};

/// Event identifier of the one kind of event this app reports.
const ERROR_EVENT_ID: u32 = 1;
/// Longest text passed on, in characters; well inside the documented limit
/// for one event string.
const MAX_TEXT_CHARS: usize = 8_000;

/// Writes one error event with `text` to the Windows Application log under
/// the source name `source`. Best effort: when Windows refuses any step,
/// nothing is written and nothing is reported back, because this is called
/// where no better place to report to is left. It changes nothing else.
pub fn report_error(source: &str, text: &str) {
    // NUL would end the string early; an over-long string would be refused.
    let clean: String =
        text.chars().map(|c| if c == '\0' { ' ' } else { c }).take(MAX_TEXT_CHARS).collect();
    let (source, clean) = (HSTRING::from(source), HSTRING::from(clean));
    // SAFETY: `source` is a NUL-terminated string that outlives the call; no
    // server name means this computer.
    let Ok(log) = (unsafe { RegisterEventSourceW(PCWSTR::null(), &source) }) else {
        return;
    };
    let strings = [PCWSTR(clean.as_ptr())];
    // SAFETY: `log` was just opened; `strings` holds one pointer to a
    // NUL-terminated string that outlives the call; no SID and no raw data
    // are passed, with a data size of zero.
    let _ = unsafe {
        ReportEventW(log, EVENTLOG_ERROR_TYPE, 0, ERROR_EVENT_ID, None, 0, Some(&strings), None)
    };
    // SAFETY: `log` is a handle this function opened and closes exactly once.
    let _ = unsafe { DeregisterEventSource(log) };
}
