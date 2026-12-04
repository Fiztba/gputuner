//! `gputuner cpu-cap`: the cap on the processor's frequency, the mains value
//! of "Maximum processor frequency" in Windows' active power plan
//! (`docs/ARCHITECTURE.md`, "The cap as a control set by hand").
//!
//! - `cpu-cap` shows the cap as `get_cpu_cap` answers it. It only reads, so
//!   the in-process engine can answer it too.
//! - `cpu-cap set <MHz>` asks the service to apply a cap (`set_cpu_cap`).
//! - `cpu-cap clear` asks the service to put back what the plan held before
//!   this app's first change (`clear_cpu_cap`).
//!
//! The two that change something need the service and the `tune` level, as
//! `tune set` does; the in-process engine of `--direct` sets no cap. Nothing
//! here knows a range: the command checks only that what was typed is a
//! whole number of megahertz, and the service judges the rest, with the
//! sentence it refuses in. The reply is the truth: what is printed after a
//! change is what the service answered, never what was asked for.

use std::time::{SystemTime, UNIX_EPOCH};

use gt_core::cpu_cap::CoreGroupKind;
use gt_ipc::Method;
use serde_json::{json, Value};

use crate::commands::pretty;
use crate::source::{CliError, Source};
use crate::usage;

pub(crate) mod text;

/// The command as the user types it, for messages.
pub(crate) const SHOW: &str = "cpu-cap";
/// `cpu-cap set`, as the user types it.
pub(crate) const SET: &str = "cpu-cap set";
/// `cpu-cap clear`, as the user types it.
pub(crate) const CLEAR: &str = "cpu-cap clear";

/// What `cpu-cap` should do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Print the cap as the service or the engine sees it.
    Show,
    /// Ask the service for a cap of this many megahertz.
    Set(u32),
    /// Ask the service for a limit for each group named; `None`: no limit.
    SetGroups(Vec<(CoreGroupKind, Option<u32>)>),
    /// Ask the service to put back what was there before.
    Clear,
}

impl Action {
    /// Whether the action changes a power setting, which only the service
    /// does.
    pub fn changes_something(&self) -> bool {
        !matches!(self, Self::Show)
    }

    /// The command as the user types it, for messages.
    pub fn command(&self) -> &'static str {
        match self {
            Self::Show => SHOW,
            Self::Set(_) | Self::SetGroups(_) => SET,
            Self::Clear => CLEAR,
        }
    }
}

/// An example of a limit for each group, for messages.
const GROUPS_EXAMPLE: &str = "for example: gputuner cpu-cap set performance 4500 efficiency 3000";

/// Parses the words after `cpu-cap set` that name groups: a kind, then its
/// limit in whole megahertz or `none`, as many times as wanted.
fn parse_groups(words: &[&str]) -> Result<Action, CliError> {
    let mut limits: Vec<(CoreGroupKind, Option<u32>)> = Vec::new();
    for pair in words.chunks(2) {
        let Some(kind) = CoreGroupKind::from_word(pair[0]) else {
            return Err(usage(format!(
                "'{}' is not a group of cores (use: performance, efficiency, middle, all)",
                pair[0]
            )));
        };
        if limits.iter().any(|(named, _)| *named == kind) {
            return Err(usage(format!("'{}' is named twice", kind.word())));
        }
        let Some(&value) = pair.get(1) else {
            return Err(usage(format!("'{}' needs a limit in MHz, or none ({GROUPS_EXAMPLE})", kind.word())));
        };
        let mhz = if value.eq_ignore_ascii_case("none") {
            None
        } else {
            let mhz = parse_mhz(value).ok_or_else(|| {
                usage(format!("'{value}' is not a whole number of megahertz ({GROUPS_EXAMPLE})"))
            })?;
            Some(mhz)
        };
        limits.push((kind, mhz));
    }
    Ok(Action::SetGroups(limits))
}

