//! Client of the Windows service control manager: query, create, configure,
//! start, stop and delete one service. Used by the CLI only, so the always-on
//! service does not carry this code.
//!
//! The crate knows nothing about the app's folders or names; the caller
//! passes them in. Everything that changes the machine sits behind the
//! [`ServiceControl`] trait, so the CLI's install steps can be tested against
//! a fake. [`Scm`] is the one implementation that talks to Windows.
//!
//! What is pure (and unit tested without Windows services):
//! - [`quote_program_path`], [`Registration::differences`] and
//!   [`FailureActions::differences`]: comparing a registration with what
//!   install writes;
//! - [`map_code`]: Windows error codes to [`SvcError`];
//! - [`exit_code_name`]: exit codes in words;
//! - [`wait_for_state_with`]: waiting with an absolute deadline, against any
//!   [`ServiceControl`] and any [`Clock`];
//! - the decoding of the buffers Windows fills (module `decode`).
//!
//! The tests of this crate only ever *query* the real service control
//! manager. No test calls a method of [`Scm`] that changes anything.

mod control;
mod decode;
mod diff;
mod error;
mod exit_code;
mod model;
mod scm;
mod wait;

pub use control::ServiceControl;
pub use error::{map_code, SvcError};
pub use exit_code::exit_code_name;
pub use model::{
    quote_program_path, Desired, FailureAction, FailureActions, Registration, StartType, State,
    Status, ERROR_CONTROL_NORMAL, LOCAL_SYSTEM_ACCOUNT, TYPE_INTERACTIVE_FLAG, TYPE_OWN_PROCESS,
};
pub use scm::Scm;
pub use wait::{wait_for_state, wait_for_state_with, Clock, SystemClock};
