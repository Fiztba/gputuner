//! The fake service control manager: one registration held in memory, with
//! switches for what the service does when it is started, stopped or
//! deleted, and for an operation that fails.

use std::cell::{Cell, RefCell};
use std::path::Path;

use gt_svcctl::{
    Desired, FailureActions, Registration, ServiceControl, StartType, State, Status, SvcError,
};

use super::super::env::{desired, wanted_failure_actions};
use super::{Events, NEW_PID};

/// A status in `state`, with `pid` where Windows would report one.
pub fn status(state: State, pid: Option<u32>) -> Status {
    Status {
        state,
        process_id: pid.filter(|_| state.process_id_is_valid()),
        pending_process_id: pid.filter(|_| !state.process_id_is_valid() && state != State::Stopped),
        win32_exit_code: 0,
        service_exit_code: 0,
        checkpoint: 0,
        wait_hint_ms: 0,
    }
}

/// What the fake service does when it is started.
#[derive(Debug, Clone, Copy)]
pub enum OnStart {
    /// It runs, in the process [`NEW_PID`].
    Runs,
    /// It stops again at once with these exit codes.
    StopsAgain { win32: u32, service: u32 },
    /// It stays in "start pending" for ever.
    Hangs,
}

/// What the fake service does when it is told to stop.
#[derive(Debug, Clone, Copy)]
pub enum OnStop {
    /// It is stopped at once.
    Stops,
    /// It reports "stop pending" for this many looks, then "stopped".
    StopsAfter(u32),
    /// It stays in "stop pending" for ever.
    Never,
}

/// A service control manager that holds one registration in memory.
pub struct FakeControl {
    events: Events,
    /// The registration and status; `None` when not installed.
    pub service: RefCell<Option<(Registration, Status)>>,
    /// What `probe_changeable` answers.
    pub probe: RefCell<Result<(), SvcError>>,
    /// An operation, by name, that fails with this error.
    pub fail: RefCell<Option<(&'static str, SvcError)>>,
    pub on_start: Cell<OnStart>,
    pub on_stop: Cell<OnStop>,
    /// Whether `delete` only marks the service, as when another program
    /// still has it open.
    pub delete_only_marks: Cell<bool>,
    /// Something that happens on the machine while the registration is
    /// being deleted (another administrator at work, for example).
    pub during_delete: RefCell<Option<Box<dyn Fn()>>>,
    /// What the service does on the machine as it is asked to stop (it
    /// writes what it holds in memory into its data folder, for example).
    pub during_stop: RefCell<Option<Box<dyn Fn()>>>,
    /// How many times a start of the stopped service is still answered
    /// "already running", as while the process it ran in has not ended.
    pub start_refusals: Cell<u32>,
    pending_looks: Cell<u32>,
}

impl FakeControl {
    pub fn new(events: Events) -> Self {
        Self {
            events,
            service: RefCell::new(None),
            probe: RefCell::new(Ok(())),
            fail: RefCell::new(None),
            on_start: Cell::new(OnStart::Runs),
            on_stop: Cell::new(OnStop::Stops),
            delete_only_marks: Cell::new(false),
            during_delete: RefCell::new(None),
            during_stop: RefCell::new(None),
            start_refusals: Cell::new(0),
            pending_looks: Cell::new(0),
        }
    }

    /// Makes a service that is in "stop pending" report "stopped" after
    /// this many looks at its state.
    pub fn stops_after(&self, looks: u32) {
        self.pending_looks.set(looks);
    }

    fn note(&self, event: impl Into<String>) {
        self.events.borrow_mut().push(event.into());
    }

    fn check(&self, operation: &'static str) -> Result<(), SvcError> {
        match &*self.fail.borrow() {
            Some((name, error)) if *name == operation => Err(error.clone()),
            _ => Ok(()),
        }
    }

    fn change(
        &self,
        apply: impl FnOnce(&mut Registration, &mut Status) -> Result<(), SvcError>,
    ) -> Result<(), SvcError> {
        match &mut *self.service.borrow_mut() {
            Some((registration, status)) => apply(registration, status),
            None => Err(SvcError::NotInstalled),
        }
    }

    /// Registers a service as install writes it for `program_dir`, failure
    /// actions included, in `state`.
    pub fn install_as_written(&self, program_dir: &Path, state: State, pid: Option<u32>) {
        let mut registration = desired(program_dir).registration();
        registration.failure_actions = Some(wanted_failure_actions());
        *self.service.borrow_mut() = Some((registration, status(state, pid)));
    }

    pub fn registration(&self) -> Option<Registration> {
        self.service.borrow().as_ref().map(|(registration, _)| registration.clone())
    }