/// Reads a cap typed in megahertz: a whole number, digits only, with no
/// sign, unit or decimals. `None` when it is not such a number, or too large
/// for the wire's whole number. Whether the number is a cap this app sets is
/// for the service to say.
pub(crate) fn parse_mhz(text: &str) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// Parses what follows `cpu-cap`. Only what can be told without the service
/// is refused here: a value that is no whole number of megahertz, and words
/// that are not an action.
pub fn parse(words: &[&str]) -> Result<Action, CliError> {
    match words {
        [] => Ok(Action::Show),
        ["set"] => Err(usage(
            "cpu-cap set needs the cap in whole megahertz (for example: gputuner cpu-cap set 3000)",
        )),
        ["set", first, ..] if CoreGroupKind::from_word(first).is_some() => parse_groups(&words[1..]),
        ["set", mhz] => parse_mhz(mhz).map(Action::Set).ok_or_else(|| {
            // Digits that do not fit the wire's number are no frequency either.
            let what = if !mhz.is_empty() && mhz.bytes().all(|b| b.is_ascii_digit()) {
                "is too large to be a number of megahertz"
            } else {
                "is not a whole number of megahertz"
            };
            usage(format!("'{mhz}' {what} (for example: gputuner cpu-cap set 3000)"))
        }),
        ["set", ..] => Err(usage("too many arguments for 'cpu-cap set'")),
        ["clear"] => Ok(Action::Clear),
        ["clear", ..] => Err(usage("too many arguments for 'cpu-cap clear'")),
        [other, ..] => {
            Err(usage(format!("unknown cpu-cap action '{other}' (use: set <MHz>, clear)")))
        }
    }
}

/// What the user is told when the service refuses `get_cpu_cap`: a service
/// that does not know the method is older than this program. Everything
/// else stays what it was.
pub(crate) fn explain_read(error: CliError) -> CliError {
    match error {
        CliError::Service { method, code, .. } if code == "unknown_method" => {
            CliError::CpuCapServiceTooOld { method }
        }
        other => other,
    }
}

/// What the user is told when `set_cpu_cap` or `clear_cpu_cap` fails.
///
/// - `out_of_range` (a cap outside the range, or one that would raise what
///   the plan holds), `not_available` and `readback_mismatch` come with a
///   sentence that says it all, and it is passed on as it is.
/// - `access_denied` says who may change the cap, as `tune set` says it.
/// - `unknown_method` says that the service is an older version, and
///   `service_not_elevated` that it runs without administrator rights.
/// - Any other refusal, and a connection lost before the answer came, do
///   not settle what the plan holds now. Both point to `gputuner cpu-cap`.
pub(crate) fn explain_change(error: CliError) -> CliError {
    let (code, message) = match explain_read(error) {
        CliError::Service { code, message, .. } => (code, message),
        CliError::Pipe(reason) => {
            return CliError::Pipe(format!(
                "{reason}. Whether the change was made is not known: 'gputuner cpu-cap' shows the \
                 cap now"
            ))
        }
        other => return other,
    };
    match code.as_str() {
        "out_of_range" | "not_available" | "readback_mismatch" => CliError::Refused(message),
        "access_denied" => CliError::CpuCapNotPermitted(message),
        "service_not_elevated" => CliError::CpuCapServiceNotElevated,
        _ => CliError::CpuCapChangeFailed { code, message },
    }
}

/// The state in a reply, which every answer of the three methods carries.
fn state_of(reply: &Value, after: &str) -> Result<Value, CliError> {
    let state = &reply["state"];
    if !state.is_object() {
        return Err(CliError::Data(format!(
            "the reply {after} does not carry the cap's state; 'gputuner cpu-cap' shows it"
        )));
    }
    Ok(state.clone())
}

