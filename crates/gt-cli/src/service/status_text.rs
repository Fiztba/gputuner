//! `gputuner service status` as text for people.
//!
//! What the registration holds is text an administrator typed at some point
//! (a path, an account, a description), and the pipe's server is another
//! process's path. Both are made safe to print like the service log.

use std::fmt::Write as _;
use std::path::PathBuf;

use gt_platform::{PIPE_NAME, SERVICE_LOG_NAME, SERVICE_NAME};
use gt_svcctl::{FailureActions, Registration, Status, TYPE_OWN_PROCESS};

use super::env::PipeState;
use super::status::{FolderView, Judged, PipeView, Server, ServiceView, StatusReport};
use super::text::{self, printable, LogTail};

fn judged_text(check: &Judged, missing: &str) -> String {
    match check {
        Judged::Passes => "passes the trust check".to_owned(),
        Judged::Missing => missing.to_owned(),
        Judged::Fails(reason) => format!("NOT TRUSTED: it {reason}"),
        Judged::NeedsRights => "can be judged only with administrator rights".to_owned(),
        Judged::NotChecked(reason) => format!("not checked ({reason})"),
    }
}

/// The line under a folder that fails the check through File Explorer's
/// entry for this account, if it does.
fn likely_cause_text(out: &mut String, folder: &FolderView) {
    if let Some(cause) = &folder.likely_cause {
        let _ = writeln!(out, "  {cause}");
    }
}

fn path_text(path: &Result<PathBuf, String>) -> String {
    match path {
        Ok(path) => path.display().to_string(),
        Err(reason) => format!("(cannot be located: {reason})"),
    }
}

/// The failure actions in words.
fn failure_actions_text(actions: &FailureActions) -> String {
    if actions.actions.is_empty() {
        return "none".to_owned();
    }
    let steps: Vec<String> = actions.actions.iter().map(ToString::to_string).collect();
    let on_error = match actions.on_error_stop {
        Some(true) => "also when the service stops itself with an error",
        Some(false) => "not when the service stops itself with an error",
        None => "whether also on an error stop is unknown",
    };
    format!(
        "{}; the count starts again after {} s without a failure; {on_error}",
        steps.join(", then "),
        actions.reset_period_s
    )
}

/// The lines about a registered service: its state, its start type, the
/// registration, and every difference from what install writes.
fn installed_text(
    out: &mut String,
    registration: &Registration,
    status: &Status,
    differences: &[String],
) {
    let name = printable(&registration.display_name);
    let _ = writeln!(out, "Service {SERVICE_NAME}: installed (shown by Windows as \"{name}\")");
    let _ = writeln!(out, "  state: {}", text::state_line(status));
    let _ = writeln!(out, "  start type: {}", registration.start_type);
    let _ = writeln!(out, "  program: {}", printable(&registration.binary_path));
    let _ = writeln!(out, "  account: {}", printable(&registration.account));
    let kind = if registration.service_type == TYPE_OWN_PROCESS {
        "own process".to_owned()
    } else {
        format!("{:#x}", registration.service_type)
    };
    let _ = writeln!(out, "  type: {kind}");
    let actions = registration
        .failure_actions
        .as_ref()
        .map_or_else(|| "could not be read".to_owned(), failure_actions_text);
    let _ = writeln!(out, "  failure actions: {actions}");
    if differences.is_empty() {
        let _ = writeln!(out, "  registration: as install writes it");
        return;
    }
    let _ = writeln!(out, "  registration: DIFFERS from what install writes:");
    for difference in differences {
        let _ = writeln!(out, "    - {}", printable(difference));
    }
    let _ =
        writeln!(out, "    'gputuner service install' from an administrator terminal rewrites it.");
}

/// The lines about the pipe: who serves it and who owns it.
fn pipe_text(out: &mut String, pipe: &PipeView) {
    let peer = match &pipe.state {
        PipeState::Free => {
            let _ = writeln!(out, "Pipe {PIPE_NAME}: nothing serves it");
            return;
        }
        PipeState::InUse(reason) => {
            let _ = writeln!(
                out,
                "Pipe {PIPE_NAME}: in use; who serves it could not be read ({reason})"
            );
            return;
        }
        PipeState::Served(peer) => peer,
    };
    let server = pipe.server.as_deref().unwrap_or("an unknown process");
    let _ = writeln!(out, "Pipe {PIPE_NAME}: served by {server}");
    let note = match (pipe.owner_trusted, pipe.owner_is_caller) {
        // The caller's own account, and the caller is elevated: a program
        // of that account without elevation could have put the pipe there.
        (Some(false), Some(true)) => {
            " (your own account) - NOT trusted from an elevated terminal, where only SYSTEM \
             and Administrators are: this command line refuses the pipe"
        }
        (Some(false), _) => {
            " - NOT SYSTEM, Administrators or your own account: the clients refuse this pipe"
        }
        (_, Some(true)) => " (your own account)",
        _ => "",
    };
    let _ = writeln!(out, "  owner: {}{note}", text::account(&peer.owner_sid));
    let relation = match pipe.served_by.unwrap_or(Server::Unknown) {
        Server::Service => "that process is the installed service",
        Server::NotTheService => "that process is NOT the installed service's process",
        Server::ServiceStopped => {
            "the installed service is not running: another program serves the pipe"
        }
        Server::NoService => {
            "no service is installed: another program serves the pipe (a 'gputuner-service \
             --console', for example)"
        }
        Server::Unknown => "whether that process is the installed service could not be found out",
    };
    let _ = writeln!(out, "  {relation}");
}

