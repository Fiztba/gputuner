//! The pace of fresh reads for clients that hold only `read`.
//!
//! Most of what a client reads is answered from memory: the samples, the
//! history, the baselines, the settings. A few methods
//! ask the hardware, the driver's key or the power plan afresh, on the
//! session's own thread ([`reads_afresh`]). Any local user may call them,
//! and without a pace a looping client makes the service do that work as
//! fast as it can ask, beside the sampler that needs the same hardware once
//! a second.
//!
//! So the clients of one account that hold only `read` get
//! [`Limits::fresh_reads_at_once`] such reads at once and one every
//! [`Limits::fresh_read_every`] after that, counted for the account, not the
//! connection: an account's four connections share one pace. A read that
//! comes too soon is **answered late, not refused**: its session waits for
//! its turn, so a client that is merely quick never sees an error. Only when
//! the wait would be longer than [`Limits::fresh_read_wait`] (which takes
//! connections that ask and leave without waiting) is the read answered
//! `busy`, and nothing is counted for it.
//!
//! Clients that hold `tune` or more are not paced: they are trusted with
//! changes to the hardware, each of which costs the service more than any
//! read. Clients whose account is not known share one pace, as they share
//! their slots (`fairness`).

use std::collections::HashMap;
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use gt_ipc::Method;

use super::{Limits, Sessions};

/// Fresh reads the read-only clients of one account get at once.
pub const FRESH_READS_AT_ONCE: u32 = 30;

/// How long each fresh read after those keeps the account from the next.
pub const FRESH_READ_EVERY: Duration = Duration::from_millis(100);

/// The longest a session waits for its turn before its read is answered
/// `busy` instead. Well under the five seconds the clients give a call.
pub const FRESH_READ_WAIT: Duration = Duration::from_secs(2);

/// Whether answering `method` asks the hardware, the driver's key or the
/// power plan afresh on the session's thread, rather than answering from
/// what the service holds in memory. Every method is named, so that a new
/// one cannot be forgotten here. Methods that change something need `tune`
/// or more and are never paced.
pub fn reads_afresh(method: Method) -> bool {
    match method {
        // Each backend is asked with read-only queries for the report.
        Method::GetSystem | Method::GetReport => true,
        // The controls and the power policies are read from the hardware.
        Method::GetControls | Method::GetPowerPolicies => true,
        // The driver's key, the journal and the stored image.
        Method::GetOverride | Method::PlanOverride => true,
        // The power plan.
        Method::GetCpuCap => true,
        // From memory.
        Method::Hello
        // Since P54-R2 the budget's state is memory only, on or off: the
        // measured total is the newest pass's, and no GPU is read for it.
        | Method::GetBudget
        | Method::GetTest
        | Method::GetSearch
        | Method::GetFrames
        | Method::GetBaseline
        | Method::GetTelemetry
        | Method::GetHistory
        | Method::GetTrend
        | Method::GetSystemHistory
        | Method::Subscribe
        | Method::Unsubscribe
        | Method::GetSettings
        | Method::GetTuningState
        | Method::ListProfiles => false,
        // Changes: refused to a client that holds only `read` before the
        // pace is looked at.
        Method::SetAdapterRating
        | Method::Apply
        | Method::Revert
        | Method::PutProfile
        | Method::DeleteProfile
        | Method::Keep
        | Method::PutFirmwareImage
        | Method::ReadFirmwareImage
        | Method::ApplyOverride
        | Method::RemoveOverride
        | Method::KeepOverride
        | Method::RemoveForeignOverride
        | Method::ReloadDriver
        | Method::SetCpuCap
        | Method::ClearCpuCap
        | Method::StartCalibration
        | Method::CancelCalibration
        | Method::SetSystemReserve
        | Method::SetBudgetEnabled
        | Method::SetTotalDrawLimit
        | Method::StartTest
        | Method::ReportTest
        | Method::SwitchTest
        | Method::EndTest
        | Method::CancelTest
        | Method::StartSearch
        | Method::NextSearchStep
        | Method::CancelSearch
        | Method::DiscardSearch => false,
    }
}