/// The `limits` of a request for the groups `asked`, by the classes of the
/// groups in `state`. A kind the machine does not have is refused, with the
/// kinds it has. Pure.
pub(crate) fn limits_for(
    state: &Value,
    asked: &[(CoreGroupKind, Option<u32>)],
) -> Result<Value, CliError> {
    if state["status"] == "unavailable" {
        let reason = state["reason"].as_str().unwrap_or("the service gave no reason");
        return Err(CliError::Refused(format!("no limit can be set here: {reason}")));
    }
    let Some(groups) = state["groups"].as_array() else {
        return Err(CliError::Refused(
            "the service names no groups of cores; 'gputuner cpu-cap set <MHz>' limits them all"
                .to_owned(),
        ));
    };
    let kind_of = |group: &Value| group["kind"].as_str().and_then(CoreGroupKind::from_word);
    let mut limits = Vec::new();
    for (kind, mhz) in asked {
        let Some(class) = groups.iter().find(|g| kind_of(g) == Some(*kind)).and_then(|g| g["class"].as_u64())
        else {
            let has: Vec<&str> = groups.iter().filter_map(kind_of).map(CoreGroupKind::word).collect();
            return Err(CliError::Refused(format!(
                "this machine has no group '{}'; it has: {}",
                kind.word(),
                if has.is_empty() { "none".to_owned() } else { has.join(", ") }
            )));
        };
        limits.push(json!({ "class": class, "mhz": mhz }));
    }
    Ok(Value::Array(limits))
}

/// What `--json` prints: the service's state, with the source and the
/// action.
fn as_json(source: &str, action: &str, state: &Value) -> String {
    pretty(&json!({ "source": source, "action": action, "state": state }))
}

/// Runs a `cpu-cap` command against `source` and returns the text to print.
pub fn run(source: &mut dyn Source, action: Action, json: bool) -> Result<String, CliError> {
    // A clock set before 1970 reads as 0, and ages are then left out.
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
    run_at(source, action, json, now)
}

/// [`run`] at a moment of the caller's choice, in seconds since the Unix
/// epoch.
pub(crate) fn run_at(
    source: &mut dyn Source,
    action: Action,
    json: bool,
    now_unix_s: u64,
) -> Result<String, CliError> {
    let name = source.name();
    match action {
        Action::Show => {
            let reply = source.call(Method::GetCpuCap, json!({})).map_err(explain_read)?;
            let state = state_of(&reply, "of the service")?;
            if json {
                return Ok(as_json(name, "show", &state));
            }
            Ok(text::show(name, &state, now_unix_s))
        }
        Action::Set(mhz) => {
            let reply = source
                .call(Method::SetCpuCap, json!({ "mhz": mhz }))
                .map_err(explain_change)?;
            let state = state_of(&reply, "to the change")?;
            if json {
                return Ok(as_json(name, "set", &state));
            }
            Ok(text::set(name, &state, now_unix_s))
        }
        Action::SetGroups(asked) => {
            // The groups are the service's to name: their kinds are mapped
            // to the classes it answers with.
            let reply = source.call(Method::GetCpuCap, json!({})).map_err(explain_read)?;
            let limits = limits_for(&state_of(&reply, "of the service")?, &asked)?;
            let reply = source
                .call(Method::SetCpuCap, json!({ "limits": limits }))
                .map_err(explain_change)?;
            let state = state_of(&reply, "to the change")?;
            if json {
                return Ok(as_json(name, "set", &state));
            }
            Ok(text::set(name, &state, now_unix_s))
        }
        Action::Clear => {
            // What was applied before is read first, so that the text can
            // say what was put back; the clear is sent whatever that read
            // came to, because putting back must not hang on it.
            let before = if json {
                None
            } else {
                source
                    .call(Method::GetCpuCap, json!({}))
                    .ok()
                    .and_then(|reply| state_of(&reply, "").ok())
            };
            let reply =
                source.call(Method::ClearCpuCap, json!({})).map_err(explain_change)?;
            let state = state_of(&reply, "to the change")?;
            if json {
                return Ok(as_json(name, "clear", &state));
            }
            Ok(text::clear(name, before.as_ref(), &state, now_unix_s))
        }
    }
}

#[cfg(test)]
mod direct_tests;
#[cfg(test)]
mod parse_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod text_tests;
