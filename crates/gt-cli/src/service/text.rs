//! Wording shared by the service actions: accounts, the service's state with
//! its exit codes by name, who serves the pipe, the command to run from an
//! administrator terminal, and the end of the service log made safe to
//! print.

use std::path::Path;

use gt_platform::pipe_peer::PipePeer;
use gt_platform::secure_dir::{
    self, SecureDirError, Security, Trust, ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE,
    USERS_GROUP_SID, WRITE_RIGHTS,
};
use gt_platform::token::{ADMINISTRATORS_GROUP_SID, LOCAL_SYSTEM_SID};
use gt_platform::{PIPE_NAME, SERVICE_LOG_NAME};
use gt_svcctl::{exit_code_name, State, Status};

use super::env::{Env, PipeState, LOG_TAIL_BYTES};

/// Windows error 1077: the service has not been started since Windows
/// started.
/// <https://learn.microsoft.com/en-us/windows/win32/debug/system-error-codes--1000-1299->
const ERROR_SERVICE_NEVER_STARTED: u32 = 1077;

/// An account for a message: the well-known name with the SID for the
/// accounts Windows itself defines, otherwise the SID alone. Pure.
/// <https://learn.microsoft.com/en-us/windows/win32/secauthz/well-known-sids>
pub fn account(sid: &str) -> String {
    let name = match sid {
        LOCAL_SYSTEM_SID => "SYSTEM",
        ADMINISTRATORS_GROUP_SID => "Administrators",
        USERS_GROUP_SID => "Users",
        "S-1-1-0" => "Everyone",
        "S-1-5-11" => "Authenticated Users",
        "S-1-5-19" => "LocalService",
        "S-1-5-20" => "NetworkService",
        "" => return "an unknown account".to_owned(),
        other => return other.to_owned(),
    };
    format!("{name} ({sid})")
}

/// Whether `sid` is SYSTEM or Administrators, the only owners install
/// accepts for the service's pipe. Pure.
pub fn is_system_or_administrators(sid: &str) -> bool {
    sid == LOCAL_SYSTEM_SID || sid == ADMINISTRATORS_GROUP_SID
}

/// The state with the process id where one is known, and for a service that
/// is not running the exit codes by name. Pure.
pub fn state_line(status: &Status) -> String {
    if status.state != State::Stopped {
        return status.to_string();
    }
    match status.win32_exit_code {
        0 => "stopped; it last ended without an error (exit code 0)".to_owned(),
        ERROR_SERVICE_NEVER_STARTED => format!(
            "stopped; it has not been started since Windows started (Windows error \
             {ERROR_SERVICE_NEVER_STARTED})"
        ),
        win32 => format!(
            "stopped; it last ended with {}",
            exit_code_name(win32, status.service_exit_code)
        ),
    }
}

/// Whether the service is stopped because it failed: it ended with an error
/// of its own or its process died, as opposed to a stop that was asked for
/// or a service that has not run yet. Windows restarts a service that
/// failed when it has failure actions. Pure.
pub fn ended_with_failure(status: &Status) -> bool {
    status.state == State::Stopped
        && !matches!(status.win32_exit_code, 0 | ERROR_SERVICE_NEVER_STARTED)
}

/// The server of a pipe for a message: "process 1234 (C:\...\x.exe)" with
/// the program when it can be found out, or "an unknown process".
pub fn server(env: &Env<'_>, peer: &PipePeer) -> String {
    let Some(pid) = peer.server_pid else {
        return "an unknown process".to_owned();
    };
    let image = env.hooks.open_process(pid).ok().and_then(|process| process.image_path());
    match image {
        // The path is another process's: made safe to print like the log.
        Some(path) => format!("process {pid} ({})", printable(&path.display().to_string())),
        None => format!("process {pid}"),
    }
}

/// One sentence saying who holds the pipe name.
pub fn pipe_line(env: &Env<'_>, state: &PipeState) -> String {
    match state {
        PipeState::Free => format!("Nothing serves the pipe {PIPE_NAME}."),
        PipeState::Served(peer) => format!(
            "The pipe {PIPE_NAME} is served by {} and owned by {}.",
            server(env, peer),
            account(&peer.owner_sid)
        ),
        PipeState::InUse(reason) => format!(
            "The pipe {PIPE_NAME} is in use, and who serves it could not be read ({reason})."
        ),
    }
}

/// The command that runs `service <action>` of the program at `exe`, to be
/// typed in an administrator terminal. A path of plain characters gives one
/// line that every terminal takes. A path that needs quotes (a space, as in
/// "Program Files") gives two lines, because PowerShell and Command Prompt
/// quote differently: PowerShell runs a quoted path only after `&`, which
/// Command Prompt does not know. Pure.
pub fn command_lines(exe: &Path, action: &str) -> Vec<String> {
    let path = exe.display().to_string();
    let plain =
        !path.is_empty() && path.chars().all(|c| c.is_alphanumeric() || r"\:._-~".contains(c));
    if plain {
        return vec![format!("{path} service {action}")];
    }
    vec![
        // In single quotes PowerShell expands nothing; a quote is doubled.
        format!("PowerShell:      & '{}' service {action}", path.replace('\'', "''")),
        format!("Command Prompt:  \"{path}\" service {action}"),
    ]
}