/// When a fresh read may be answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    /// Now.
    Now,
    /// After this long: the session waits, then answers.
    After(Duration),
    /// Not at all: the wait would be longer than the service lets a session
    /// wait. Nothing was counted for this read.
    Refused,
}

/// The paces of the accounts that have asked lately.
#[derive(Debug, Default)]
pub struct Paced {
    /// Per account, the moment up to which its fresh reads so far keep it
    /// busy: each read moves it on by [`Limits::fresh_read_every`]. `None`
    /// is every client whose account is not known.
    busy_until: HashMap<Option<String>, Instant>,
}

/// Decides the turn of one more fresh read at `now` for an account whose
/// reads so far keep it busy until `busy_until`, and returns with it the
/// new `busy_until` (unchanged when the read is refused). Pure.
///
/// The account may be ahead of the clock by `at_once - 1` reads without
/// waiting, which is what lets `at_once` reads through at once; a read
/// beyond that waits until it is no further ahead than that.
pub fn decide(
    busy_until: Option<Instant>,
    now: Instant,
    limits: &Limits,
) -> (Turn, Option<Instant>) {
    let every = limits.fresh_read_every;
    let from = busy_until.map_or(now, |until| until.max(now));
    let ahead = from.saturating_duration_since(now);
    let allowed = every.saturating_mul(limits.fresh_reads_at_once.saturating_sub(1));
    let wait = ahead.saturating_sub(allowed);
    if wait > limits.fresh_read_wait {
        return (Turn::Refused, busy_until);
    }
    let turn = if wait.is_zero() { Turn::Now } else { Turn::After(wait) };
    (turn, Some(from + every))
}

/// The sentence a read that is not answered is refused with, as the message
/// of a `busy` error.
pub fn refusal(limits: &Limits) -> String {
    format!(
        "clients of this account that may only read have asked the service for fresh readings of \
         the hardware faster than it gives them (one every {} ms after the first {}); try again \
         in a few seconds",
        limits.fresh_read_every.as_millis(),
        limits.fresh_reads_at_once
    )
}

/// The log's line for a fresh read of `method`, asked by `who`, that was
/// answered late or refused. Pure.
pub fn log_line(method: Method, who: &str, turn: Turn, limits: &Limits) -> String {
    let what = match turn {
        Turn::Now => "answered at once".to_owned(),
        Turn::After(wait) => format!("answered {} ms late", wait.as_millis()),
        Turn::Refused => "answered `busy`".to_owned(),
    };
    format!(
        "a fresh read of the hardware ({}) asked by {who} was {what}: the clients of one \
         account that may only read get {} such reads at once and one every {} ms after that",
        method.name(),
        limits.fresh_reads_at_once,
        limits.fresh_read_every.as_millis()
    )
}

impl Sessions {
    /// Takes the turn of one more fresh read of `account`'s read-only
    /// clients at `now` ([`decide`]), and counts it unless it is refused.
    pub(super) fn fresh_read(&self, account: Option<&str>, now: Instant, limits: &Limits) -> Turn {
        let mut paced = self.paced.lock().unwrap_or_else(PoisonError::into_inner);
        // An account that is no longer ahead of the clock has no pace to
        // remember: the map holds only accounts that asked a moment ago.
        paced.busy_until.retain(|_, until| *until > now);
        let key = account.map(str::to_owned);
        let (turn, busy_until) = decide(paced.busy_until.get(&key).copied(), now, limits);
        if let Some(until) = busy_until {
            paced.busy_until.insert(key, until);
        }
        turn
    }

    /// How many accounts have a pace remembered.
    #[cfg(test)]
    pub(super) fn paced_accounts(&self) -> usize {
        self.paced.lock().unwrap_or_else(PoisonError::into_inner).busy_until.len()
    }
}
