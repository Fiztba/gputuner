//! Which run of Windows a journal entry was written in.
//!
//! The values the app applies live in the driver and are gone when Windows
//! restarts. A journal entry records the boot session it was written in so
//! that the log can say whether Windows has restarted since. Recovery never
//! decides from it: it decides from what the hardware holds.
//!
//! A boot session is named by the wall-clock time Windows started, worked
//! out as now minus the interrupt time. Setting the clock moves that time,
//! so two readings of one session can differ; [`BootSession::is_same_as`]
//! allows for small corrections, and a large one reads as another session.
//!
//! Reference (Microsoft Learn): `QueryInterruptTime` "gets the current
//! interrupt-time count", in units of 100 nanoseconds since the system
//! started. Unlike the unbiased count it includes the time the system
//! spends in sleep or hibernation, so the start time it gives does not move
//! when a laptop sleeps.
//! <https://learn.microsoft.com/en-us/windows/win32/api/realtimeapiset/nf-realtimeapiset-queryinterrupttime>

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use windows::Win32::System::WindowsProgramming::QueryInterruptTime;

/// How far two readings of the same session's start may be apart: clock
/// corrections of up to a minute are taken for the same session.
const SAME_SESSION_TOLERANCE_S: u64 = 60;

/// One run of Windows, named by when it started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootSession {
    /// When Windows started, in seconds since the Unix epoch, as the clock
    /// had it when this was read.
    pub started_unix_s: u64,
}

impl BootSession {
    /// The session this process runs in; `None` when the clock reads a time
    /// before Windows could have started. Read-only.
    pub fn current() -> Option<Self> {
        // SAFETY: the call takes no arguments from the caller, writes only
        // to a local the binding owns, and has no failure to report.
        let ticks = unsafe { QueryInterruptTime() };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        Self::from_clock(now, Duration::from_nanos(ticks.saturating_mul(100)))
    }

    /// The session that has been up for `up` when the clock reads `now`
    /// (since the Unix epoch). Pure.
    fn from_clock(now: Duration, up: Duration) -> Option<Self> {
        let started = now.checked_sub(up)?;
        Some(Self { started_unix_s: started.as_secs() })
    }

    /// Whether `other` names the same run of Windows, allowing for a clock
    /// that was corrected a little in between. Pure.
    pub fn is_same_as(&self, other: &Self) -> bool {
        self.started_unix_s.abs_diff(other.started_unix_s) <= SAME_SESSION_TOLERANCE_S
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_session_is_when_windows_started() {
        let at = |now_s, up_s| {
            BootSession::from_clock(Duration::from_secs(now_s), Duration::from_secs(up_s))
        };
        assert_eq!(at(1_762_790_400, 400), Some(BootSession { started_unix_s: 1_762_790_000 }));
        // Later in the same session the answer is the same.
        assert_eq!(at(1_762_800_000, 10_000), at(1_762_790_400, 400));
        // A clock that reads a time before the start gives no answer.
        assert_eq!(at(100, 400), None);
    }

    #[test]
    fn small_clock_corrections_stay_in_the_same_session() {
        let session = BootSession { started_unix_s: 1_762_790_000 };
        assert!(session.is_same_as(&session));
        assert!(session.is_same_as(&BootSession { started_unix_s: 1_762_790_045 }));
        assert!(session.is_same_as(&BootSession { started_unix_s: 1_762_789_940 }));
        assert!(!session.is_same_as(&BootSession { started_unix_s: 1_762_790_061 }));
        assert!(!session.is_same_as(&BootSession { started_unix_s: 1_762_800_000 }));
    }

    #[test]
    fn this_process_runs_in_one_session() {
        let first = BootSession::current().expect("the clock is past the start of Windows");
        let second = BootSession::current().expect("still");
        assert!(first.is_same_as(&second));
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        assert!(first.started_unix_s <= now);
        let json = serde_json::to_string(&first).unwrap();
        assert_eq!(json, format!(r#"{{"started_unix_s":{}}}"#, first.started_unix_s));
    }
}