/// The Safe Mode line of an installed service that is registered for it.
pub(crate) const SAFE_MODE_REGISTERED: &str = "registered: the service also starts in Safe Mode, \
                                               and removes GPUTuner's override values there by \
                                               itself";

/// The Safe Mode line of a registration left without a service.
pub(crate) const SAFE_MODE_LEFT_OVER: &str = "registered, but the service is not installed; \
                                              'gputuner service uninstall' from an administrator \
                                              terminal removes the registration";

/// The Safe Mode line of an installed service that is not registered for it.
pub(crate) const SAFE_MODE_MISSING: &str = "NOT registered: the service does not start in Safe \
                                            Mode, so it cannot remove an override there; \
                                            'gputuner service install' from an administrator \
                                            terminal registers it";

/// The line about the Safe Mode registration: whether the service also
/// starts in Safe Mode, where it removes GPUTuner's override values by
/// itself.
fn safe_mode_text(out: &mut String, report: &StatusReport) {
    // Whether the service is installed; `None` when its registration could
    // not be read.
    let installed = match report.service {
        ServiceView::Installed { .. } => Some(true),
        ServiceView::NotInstalled => Some(false),
        ServiceView::Unknown(_) => None,
    };
    let line = match (&report.safe_mode, installed) {
        (Ok(true), Some(true)) => SAFE_MODE_REGISTERED,
        (Ok(true), Some(false)) => SAFE_MODE_LEFT_OVER,
        (Ok(true), None) => "registered",
        (Ok(false), Some(true)) => SAFE_MODE_MISSING,
        (Ok(false), _) => "not registered",
        (Err(reason), _) => {
            let _ = writeln!(out, "Safe Mode: could not be read ({})", printable(reason));
            return;
        }
    };
    let _ = writeln!(out, "Safe Mode: {line}");
}

/// The report as text for people.
pub fn to_text(report: &StatusReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "GPUTuner service status");
    match &report.service {
        ServiceView::NotInstalled => {
            let _ = writeln!(out, "Service {SERVICE_NAME}: not installed");
            let _ = writeln!(
                out,
                "  To install it, run 'gputuner service install' from an administrator terminal."
            );
        }
        ServiceView::Unknown(reason) => {
            let _ = writeln!(out, "Service {SERVICE_NAME}: could not be read ({reason})");
        }
        ServiceView::Installed { registration, status, differences } => {
            installed_text(&mut out, registration, status, differences);
        }
    }
    safe_mode_text(&mut out, report);
    pipe_text(&mut out, &report.pipe);
    let folder = &report.program_folder;
    let _ = writeln!(
        out,
        "Program folder {}: {}",
        path_text(&folder.path),
        judged_text(&folder.check, "does not exist")
    );
    for program in &report.programs {
        let check = match &program.check {
            Judged::Passes => "passes the file check".to_owned(),
            other if program.optional => {
                judged_text(other, "no window is installed (not a fault: a build may come without one)")
            }
            other => judged_text(other, "not there"),
        };
        let _ = writeln!(out, "  {}: {check}", program.name);
    }
    let folder = &report.staging_folder;
    let _ = writeln!(
        out,
        "Staging folder {}: {}",
        path_text(&folder.path),
        judged_text(&folder.check, "none (only 'gputuner service stage' makes one)")
    );
    likely_cause_text(&mut out, folder);
    let folder = &report.data_folder;
    let _ = writeln!(
        out,
        "Data folder {}: {}",
        path_text(&folder.path),
        judged_text(&folder.check, "does not exist")
    );
    likely_cause_text(&mut out, folder);
    match &report.log {
        LogTail::Lines(lines) if lines.is_empty() => {
            let _ = writeln!(out, "Service log ({SERVICE_LOG_NAME}): empty");
        }
        LogTail::Lines(lines) => {
            let _ = writeln!(out, "Service log ({SERVICE_LOG_NAME}), its end:");
            for line in lines {
                let _ = writeln!(out, "  {line}");
            }
        }
        LogTail::Missing => {
            let _ = writeln!(out, "Service log ({SERVICE_LOG_NAME}): none yet");
        }
        LogTail::NeedsRights => {
            let _ = writeln!(
                out,
                "Service log ({SERVICE_LOG_NAME}): can be read only with administrator rights"
            );
        }
        LogTail::Refused(reason) => {
            let _ = writeln!(out, "Service log ({SERVICE_LOG_NAME}): not read: {reason}");
        }
    }
    out
}