    pub fn state(&self) -> Option<State> {
        self.service.borrow().as_ref().map(|(_, status)| status.state)
    }

    /// The process the service runs in, while it runs.
    pub fn running_pid(&self) -> Option<u32> {
        self.service.borrow().as_ref().and_then(|(_, status)| status.process_id)
    }
}

impl ServiceControl for FakeControl {
    fn query(&self) -> Result<Option<(Registration, Status)>, SvcError> {
        self.check("query")?;
        let status = self.status()?;
        Ok(self
            .service
            .borrow()
            .clone()
            .zip(status)
            .map(|((registration, _), s)| (registration, s)))
    }

    fn status(&self) -> Result<Option<Status>, SvcError> {
        self.check("status")?;
        let mut service = self.service.borrow_mut();
        let Some((_, status)) = &mut *service else {
            return Ok(None);
        };
        if status.state == State::StopPending && self.pending_looks.get() > 0 {
            self.pending_looks.set(self.pending_looks.get() - 1);
            if self.pending_looks.get() == 0 {
                *status = self::status(State::Stopped, None);
            }
        }
        Ok(Some(*status))
    }

    fn probe_changeable(&self) -> Result<(), SvcError> {
        self.note("probe");
        self.probe.borrow().clone()
    }

    fn create_or_rewrite(&self, desired: &Desired) -> Result<bool, SvcError> {
        self.note("create_or_rewrite");
        self.check("create_or_rewrite")?;
        let mut service = self.service.borrow_mut();
        let created = service.is_none();
        let status = service.as_ref().map_or(status(State::Stopped, None), |(_, s)| *s);
        *service = Some((desired.registration(), status));
        Ok(created)
    }

    fn set_start_type(&self, start_type: StartType) -> Result<(), SvcError> {
        self.note(format!("set_start_type({start_type})"));
        self.check("set_start_type")?;
        self.change(|registration, _| {
            registration.start_type = start_type;
            Ok(())
        })
    }

    fn set_failure_actions(&self, actions: Option<&FailureActions>) -> Result<(), SvcError> {
        self.note(match actions {
            Some(actions) => format!("set_failure_actions({} steps)", actions.actions.len()),
            None => "set_failure_actions(none)".to_owned(),
        });
        self.check("set_failure_actions")?;
        self.change(|registration, _| {
            registration.failure_actions =
                Some(actions.cloned().unwrap_or_else(FailureActions::none));
            Ok(())
        })
    }

    fn start(&self, arguments: &[String]) -> Result<(), SvcError> {
        match arguments {
            [] => self.note("start"),
            some => self.note(&format!("start({})", some.join(" "))),
        }
        self.check("start")?;
        let on_start = self.on_start.get();
        self.change(|registration, status| {
            if registration.start_type == StartType::Disabled {
                return Err(SvcError::Disabled);
            }
            if status.state != State::Stopped {
                return Err(SvcError::AlreadyRunning);
            }
            if self.start_refusals.get() > 0 {
                self.start_refusals.set(self.start_refusals.get() - 1);
                return Err(SvcError::AlreadyRunning);
            }
            *status = match on_start {
                OnStart::Runs => self::status(State::Running, Some(NEW_PID)),
                OnStart::Hangs => self::status(State::StartPending, Some(NEW_PID)),
                OnStart::StopsAgain { win32, service } => Status {
                    win32_exit_code: win32,
                    service_exit_code: service,
                    ..self::status(State::Stopped, None)
                },
            };
            Ok(())
        })
    }

    fn request_stop(&self) -> Result<(), SvcError> {
        self.note("request_stop");
        self.check("request_stop")?;
        if let Some(does) = self.during_stop.borrow().as_ref() {
            does();
        }
        let on_stop = self.on_stop.get();
        self.change(|_, status| {
            match status.state {
                State::Stopped => return Err(SvcError::NotRunning),
                State::StartPending | State::StopPending => {
                    return Err(SvcError::CannotAcceptControl)
                }
                _ => {}
            }
            let pid = status.process_id;
            *status = match on_stop {
                OnStop::Stops => self::status(State::Stopped, None),
                OnStop::StopsAfter(looks) => {
                    self.pending_looks.set(looks);
                    self::status(State::StopPending, pid)
                }
                OnStop::Never => self::status(State::StopPending, pid),
            };
            Ok(())
        })
    }

    fn delete(&self) -> Result<(), SvcError> {
        self.note("delete");
        self.check("delete")?;
        if self.service.borrow().is_none() {
            return Err(SvcError::NotInstalled);
        }
        if !self.delete_only_marks.get() {
            *self.service.borrow_mut() = None;
        }
        if let Some(happens) = &*self.during_delete.borrow() {
            happens();
        }
        Ok(())
    }
}
