//! `gputuner service status --json`: the report as one JSON object with
//! `snake_case` names, for scripts. It holds the same facts as the text.

use std::path::Path;

use gt_platform::{PIPE_NAME, SERVICE_LOG_NAME, SERVICE_NAME};
use gt_svcctl::{exit_code_name, Registration, State};
use serde_json::{json, Value};

use super::env::PipeState;
use super::shortcut::Found;
use super::status::{FolderView, Judged, Server, ServiceView, StatusReport};
use super::text::LogTail;

/// What a check says, as (exists, passes, problem).
fn judged_json(check: &Judged) -> (Value, Value, Value) {
    match check {
        Judged::Passes => (json!(true), json!(true), Value::Null),
        Judged::Missing => (json!(false), Value::Null, Value::Null),
        Judged::Fails(reason) => (json!(true), json!(false), json!(format!("it {reason}"))),
        Judged::NeedsRights => {
            (Value::Null, Value::Null, json!("it can be judged only with administrator rights"))
        }
        Judged::NotChecked(reason) => (Value::Null, Value::Null, json!(reason)),
    }
}

fn folder_json(folder: &FolderView) -> Value {
    let (exists, passes, problem) = judged_json(&folder.check);
    let (path, path_problem) = match &folder.path {
        Ok(path) => (json!(path.display().to_string()), Value::Null),
        Err(reason) => (Value::Null, json!(reason)),
    };
    json!({
        "path": path,
        "path_problem": path_problem,
        "exists": exists,
        "passes_trust_check": passes,
        "problem": problem,
        "likely_cause": folder.likely_cause,
    })
}

/// The state as one `snake_case` word.
fn state_word(state: State) -> &'static str {
    match state {
        State::Stopped => "stopped",
        State::StartPending => "start_pending",
        State::StopPending => "stop_pending",
        State::Running => "running",
        State::ContinuePending => "continue_pending",
        State::PausePending => "pause_pending",
        State::Paused => "paused",
        State::Other(_) => "unknown",
    }
}

fn registration_json(registration: &Registration) -> Value {
    let failure_actions = registration.failure_actions.as_ref().map(|actions| {
        json!({
            "reset_period_s": actions.reset_period_s,
            "actions": actions.actions.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "command": actions.command,
            "reboot_message": actions.reboot_message,
            "on_error_stop": actions.on_error_stop,
        })
    });
    json!({
        "start_type": registration.start_type.to_string(),
        "start_type_raw": registration.start_type.raw(),
        "delayed_start": registration.delayed_start,
        "binary_path": registration.binary_path,
        "account": registration.account,
        "service_type": registration.service_type,
        "own_process": registration.own_process,
        "error_control": registration.error_control,
        "display_name": registration.display_name,
        "description": registration.description,
        "dependencies": registration.dependencies,
        "load_order_group": registration.load_order_group,
        "trigger_count": registration.trigger_count,
        "failure_actions": failure_actions,
    })
}

