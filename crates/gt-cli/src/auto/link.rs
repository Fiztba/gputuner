//! The connection a search goes through.
//!
//! After a reset of the graphics driver the service opens the driver anew
//! and disconnects every client. So a call whose connection is lost is made
//! again on a new one, once a second for up to [`RETRY_LIMIT_S`]. That is
//! safe for each of them: a step that is under way is not begun twice, an
//! end that was said already is answered with what it came to, and a search
//! that has stopped is stopped.

use std::time::Duration;

use gt_ipc::Method;
use serde_json::Value;

use super::run::World;
use crate::source::{CliError, Source};

/// How often a lost call is made again, once a second: as long as the
/// service itself waits for the driver.
pub(crate) const RETRY_LIMIT_S: u32 = 90;

/// The command's own connection at first, then ones the world makes.
pub(crate) struct Link<'s> {
    first: Option<&'s mut dyn Source>,
    fresh: Option<Box<dyn Source>>,
}

/// Whether `error` says that the service was not reached, or is not ready,
/// and may be a moment later.
pub(crate) fn may_pass(error: &CliError) -> bool {
    match error {
        CliError::Pipe(_)
        | CliError::Unsent(_)
        | CliError::ServiceNotRunning
        | CliError::ServiceStarting
        | CliError::ServiceBusy(_) => true,
        CliError::Service { code, .. } => matches!(code.as_str(), "starting" | "unavailable"),
        _ => false,
    }
}

impl<'s> Link<'s> {
    pub(crate) fn new(first: &'s mut dyn Source) -> Self {
        Self { first: Some(first), fresh: None }
    }

    /// The connection in use, or a new one.
    pub(crate) fn source(&mut self, world: &mut dyn World) -> Result<&mut dyn Source, CliError> {
        if self.first.is_none() && self.fresh.is_none() {
            self.fresh = Some(world.connect()?);
        }
        match (&mut self.fresh, &mut self.first) {
            (Some(fresh), _) => Ok(fresh.as_mut()),
            (None, Some(first)) => Ok(&mut **first),
            (None, None) => Err(CliError::ServiceNotRunning),
        }
    }

    /// The connection in use is lost: the next call makes a new one.
    pub(crate) fn stale(&mut self) {
        (self.first, self.fresh) = (None, None);
    }

    /// Calls `method`, again and again while the service cannot be reached.
    pub(crate) fn call(
        &mut self,
        world: &mut dyn World,
        method: Method,
        params: &Value,
    ) -> Result<Value, CliError> {
        let mut tries = 0;
        loop {
            let answer = self.source(world).and_then(|source| source.call(method, params.clone()));
            match answer {
                Err(error) if may_pass(&error) && tries < RETRY_LIMIT_S => {
                    self.stale();
                    tries += 1;
                    world.sleep(Duration::from_secs(1));
                }
                answer => return answer,
            }
        }
    }
}