/// The command with which the program at `exe` stages the build in
/// `folder` (`service stage --from`), to be typed in an administrator
/// terminal: one line for PowerShell and one for Command Prompt, which
/// quote differently. Pure.
pub fn stage_from_lines(exe: &Path, folder: &Path) -> Vec<String> {
    let (exe, folder) = (exe.display().to_string(), folder.display().to_string());
    vec![
        // In single quotes PowerShell expands nothing; a quote is doubled.
        format!(
            "PowerShell:      & '{}' service stage --from '{}'",
            exe.replace('\'', "''"),
            folder.replace('\'', "''")
        ),
        format!("Command Prompt:  \"{exe}\" service stage --from \"{folder}\""),
    ]
}

/// Makes text that comes from outside this program safe to print: every
/// control character and every invisible formatting character becomes `?`
/// (a tab becomes a space), so that nothing in it can move the cursor,
/// change colours, ring the bell or reorder what is shown. Pure.
pub fn printable(line: &str) -> String {
    line.chars()
        .map(|c| match c {
            '\t' => ' ',
            c if gt_core::text::breaks_a_line(c) => '?',
            c => c,
        })
        .collect()
}

/// Splits the end of a log file into printable lines. When the bytes are a
/// full tail (`cut` is set) they may begin in the middle of a line, which
/// is then dropped. Bytes that are not UTF-8 become the replacement
/// character. Pure.
pub fn tail_lines(bytes: &[u8], cut: bool) -> Vec<String> {
    let text = String::from_utf8_lossy(bytes);
    let mut lines: Vec<&str> = text.split('\n').collect();
    if cut && lines.len() > 1 {
        lines.remove(0);
    }
    lines
        .into_iter()
        .map(|line| printable(line.trim_end_matches('\r')))
        .filter(|line| !line.trim().is_empty())
        .collect()
}

/// What reading the end of the service log gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogTail {
    /// The last lines, made printable.
    Lines(Vec<String>),
    /// There is no log file (or no data folder) yet.
    Missing,
    /// The log is there and this process may not read it: only SYSTEM and
    /// Administrators can open what is in the data folder.
    NeedsRights,
    /// The log, or the folder it is in, was refused or could not be read.
    Refused(String),
}

/// Whether `error` is Windows denying access, which administrator rights
/// cure, as opposed to something that is there and fails a trust check.
pub fn is_access_denied(error: &SecureDirError) -> bool {
    match error {
        SecureDirError::Open(source) | SecureDirError::Io { source, .. } => {
            source.kind() == std::io::ErrorKind::PermissionDenied
        }
        // HRESULT of ERROR_ACCESS_DENIED.
        SecureDirError::Api { code, .. } => *code == 0x8007_0005,
        _ => false,
    }
}

/// The likely cause of a folder's failed trust check, in one sentence that
/// ends with `remedy`, in exactly one case: the folder's owner is trusted,
/// and every entry of its access list that fails the check is an allow
/// entry with write rights for the caller's own account (`caller`). That
/// is what File Explorer adds when an administrator opens a folder they may
/// not enter and chooses Continue. `None` in every other case, and when the
/// caller's account is not known: no other cause is guessed at. Pure.
pub fn explorer_cause(
    security: &Security,
    trust: &Trust,
    caller: Option<&str>,
    remedy: &str,
) -> Option<String> {
    let caller = caller.filter(|sid| !sid.is_empty())?;
    if !trust.is_trusted(&security.owner_sid) {
        return None;
    }
    let mut failing = Vec::new();
    for entry in security.dacl.as_ref()? {
        match entry.ace_type {
            ACCESS_DENIED_ACE_TYPE => {}
            ACCESS_ALLOWED_ACE_TYPE => {
                if entry.mask & WRITE_RIGHTS != 0 && !trust.is_trusted(&entry.sid) {
                    failing.push(entry.sid.as_str());
                }
            }
            _ => return None,
        }
    }
    if failing.is_empty() || failing.iter().any(|sid| *sid != caller) {
        return None;
    }
    Some(format!(
        "That entry is for your own account ({}): File Explorer adds one when an administrator \
         opens the folder and chooses Continue, and {remedy}.",
        account(caller)
    ))
}

/// Reads at most the last 8 KiB of the service log in `data_dir` through
/// the trust check and makes them printable. Read-only.
pub fn log_tail(env: &Env<'_>, data_dir: &Path) -> LogTail {
    match secure_dir::read_tail(data_dir, SERVICE_LOG_NAME, &env.trust, LOG_TAIL_BYTES) {
        Ok(Some(bytes)) => {
            let cut = bytes.len() as u64 >= LOG_TAIL_BYTES;
            LogTail::Lines(tail_lines(&bytes, cut))
        }
        Ok(None) => LogTail::Missing,
        Err(error) if is_access_denied(&error) => LogTail::NeedsRights,
        Err(error) => LogTail::Refused(format!("it {error}")),
    }
}

/// The end of the service log as lines for a report: a heading and the
/// indented lines, or one line saying why there is nothing to show.
pub fn log_report(env: &Env<'_>, data_dir: &Path) -> Vec<String> {
    let path = data_dir.join(SERVICE_LOG_NAME);
    match log_tail(env, data_dir) {
        LogTail::Lines(lines) if lines.is_empty() => {
            vec![format!("The service log {} is empty.", path.display())]
        }
        LogTail::Lines(lines) => {
            let mut out = vec![format!("The end of the service log {}:", path.display())];
            out.extend(lines.into_iter().map(|line| format!("  {line}")));
            out
        }
        LogTail::Missing => vec![format!("There is no service log at {} yet.", path.display())],
        LogTail::NeedsRights => vec![format!(
            "The service log {} can be read only with administrator rights.",
            path.display()
        )],
        LogTail::Refused(reason) => {
            vec![format!("The service log {} was not read: {reason}.", path.display())]
        }
    }
}

#[cfg(test)]
mod tests;
