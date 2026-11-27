//! How the client slots are shared: at most [`Limits::per_account`]
//! sessions of one account, and at most [`Limits::read_clients`] sessions of
//! clients that hold only `read`, so that the slots beyond those are always
//! left for a client that holds `tune` or more (an administrator who wants
//! to put something back, for one).
//!
//! Both are decided when a session has identified its client, after its
//! first request has been read: Windows tells who the client is no sooner.
//! The account is the user SID of the client's token. Clients whose account
//! is not known (a token offered below the impersonation level, or one that
//! could not be read) count as one account together: otherwise a client
//! could take any number of slots by withholding its token.

use std::collections::HashMap;
use std::sync::{Arc, PoisonError};

use super::{Limits, Sessions};

/// The sessions that have been let in, counted per account and per level.
#[derive(Debug, Default)]
pub struct Admitted {
    /// Sessions per account; `None` is every client whose account is not
    /// known.
    by_account: HashMap<Option<String>, u32>,
    /// Sessions of clients that hold only `read`.
    read: u32,
}

/// Why a session is not let in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Its account already has as many sessions as one account may have.
    /// `known` says whether the account is known.
    Account {
        /// Whether the client's account is known.
        known: bool,
        /// The most one account may have.
        most: u32,
    },
    /// Its client holds only `read`, and the slots for such clients are
    /// taken.
    ReadSlots {
        /// The slots clients holding `read` may take together.
        read: u32,
        /// Every slot of the service.
        total: u32,
    },
}

impl Refusal {
    /// The sentence the client is answered with, as the message of a `busy`
    /// error.
    pub fn message(self) -> String {
        match self {
            Self::Account { known: true, most } => format!(
                "this account already has {most} connections open to the service, the most one \
                 account may have at a time; close one of them and try again"
            ),
            Self::Account { known: false, most } => format!(
                "clients whose account the service cannot read already have {most} connections \
                 open to it, the most they may have together; try again shortly"
            ),
            Self::ReadSlots { read, total } => format!(
                "{read} of the service's {total} client slots are taken by clients that may only \
                 read, and the rest are kept for clients that may change the tuning; try again \
                 shortly"
            ),
        }
    }
}

/// Whether one more session of `account`, whose client holds only `read`
/// when `read_only` is set, may be let in beside those `admitted`. Pure.
pub fn decide(
    admitted: &Admitted,
    account: Option<&str>,
    read_only: bool,
    limits: &Limits,
) -> Result<(), Refusal> {
    let of_account = admitted.by_account.get(&account.map(str::to_owned)).copied().unwrap_or(0);
    if of_account >= limits.per_account {
        return Err(Refusal::Account { known: account.is_some(), most: limits.per_account });
    }
    if read_only && admitted.read >= limits.read_clients {
        return Err(Refusal::ReadSlots { read: limits.read_clients, total: limits.max_clients });
    }
    Ok(())
}

/// A session that was let in; it is counted until this is dropped.
#[derive(Debug)]
pub struct Admission {
    sessions: Arc<Sessions>,
    account: Option<String>,
    read_only: bool,
}

impl Sessions {
    /// Lets one more session of `account` in, when [`decide`] allows it,
    /// and counts it until the returned [`Admission`] is dropped.
    pub(super) fn admit(
        self: &Arc<Self>,
        account: Option<&str>,
        read_only: bool,
        limits: &Limits,
    ) -> Result<Admission, Refusal> {
        let mut admitted = self.admitted.lock().unwrap_or_else(PoisonError::into_inner);
        decide(&admitted, account, read_only, limits)?;
        *admitted.by_account.entry(account.map(str::to_owned)).or_insert(0) += 1;
        if read_only {
            admitted.read += 1;
        }
        Ok(Admission { sessions: Arc::clone(self), account: account.map(str::to_owned), read_only })
    }

    /// How many sessions have been let in and not yet left: in all, and of
    /// clients that hold only `read`.
    #[cfg(test)]
    pub(super) fn admitted(&self) -> (u32, u32) {
        let admitted = self.admitted.lock().unwrap_or_else(PoisonError::into_inner);
        (admitted.by_account.values().sum(), admitted.read)
    }
}

impl Drop for Admission {
    fn drop(&mut self) {
        let mut admitted = self.sessions.admitted.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = admitted.by_account.get_mut(&self.account) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                admitted.by_account.remove(&self.account);
            }
        }
        if self.read_only {
            admitted.read = admitted.read.saturating_sub(1);
        }
    }
}
