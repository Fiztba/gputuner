//! `gputuner budget`: the adapter power budget's numbers and their
//! calibration (`docs/ARCHITECTURE.md`, "Adapter power budget", "The
//! calibration").
//!
//! - `budget` shows the numbers as `get_budget` answers them. It only reads,
//!   so the in-process engine can answer it too.
//! - `budget calibrate cpu-minimum [--yes]` (also named `budget calibrate
//!   curve`: the step measures the CPU's curve, whose first point is the CPU
//!   minimum) and `budget calibrate reserve [--yes]`: without `--yes`
//!   nothing is sent anywhere; the command says what the step does and what
//!   to do first. With `--yes` it sends `start_calibration` and watches the
//!   calibration until it ends ([`watch`]); Ctrl+C sends
//!   `cancel_calibration`.
//! - `budget cancel` sends `cancel_calibration`.
//! - `budget reserve <watts>` and `budget reserve clear` send
//!   `set_system_reserve`.
//! - `budget on` and `budget off` send `set_budget_enabled`; `budget limit
//!   <watts>` and `budget limit clear` send `set_total_draw_limit` ("The
//!   clamp"). `budget forget` sends `forget_learned_limit` (the drain
//!   guard, "The guard's rule, in numbers"); it needs no `--yes`, because it
//!   only puts back the limit the user chose. `budget` shows the CPU's
//!   curve, its share of the allowance and the standing cap ("The clamp,
//!   second design: a standing cap"; [`standing_text`]), and the drain
//!   guard with the limit in use ([`guard_text`]).
//!
//! The forms that change something need the service and the `configure`
//! level, as `adapter set` does; the in-process engine of `--direct` stores
//! nothing, switches nothing on and runs no calibration. Nothing here
//! judges a number: the service does, with the sentence it refuses in. The
//! reply is the truth: what is printed after a change is what the service
//! answered.

use std::time::{SystemTime, UNIX_EPOCH};

use gt_core::budget::{BudgetState, CalibrationStep};
use gt_ipc::Method;
use serde_json::{json, Value};

use crate::commands::pretty;
use crate::source::{CliError, Source};
use crate::usage;

pub(crate) mod clamp_text;
pub(crate) mod guard_text;
pub(crate) mod interrupt;
pub(crate) mod standing_text;
pub(crate) mod text;
pub(crate) mod watch;

/// The command as the user types it, for messages.
pub(crate) const SHOW: &str = "budget";
/// `budget calibrate cpu-minimum`, as the user types it.
pub(crate) const CALIBRATE_CPU: &str = "budget calibrate cpu-minimum";
/// `budget calibrate curve`, the other name of the same step.
pub(crate) const CALIBRATE_CURVE: &str = "budget calibrate curve";
/// `budget calibrate reserve`, as the user types it.
pub(crate) const CALIBRATE_RESERVE: &str = "budget calibrate reserve";
/// `budget cancel`, as the user types it.
pub(crate) const CANCEL: &str = "budget cancel";
/// `budget reserve`, as the user types it.
pub(crate) const RESERVE: &str = "budget reserve";
/// `budget on`, as the user types it.
pub(crate) const ON: &str = "budget on";
/// `budget off`, as the user types it.
pub(crate) const OFF: &str = "budget off";
/// `budget limit`, as the user types it.
pub(crate) const LIMIT: &str = "budget limit";
/// `budget forget`, as the user types it.
pub(crate) const FORGET: &str = "budget forget";

/// What is said when `--yes` was given to a `budget` form that does not
/// take it.
pub(crate) const YES_ONLY: &str =
    "--yes applies only to 'budget calibrate cpu-minimum' and 'budget calibrate reserve'";

/// What `budget` should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Print the numbers as the service or the engine has them.
    Show,
    /// Explain a calibration step, or with `yes` start it and watch it.
    Calibrate {
        /// What to measure.
        step: CalibrationStep,
        /// `--yes` was given: the service is asked to start it.
        yes: bool,
    },
    /// Ask the service to cancel the calibration under way.
    Cancel,
    /// Ask the service to store this reserve in milliwatts, or with `None`
    /// to forget the stored one.
    Reserve(Option<u32>),
    /// Ask the service to switch the budget on (`true`) or off.
    Enable(bool),
    /// Ask the service to store this total draw limit in milliwatts, or
    /// with `None` to go by the adapter's rating.
    Limit(Option<u32>),
    /// Ask the service to forget the total draw limit the drain guard
    /// learned.
    Forget,
}

impl Action {
    /// Whether the action asks the service to change something, which only
    /// the service does. A calibration without `--yes` sends nothing.
    pub fn changes_something(self) -> bool {
        match self {
            Self::Show | Self::Calibrate { yes: false, .. } => false,
            Self::Calibrate { yes: true, .. }
            | Self::Cancel
            | Self::Reserve(_)
            | Self::Enable(_)
            | Self::Limit(_)
            | Self::Forget => true,
        }
    }

