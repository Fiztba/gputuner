//! The operations the CLI needs on one service, as a trait, so that the
//! install steps can be tested against a fake.

use crate::error::SvcError;
use crate::model::{Desired, FailureActions, Registration, StartType, Status};

/// Everything the CLI does to one service. [`crate::Scm`] implements it
/// against the real service control manager; the CLI's tests use a fake.
///
/// `query` and `status` only read. Every other method changes the service's
/// registration or state and needs administrator rights.
pub trait ServiceControl {
    /// The registration and the status of the service, or `None` when no
    /// service of that name is installed. Needs no special rights.
    fn query(&self) -> Result<Option<(Registration, Status)>, SvcError>;

    /// The status of the service alone, or `None` when it is not installed.
    /// Needs no special rights.
    fn status(&self) -> Result<Option<Status>, SvcError>;

    /// Finds out, before anything is changed, whether the later steps can
    /// change the service: the service control manager is opened with the
    /// right to create a service, and an existing registration is opened
    /// with every right install and uninstall use and is sent a change that
    /// changes nothing. Fails with [`SvcError::MarkedForDeletion`] when the
    /// registration is waiting to be deleted and with
    /// [`SvcError::AccessDenied`] without the rights. A service that is not
    /// installed is not an error here: nothing stands in the way of
    /// creating it.
    fn probe_changeable(&self) -> Result<(), SvcError>;

    /// Creates the registration, or rewrites an existing one with every
    /// field written and none kept (see [`Desired::registration`]). Returns
    /// `true` when it was created. An existing registration that is not an
    /// own-process service is left alone: [`SvcError::NotOwnProcess`].
    /// Failure actions are cleared, not set; install sets them last with
    /// [`ServiceControl::set_failure_actions`].
    fn create_or_rewrite(&self, desired: &Desired) -> Result<bool, SvcError>;

    /// Changes when the service starts and nothing else. Disabling is the
    /// only way to stop a restart that Windows has already queued.
    fn set_start_type(&self, start_type: StartType) -> Result<(), SvcError>;

    /// Writes the failure actions, or clears them with `None`. Either way a
    /// stored failure command and reboot message are deleted. With
    /// `Some`, `on_error_stop: None` leaves that one setting as it is.
    fn set_failure_actions(&self, actions: Option<&FailureActions>) -> Result<(), SvcError>;

    /// Asks Windows to start the service with `arguments`, which this start
    /// alone gets: none is registered. Returns as soon as the start is
    /// under way, not when the service is running; wait with
    /// [`crate::wait_for_state`].
    fn start(&self, arguments: &[String]) -> Result<(), SvcError>;

    /// Sends a stop request. Returns as soon as it is sent.
    /// [`SvcError::NotRunning`] means the service was stopped already;
    /// [`SvcError::CannotAcceptControl`] means it is starting or stopping
    /// and the request should be repeated after a wait.
    fn request_stop(&self) -> Result<(), SvcError>;

    /// Deletes the registration. Windows only marks it while any program
    /// still has the service open or it is running; `query` afterwards
    /// tells whether it is really gone.
    fn delete(&self) -> Result<(), SvcError>;
}
