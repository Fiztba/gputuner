//! `gputuner service status`: what is registered, what state it is in, who
//! serves the pipe, whether the folders and the installed programs (the
//! window's libraries among them) pass the trust check, whether the Start
//! menu's shortcut is there, and whether the entry under "Installed apps"
//! is there as install writes it. Needs no rights and changes nothing: every call here
//! only reads. `status_text` and `status_json` turn the report into output.

use std::path::PathBuf;

use gt_platform::pipe_peer::is_trusted_pipe_owner;
use gt_platform::secure_dir::{self, SecureDirError};
use gt_svcctl::{Registration, State, Status};

use super::env::{desired, wanted_failure_actions, Env, PipeState};
use super::folders::Guarded;
use super::programs::ALL_PROGRAM_NAMES;
use gt_platform::{WINDOW_EXE_NAME, WINDOW_LIBRARY_NAMES};
use super::installed_apps;
use super::shortcut;
use super::staging;
use super::text::{self, LogTail};

/// What the service control manager says about the service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceView {
    /// No service of that name is registered.
    NotInstalled,
    /// The registration could not be read; the text says why.
    Unknown(String),
    /// The service is registered.
    Installed {
        /// The registration as stored.
        registration: Box<Registration>,
        /// What the service is doing.
        status: Status,
        /// Every difference from what install writes, one sentence each.
        differences: Vec<String>,
    },
}

/// The outcome of a trust check, for a folder or a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Judged {
    /// It is there and passes.
    Passes,
    /// It is not there.
    Missing,
    /// It is there and fails; the text is the reason, to follow "it".
    Fails(String),
    /// It could not be looked at without administrator rights.
    NeedsRights,
    /// It was not looked at; the text says why.
    NotChecked(String),
}

/// One of the app's two folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderView {
    /// The folder's path, or why it could not be worked out.
    pub path: Result<PathBuf, String>,
    /// What the trust check says.
    pub check: Judged,
    /// For the data and staging folders, when they fail the check only
    /// through an entry for this command's own account: the sentence that
    /// File Explorer adds such an entry, and what puts it right.
    pub likely_cause: Option<String>,
}

/// One installed program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramView {
    /// The program's file name.
    pub name: &'static str,
    /// Whether an install may be without it: the window, which a build may
    /// come without. Its being missing is not a fault.
    pub optional: bool,
    /// What the file check says.
    pub check: Judged,
}

/// What the process that serves the pipe is to the installed service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Server {
    /// The process the installed service runs in.
    Service,
    /// Another process, while the installed service runs in one of its own.
    NotTheService,
    /// Another process: the service is installed and stopped.
    ServiceStopped,
    /// Another process: no service is installed.
    NoService,
    /// It could not be found out: the registration could not be read, the
    /// service is starting or stopping (Windows does not vouch for its
    /// process id then), or Windows did not name the pipe's server.
    Unknown,
}

impl Server {
    /// Whether the installed service serves the pipe; `None` when that
    /// could not be found out.
    pub fn is_service(self) -> Option<bool> {
        match self {
            Self::Service => Some(true),
            Self::NotTheService | Self::ServiceStopped | Self::NoService => Some(false),
            Self::Unknown => None,
        }
    }
}

/// Who serves the pipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipeView {
    /// What a look at the pipe name found.
    pub state: PipeState,
    /// The server as text, with its program when that can be found out.
    /// `None` when nothing serves the pipe or the server could not be read.
    pub server: Option<String>,
    /// Whether the pipe's owner is SYSTEM, Administrators or this user: the
    /// owners this app's clients accept. `None` as for `server`.
    pub owner_trusted: Option<bool>,
    /// Whether the pipe's owner is the account this command runs as (a
    /// service the same user started for development). `None` as for
    /// `server`, and when this account could not be read.
    pub owner_is_caller: Option<bool>,
    /// What the server is to the installed service. `None` as for `server`.
    pub served_by: Option<Server>,
}

/// Everything `status` reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusReport {
    /// Whether this process could run `install` (administrator rights).
    pub administrator_rights: bool,
    /// The registration and the state.
    pub service: ServiceView,
    /// Whether the service is registered for Safe Mode, or why that could
    /// not be read.
    pub safe_mode: Result<bool, String>,
    /// The pipe.
    pub pipe: PipeView,
    /// The program folder.
    pub program_folder: FolderView,
    /// The installed programs: the service, the command line program, the
    /// remove program and the window, in that order.
    pub programs: Vec<ProgramView>,
    /// The window's libraries, judged as the window is, in the order of
    /// `WINDOW_LIBRARY_NAMES`; each is optional.
    pub libraries: Vec<ProgramView>,
    /// The Start menu's shortcut: where it goes and what stands there.
    pub start_menu: shortcut::View,
    /// The entry under "Installed apps": whether it is there and every
    /// value that differs from what install writes.
    pub installed_apps: installed_apps::View,
    /// The staging folder `gputuner service stage` fills, beside the
    /// program folder: whether it is there and passes the trust check.
    pub staging_folder: FolderView,
    /// The data folder.
    pub data_folder: FolderView,
    /// The end of the service log.
    pub log: LogTail,
}

fn judged<T>(result: Result<T, SecureDirError>) -> Judged {
    match result {
        Ok(_) => Judged::Passes,
        Err(error) if error.is_not_found() => Judged::Missing,
        Err(error) if text::is_access_denied(&error) => Judged::NeedsRights,
        Err(error) => Judged::Fails(error.to_string()),
    }
}