    /// The command as the user types it, for messages.
    pub fn command(self) -> &'static str {
        match self {
            Self::Show => SHOW,
            Self::Calibrate { step, .. } => calibrate_command(step),
            Self::Cancel => CANCEL,
            Self::Reserve(_) => RESERVE,
            Self::Enable(true) => ON,
            Self::Enable(false) => OFF,
            Self::Limit(_) => LIMIT,
            Self::Forget => FORGET,
        }
    }
}

/// `budget calibrate <step>` as the user types it.
pub(crate) fn calibrate_command(step: CalibrationStep) -> &'static str {
    match step {
        CalibrationStep::CpuMinimum => CALIBRATE_CPU,
        CalibrationStep::Reserve => CALIBRATE_RESERVE,
    }
}

/// The step's name on the wire.
pub(crate) fn step_wire(step: CalibrationStep) -> &'static str {
    match step {
        CalibrationStep::CpuMinimum => "cpu_minimum",
        CalibrationStep::Reserve => "reserve",
    }
}

/// Reads watts typed for a reserve or a total draw limit ("35", "35.5"):
/// digits, with at most one decimal, no sign and no unit. `None` when it is
/// not such a number, or too large for the wire's whole number of
/// milliwatts. Whether it is a reserve a machine can have, or a limit within
/// the adapter's rating, is for the service to say.
pub(crate) fn parse_reserve_watts(text: &str) -> Option<u32> {
    let (whole, tenth) = match text.split_once('.') {
        Some((whole, tenth)) if tenth.len() == 1 => (whole, tenth),
        Some(_) => return None,
        None => (text, "0"),
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || !digits(tenth) {
        return None;
    }
    let tenth: u32 = tenth.parse().ok()?;
    whole.parse::<u32>().ok()?.checked_mul(1000)?.checked_add(tenth * 100)
}

/// Parses what follows `budget`. `yes` says whether `--yes` was given
/// anywhere on the line; only the two calibrations take it. Only what can
/// be told without the service is refused here.
pub fn parse(words: &[&str], yes: bool) -> Result<Action, CliError> {
    let action = match words {
        [] => Action::Show,
        ["calibrate"] => {
            return Err(usage(
                "budget calibrate needs the step: cpu-minimum (on mains) or reserve (on battery)",
            ))
        }
        // `curve` is the other name of the same step: what it measures is
        // the CPU's curve, whose first point is the CPU minimum.
        ["calibrate", "cpu-minimum" | "curve"] => {
            Action::Calibrate { step: CalibrationStep::CpuMinimum, yes }
        }
        ["calibrate", "reserve"] => Action::Calibrate { step: CalibrationStep::Reserve, yes },
        ["calibrate", "cpu-minimum" | "curve" | "reserve", ..] => {
            return Err(usage(format!("too many arguments for 'budget calibrate {}'", words[1])))
        }
        ["calibrate", other, ..] => {
            return Err(usage(format!(
                "unknown calibration step '{other}' (use: cpu-minimum, reserve; 'curve' is \
                 another name for cpu-minimum)"
            )))
        }
        ["cancel"] => Action::Cancel,
        ["cancel", ..] => return Err(usage("too many arguments for 'budget cancel'")),
        ["reserve"] => {
            return Err(usage(
                "budget reserve needs the reserve in watts, or 'clear' (for example: gputuner \
                 budget reserve 35.5)",
            ))
        }
        ["reserve", "clear"] => Action::Reserve(None),
        ["reserve", watts] => match parse_reserve_watts(watts) {
            Some(mw) => Action::Reserve(Some(mw)),
            None => {
                return Err(usage(format!(
                    "'{watts}' is not a number of watts with at most one decimal (for example: \
                     gputuner budget reserve 35.5)"
                )))
            }
        },
        ["reserve", ..] => return Err(usage("too many arguments for 'budget reserve'")),
        ["on"] => Action::Enable(true),
        ["off"] => Action::Enable(false),
        [word @ ("on" | "off"), ..] => {
            return Err(usage(format!("too many arguments for 'budget {word}'")))
        }
        ["limit"] => {
            return Err(usage(
                "budget limit needs the total draw limit in watts, or 'clear' (for example: \
                 gputuner budget limit 300)",
            ))
        }
        ["limit", "clear"] => Action::Limit(None),
        ["limit", watts] => match parse_reserve_watts(watts) {
            Some(mw) => Action::Limit(Some(mw)),
            None => {
                return Err(usage(format!(
                    "'{watts}' is not a number of watts with at most one decimal (for example: \
                     gputuner budget limit 300)"
                )))
            }
        },
        ["limit", ..] => return Err(usage("too many arguments for 'budget limit'")),
        ["forget"] => Action::Forget,
        ["forget", ..] => return Err(usage("too many arguments for 'budget forget'")),
        [other, ..] => {
            return Err(usage(format!(
                "unknown budget action '{other}' (use: calibrate cpu-minimum, calibrate reserve, \
                 cancel, reserve <watts>, reserve clear, forget, on, off, limit <watts>, limit clear)"
            )))
        }
    };
    if yes && !matches!(action, Action::Calibrate { .. }) {
        return Err(usage(YES_ONLY));
    }
    Ok(action)
}

/// What the user is told when the service refuses `get_budget`: a service
/// that does not know the method is older than this program. Everything
/// else stays what it was.
pub(crate) fn explain_read(error: CliError) -> CliError {
    match error {
        CliError::Service { method, code, .. } if code == "unknown_method" => {
            CliError::BudgetServiceTooOld { method }
        }
        other => other,
    }
}

/// What the user is told when `start_calibration`, `cancel_calibration`,
/// `set_system_reserve`, `set_budget_enabled`, `set_total_draw_limit` or
/// `forget_learned_limit` fails; `what` names the change in a sentence's words ("starting a
/// calibration").
///
/// - `access_denied` says who may change the budget's numbers, as `adapter
///   set` says it.
/// - `unknown_method` says that the service is an older version, and
///   `service_not_elevated` that it runs without administrator rights.
/// - Every other refusal of the service is printed in its own sentence.
/// - A connection lost before the answer came does not settle what holds
///   now, and points to `gputuner budget`.
pub(crate) fn explain_change(error: CliError, what: &'static str) -> CliError {
    match explain_read(error) {
        CliError::Service { code, message, .. } => match code.as_str() {
            "access_denied" => CliError::BudgetNotPermitted { what, said: message },
            "service_not_elevated" => CliError::BudgetServiceNotElevated,
            _ => CliError::Refused(message),
        },
        CliError::Pipe(reason) => CliError::Pipe(format!(
            "{reason}. Whether the service did it is not known: 'gputuner budget' shows the \
             numbers, the budget and a calibration under way now"
        )),
        other => other,
    }
}

/// What the user is told when `budget on` or `budget off` is refused: the
/// service's own sentence, as for every change. A sentence that names the
/// CPU's curve without the command that measures it gets that command on a
/// line of its own: the service's sentences are written for every client
/// and name no command line.
pub(crate) fn explain_switch(error: CliError) -> CliError {
    match error {
        CliError::Refused(message)
            if message.to_lowercase().contains("curve") && !message.contains(CALIBRATE_CPU) =>
        {
            CliError::Refused(format!(
                "{message}\nTo measure the CPU's curve: gputuner {CALIBRATE_CPU} (on mains, with \
                 every game and program that uses the GPU closed; without --yes it says what it \
                 does first)"
            ))
        }
        other => other,
    }
}

/// The state in a reply, which every answer of the budget's methods carries:
/// as the service sent it, and read as the shared type.
pub(crate) fn state_of(reply: &Value) -> Result<(Value, BudgetState), CliError> {
    let raw = &reply["state"];
    let missing = || {
        CliError::Data(
            "the service's reply does not carry the budget's state; 'gputuner budget' shows it"
                .to_owned(),
        )
    };
    if !raw.is_object() {
        return Err(missing());
    }
    let state = serde_json::from_value(raw.clone()).map_err(|error| unreadable_state(&error.to_string()))?;
    Ok((raw.clone(), state))
}

/// What the user is told when the budget's state cannot be read. A state
/// that lacks a field this version expects comes from a service that is older
/// than this program: that is said, with what to do, in place of the name of
/// a field.
pub(crate) fn unreadable_state(why: &str) -> CliError {
    if why.contains("missing field") {
        CliError::Data(format!(
            "the GPUTuner service that answered is an older version than this program: its answer \
             about the adapter power budget lacks what this version reads ({why}). Nothing was \
             changed. To replace it with this version, run 'gputuner service install' from an \
             administrator terminal"
        ))
    } else {
        CliError::Data(format!("the budget's state could not be read: {why}"))
    }
}

/// What `--json` prints for a form that got a state: the service's state,
/// with the source and the action.
fn as_json(source: &str, action: &str, state: &Value) -> String {
    pretty(&json!({ "source": source, "action": action, "state": state }))
}

/// The seconds since 1970 on this machine's clock; 0 for a clock set
/// before then.
pub(crate) fn now_unix_s() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// The state as `get_budget` answers it now, or `None` when it cannot be
/// read: for a change whose text says what was there before it.
fn read_quietly(source: &mut dyn Source) -> Option<BudgetState> {
    let reply = source.call(Method::GetBudget, json!({})).ok()?;
    state_of(&reply).ok().map(|(_, state)| state)
}

/// What a form answers without any source: a calibration without `--yes`,
/// which sends nothing and says what the step does. `None` for every other
/// form.
pub fn without_source(action: Action, json: bool) -> Option<String> {
    let Action::Calibrate { step, yes: false } = action else { return None };
    if json {
        return Some(pretty(&json!({
            "action": "calibrate",
            "step": step_wire(step),
            "started": false,
            "text": text::before_start(step, None),
        })));
    }
    Some(text::before_start(step, None))
}

/// Runs a `budget` command against `source` and returns the text to print,
/// in the real world: this machine's clock, standard error, and Ctrl+C
/// while a calibration is watched.
pub fn run(source: &mut dyn Source, action: Action, json: bool) -> Result<String, CliError> {
    run_in(source, action, json, &mut watch::Console::new())
}

/// [`run`] in `world`, whose clock gives the moment and which a started
/// calibration is watched in.
pub(crate) fn run_in(
    source: &mut dyn Source,
    action: Action,
    json: bool,
    world: &mut dyn watch::World,
) -> Result<String, CliError> {
    let name = source.name();
    let now_unix_s = world.now_unix_s();
    match action {
        Action::Show => {
            let reply = source.call(Method::GetBudget, json!({})).map_err(explain_read)?;
            let (raw, state) = state_of(&reply)?;
            if json {
                return Ok(as_json(name, "show", &raw));
            }
            Ok(text::show(name, &state, now_unix_s))
        }
        Action::Calibrate { step, yes: true } => watch::calibrate(source, step, json, world),
        Action::Calibrate { step, yes: false } => {
            Ok(without_source(Action::Calibrate { step, yes: false }, json).unwrap_or_default())
        }
        Action::Cancel => {
            // What was under way is read first, so that the text can say
            // what was cancelled; the cancel is sent whatever that read
            // came to.
            let before = if json { None } else { read_quietly(source) };
            let reply = source
                .call(Method::CancelCalibration, json!({}))
                .map_err(|error| explain_change(error, "cancelling a calibration"))?;
            let (raw, state) = state_of(&reply)?;
            if json {
                return Ok(as_json(name, "cancel", &raw));
            }
            Ok(text::cancelled(name, before.as_ref(), &state, now_unix_s))
        }
        Action::Reserve(mw) => {
            let reply = source
                .call(Method::SetSystemReserve, json!({ "mw": mw }))
                .map_err(|error| explain_change(error, "changing the system reserve"))?;
            let (raw, state) = state_of(&reply)?;
            if json {
                return Ok(as_json(name, "reserve", &raw));
            }
            Ok(text::reserve_set(name, mw, &state, now_unix_s))
        }
        Action::Enable(enabled) => {
            let what = if enabled { "switching the budget on" } else { "switching the budget off" };
            let reply = source
                .call(Method::SetBudgetEnabled, json!({ "enabled": enabled }))
                .map_err(|error| explain_switch(explain_change(error, what)))?;
            let (raw, state) = state_of(&reply)?;
            if json {
                return Ok(as_json(name, if enabled { "on" } else { "off" }, &raw));
            }
            Ok(clamp_text::enabled_set(name, enabled, &state, now_unix_s))
        }
        Action::Limit(mw) => {
            let reply = source
                .call(Method::SetTotalDrawLimit, json!({ "mw": mw }))
                .map_err(|error| explain_change(error, "changing the total draw limit"))?;
            let (raw, state) = state_of(&reply)?;
            if json {
                return Ok(as_json(name, "limit", &raw));
            }
            Ok(clamp_text::limit_set(name, mw, &state, now_unix_s))
        }
        Action::Forget => {
            // What was learned is read first, so that the text can say what
            // was forgotten; the forget is sent whatever that read came to.
            let before = if json { None } else { read_quietly(source) };
            let reply = source
                .call(Method::ForgetLearnedLimit, json!({}))
                .map_err(|error| explain_change(error, "forgetting the learned limit"))?;
            let (raw, state) = state_of(&reply)?;
            if json {
                return Ok(as_json(name, "forget", &raw));
            }
            Ok(guard_text::forgotten(name, before.as_ref(), &state, now_unix_s))
        }
    }
}

#[cfg(test)]
mod clamp_tests;
#[cfg(test)]
mod direct_tests;
#[cfg(test)]
mod guard_tests;
#[cfg(test)]
mod parse_tests;
#[cfg(test)]
mod standing_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod text_tests;
#[cfg(test)]
mod watch_tests;