/// The report as one JSON object with `snake_case` names.
pub fn to_json(report: &StatusReport) -> Value {
    let (installed, query_error, registration, state, differences) = match &report.service {
        ServiceView::NotInstalled => {
            (json!(false), Value::Null, Value::Null, Value::Null, json!([]))
        }
        ServiceView::Unknown(reason) => {
            (Value::Null, json!(reason), Value::Null, Value::Null, json!([]))
        }
        ServiceView::Installed { registration, status, differences } => (
            json!(true),
            Value::Null,
            registration_json(registration),
            json!({
                "state": state_word(status.state),
                "state_raw": status.state.raw(),
                "process_id": status.process_id.or(status.pending_process_id),
                "win32_exit_code": status.win32_exit_code,
                "service_exit_code": status.service_exit_code,
                "exit_code": exit_code_name(status.win32_exit_code, status.service_exit_code),
                "checkpoint": status.checkpoint,
                "wait_hint_ms": status.wait_hint_ms,
            }),
            json!(differences),
        ),
    };
    let pipe = &report.pipe;
    let (in_use, server_pid, owner, problem) = match &pipe.state {
        PipeState::Free => (false, Value::Null, Value::Null, Value::Null),
        PipeState::Served(peer) => {
            (true, json!(peer.server_pid), json!(peer.owner_sid), Value::Null)
        }
        PipeState::InUse(reason) => (true, Value::Null, Value::Null, json!(reason)),
    };
    let program_dir = report.program_folder.path.as_deref().ok();
    let programs: Vec<Value> = report
        .programs
        .iter()
        .map(|program| {
            let (exists, passes, problem) = judged_json(&program.check);
            json!({
                "name": program.name,
                "path": program_dir.map(|dir: &Path| dir.join(program.name).display().to_string()),
                "exists": exists,
                "passes_file_check": passes,
                "problem": problem,
                // The window: a build may come without it, and its being
                // missing is not a fault.
                "optional": program.optional,
            })
        })
        .collect();
    let libraries: Vec<Value> = report
        .libraries
        .iter()
        .map(|library| {
            let (exists, passes, problem) = judged_json(&library.check);
            json!({
                "name": library.name,
                "path": program_dir.map(|dir: &Path| dir.join(library.name).display().to_string()),
                "exists": exists,
                "passes_file_check": passes,
                "problem": problem,
                "optional": library.optional,
            })
        })
        .collect();
    let start_menu = &report.start_menu;
    let (shortcut_exists, plain_file, shortcut_problem) = match &start_menu.found {
        Some(Found::PlainFile) => (json!(true), json!(true), Value::Null),
        Some(Found::Missing) => (json!(false), Value::Null, Value::Null),
        Some(Found::Other) => (json!(true), json!(false), Value::Null),
        Some(Found::Unreadable(reason)) => (Value::Null, Value::Null, json!(reason)),
        None => (Value::Null, Value::Null, Value::Null),
    };
    let (shortcut_path, shortcut_path_problem) = match &start_menu.path {
        Ok(path) => (json!(path.display().to_string()), Value::Null),
        Err(reason) => (Value::Null, json!(reason)),
    };
    let entry = &report.installed_apps;
    let (entry_exists, entry_as_written, entry_problem) = match &entry.found {
        Ok(Some(_)) => (json!(true), json!(entry.differences.is_empty()), Value::Null),
        Ok(None) => (json!(false), Value::Null, Value::Null),
        Err(reason) => (Value::Null, Value::Null, json!(reason)),
    };
    let log_path = report
        .data_folder
        .path
        .as_deref()
        .ok()
        .map(|dir: &Path| dir.join(SERVICE_LOG_NAME).display().to_string());
    let (log_exists, log_lines, log_problem) = match &report.log {
        LogTail::Lines(lines) => (json!(true), json!(lines), Value::Null),
        LogTail::Missing => (json!(false), json!([]), Value::Null),
        LogTail::NeedsRights => {
            (Value::Null, json!([]), json!("it can be read only with administrator rights"))
        }
        LogTail::Refused(reason) => (Value::Null, json!([]), json!(reason)),
    };
    let (safe_mode, safe_mode_problem) = match &report.safe_mode {
        Ok(registered) => (json!(registered), Value::Null),
        Err(reason) => (Value::Null, json!(reason)),
    };
    json!({
        "service_name": SERVICE_NAME,
        "administrator_rights": report.administrator_rights,
        "installed": installed,
        "query_error": query_error,
        "registration": registration,
        "differences": differences,
        "registered_for_safe_mode": safe_mode,
        "safe_mode_problem": safe_mode_problem,
        "state": state,
        "pipe": {
            "name": PIPE_NAME,
            "in_use": in_use,
            "server_process_id": server_pid,
            "server": pipe.server,
            "owner_sid": owner,
            "owner_trusted": pipe.owner_trusted,
            "owner_is_this_account": pipe.owner_is_caller,
            "served_by_service": pipe.served_by.and_then(Server::is_service),
            "problem": problem,
        },
        "program_folder": folder_json(&report.program_folder),
        "programs": programs,
        // The window's libraries, judged as the window is; a build may come
        // without them, and their being missing is not a fault.
        "window_libraries": libraries,
        "start_menu_shortcut": {
            "path": shortcut_path,
            "path_problem": shortcut_path_problem,
            "exists": shortcut_exists,
            "plain_file": plain_file,
            "problem": shortcut_problem,
        },
        // The entry under "Installed apps": whether it is there, and every
        // value that differs from what install writes.
        "installed_apps_entry": {
            "key": entry.key,
            "exists": entry_exists,
            "as_install_writes": entry_as_written,
            "differences": entry.differences,
            "problem": entry_problem,
        },
        "staging_folder": folder_json(&report.staging_folder),
        "data_folder": folder_json(&report.data_folder),
        "log": {
            "path": log_path,
            "exists": log_exists,
            "tail": log_lines,
            "problem": log_problem,
        },
    })
}

/// [`to_json`] as indented text.
pub fn to_json_text(report: &StatusReport) -> String {
    let value = to_json(report);
    // Serialising a `Value` cannot fail; the fallback keeps this panic-free.
    serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string())
}