/// How the folder at `path` is judged. For the data and staging folders
/// (`guarded`), a failure that is File Explorer's entry for this command's
/// own account is explained; the account is the token's user, since telling
/// whether another account is an administrator would take Windows calls
/// this command does not make.
fn folder_view(
    env: &Env<'_>,
    path: &Result<PathBuf, String>,
    guarded: Option<Guarded>,
) -> FolderView {
    let check = match path {
        Ok(dir) => judged(secure_dir::check_dir(dir, &env.trust)),
        Err(_) => Judged::NotChecked("its path cannot be worked out".to_owned()),
    };
    let likely_cause = match (path, &check, guarded) {
        (Ok(dir), Judged::Fails(_), Some(folder)) => {
            let caller = env.token.as_ref().map(|token| token.user_sid.as_str());
            secure_dir::dir_security(dir).ok().and_then(|security| {
                text::explorer_cause(&security, &env.trust, caller, folder.remedy())
            })
        }
        _ => None,
    };
    FolderView { path: path.clone(), check, likely_cause }
}

/// Why nothing inside the `what` folder was looked at, given how the folder
/// itself was judged. A folder that does not pass is never opened.
fn not_looked_inside(what: &str, folder: &Judged) -> String {
    match folder {
        Judged::NeedsRights => {
            format!("the {what} folder can be judged only with administrator rights")
        }
        Judged::NotChecked(_) => format!("the {what} folder cannot be located"),
        _ => format!("the {what} folder does not pass the trust check"),
    }
}

fn service_view(env: &Env<'_>) -> ServiceView {
    let (registration, status) = match env.control.query() {
        Ok(Some(found)) => found,
        Ok(None) => return ServiceView::NotInstalled,
        Err(error) => return ServiceView::Unknown(error.to_string()),
    };
    let differences = match &env.program_dir {
        Ok(program_dir) => {
            let mut all = registration.differences(&desired(program_dir));
            if let Some(actions) = &registration.failure_actions {
                all.extend(actions.differences(&wanted_failure_actions()));
            }
            all
        }
        Err(reason) => vec![format!(
            "The registration could not be compared with what install writes: the program \
             folder cannot be located ({reason})."
        )],
    };
    ServiceView::Installed { registration: Box::new(registration), status, differences }
}

/// What the pipe's server process is to the installed service. Pure.
fn served_by(service: &ServiceView, server_pid: Option<u32>) -> Server {
    let status = match service {
        ServiceView::Unknown(_) => return Server::Unknown,
        ServiceView::NotInstalled => return Server::NoService,
        ServiceView::Installed { status, .. } => status,
    };
    match (status.process_id, server_pid) {
        (Some(service), Some(server)) if service == server => Server::Service,
        (Some(_), Some(_)) => Server::NotTheService,
        (None, _) if status.state == State::Stopped => Server::ServiceStopped,
        _ => Server::Unknown,
    }
}

fn pipe_view(env: &Env<'_>, service: &ServiceView) -> PipeView {
    let state = env.hooks.pipe();
    let PipeState::Served(peer) = &state else {
        return PipeView {
            state,
            server: None,
            owner_trusted: None,
            owner_is_caller: None,
            served_by: None,
        };
    };
    let own_sid = env.token.as_ref().map(|token| token.user_sid.as_str());
    // An elevated caller trusts no pipe of its own account, as the
    // connection itself does not (`pipe::Service::connect`).
    let own_account =
        env.token.as_ref().filter(|token| !token.is_elevated).map(|token| token.user_sid.as_str());
    PipeView {
        server: Some(text::server(env, peer)),
        owner_trusted: Some(is_trusted_pipe_owner(&peer.owner_sid, own_account.unwrap_or(""))),
        owner_is_caller: own_sid.map(|own| own == peer.owner_sid),
        served_by: Some(served_by(service, peer.server_pid)),
        state,
    }
}

/// Gathers the report. Read-only: the service control manager is only
/// queried, the Safe Mode registration only read, the folders and files are
/// only judged, the pipe is opened at
/// the identification level and nothing is written to it.
pub fn status(env: &Env<'_>) -> StatusReport {
    let service = service_view(env);
    let pipe = pipe_view(env, &service);
    let program_folder = folder_view(env, &env.program_dir, None);
    let data_folder = folder_view(env, &env.data_dir, Some(Guarded::Data));
    let staging_path = env.program_dir.as_ref().map_err(Clone::clone).and_then(|dir| {
        staging::staging_dir(dir)
            .ok_or_else(|| format!("the program folder {} has no name of its own", dir.display()))
    });
    let staging_folder = folder_view(env, &staging_path, Some(Guarded::Staging));
    let installed = |name: &'static str, optional: bool| {
        let check = match (&program_folder.path, &program_folder.check) {
            (Ok(dir), Judged::Passes) => {
                judged(secure_dir::check_file(&dir.join(name), &env.trust))
            }
            (_, Judged::Missing) => Judged::Missing,
            (_, other) => Judged::NotChecked(not_looked_inside("program", other)),
        };
        ProgramView { name, optional, check }
    };
    let programs =
        ALL_PROGRAM_NAMES.iter().map(|&name| installed(name, name == WINDOW_EXE_NAME)).collect();
    let libraries = WINDOW_LIBRARY_NAMES.iter().map(|&name| installed(name, true)).collect();
    let log = match (&data_folder.path, &data_folder.check) {
        (Ok(dir), Judged::Passes) => text::log_tail(env, dir),
        (_, Judged::Missing) => LogTail::Missing,
        (_, other) => LogTail::Refused(not_looked_inside("data", other)),
    };
    StatusReport {
        administrator_rights: env.has_administrator_rights(),
        safe_mode: env.ways_out.registered_for_safe_mode(),
        service,
        pipe,
        program_folder,
        programs,
        libraries,
        start_menu: shortcut::view(env),
        installed_apps: installed_apps::view(env),
        staging_folder,
        data_folder,
        log,
    }
}
