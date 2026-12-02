//! The record that this app began a reload of the graphics driver, kept in
//! the override journal ([`super::OverrideJournal::reload`]).

use serde::{Deserialize, Serialize};

/// What a reload of the graphics driver that this app began is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReloadPurpose {
    /// To load the values this app wrote: the journal was `written`.
    Load,
    /// To let go of values this app deleted, or of what the driver loaded
    /// from them: the override was `removal_pending`, or this app's check
    /// after a reload found something unplanned.
    Unload,
}

impl ReloadPurpose {
    /// The purpose in the words of a log line.
    pub fn words(self) -> &'static str {
        match self {
            Self::Load => "to load the values GPUTuner wrote",
            Self::Unload => "to let go of the values GPUTuner deleted",
        }
    }
}

/// The record that this app began a reload of the graphics driver: a
/// restart of the display adapter ("Without a restart of Windows" in
/// `docs/ARCHITECTURE.md`). It is written and flushed before the backends
/// close and before Windows is asked anything. It is taken back when no
/// restart was made, and closed by the engine that the adapter's return
/// brings, from what the driver reports. For a load whose check passed it
/// stays in progress for two minutes, the boot guard's record of the first
/// run under the values ([`ReloadRecord::checked_at_unix_s`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReloadRecord {
    /// When it began, in seconds since the Unix epoch.
    pub begun_at_unix_s: u64,
    /// The run of Windows it began in, when it could be told.
    pub boot_session: Option<u64>,
    /// Which restart of the adapter this is for the request: 1, or 2 for
    /// the one more restart after a reload that went wrong. A request never
    /// causes more than two.
    pub attempt: u32,
    /// What it is for.
    pub purpose: ReloadPurpose,
    /// The account of the client that asked.
    pub who: String,
    /// The process of the service that began it ([`process_token`]): a
    /// record found by another process means the reload did not end in an
    /// orderly way.
    pub process: u64,
    /// When the check after the reload passed, for a load: the record then
    /// stays in progress for two minutes with the GPU answering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at_unix_s: Option<u64>,
    /// How the restart of the display adapter is known to have happened,
    /// in a sentence: Windows answered that it restarted the device, or the
    /// service's watch over the adapters saw that device stop, go or arrive
    /// after Windows was asked ([`crate::Engine::reload_restarted`]).
    /// `None` while that is not known: a check that then finds every
    /// touched maximum at its factory value makes no verdict, because the
    /// driver may never have reloaded (brief P46-F, finding 1).
    ///
    /// A record of an earlier build has no such field and reads `None`,
    /// "not known": that build recorded no evidence. It changes no decision
    /// in practice: such a record is always found by another process of the
    /// service (the one the upgrade started), and a load's record from
    /// another process has the values deleted at start before any check is
    /// made (step 4 of [`crate::ceiling::at_start`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restarted: Option<String>,
}

impl ReloadRecord {
    /// Whether the reload is under way: begun, and the driver's load not
    /// yet looked at.
    pub fn under_way(&self) -> bool {
        self.checked_at_unix_s.is_none()
    }

    /// Whether this record was written by another process of the service
    /// than this one.
    pub fn from_another_process(&self) -> bool {
        self.process != process_token()
    }
}

/// A number that tells this process of the service from every other one,
/// the same for every call in it. Pure but for the clock read once.
pub fn process_token() -> u64 {
    static TOKEN: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *TOKEN.get_or_init(|| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        // The low bits of the time, mixed with the process id: a process
        // id alone is reused by Windows.
        let low = u64::try_from(nanos & u128::from(u64::MAX)).unwrap_or(0);
        low ^ (u64::from(std::process::id()) << 32) | 1
    })
}
