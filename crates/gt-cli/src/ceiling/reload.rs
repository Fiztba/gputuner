//! `gputuner override reload`: reloads the graphics driver, through the
//! service (`reload_driver`), so that it loads the override written to its
//! key or lets go of one that was removed, without a restart of Windows.
//!
//! - Without `--yes` nothing is changed: it shows the state, what a reload
//!   does (the display adapter is restarted, the screen may go black for a
//!   moment, a program using the GPU may lose its picture or end), the GPU's
//!   utilisation from the latest telemetry when it is not idle, and how to
//!   go on.
//! - With `--yes` it reads the state, sends `reload_driver`, and then waits
//!   for what came of it ([`wait`]): the state, and one line that says what
//!   came of it. The state read first is what a lost answer is judged by:
//!   a reload is sent again only when it never arrived ([`link`]).
//!   Windows' answer that a restart of Windows is needed is said at once.
//!
//! `--now` on `override apply` and `override remove` does the same after the
//! write or the removal, and `override apply --proof --now` runs the whole
//! proof ([`now`]).
//!
//! Every form needs the `override` level, an elevated administrator
//! terminal, which `main` checks before it connects to anything, and the
//! installed service: there is no `--direct` form. This program itself
//! restarts nothing; the service does, when it is asked with `--yes`.
//!
//! Exit codes: 0 when the reload ended where it was meant to (an override
//! that was written is in force and on trial, the proof passed, a removal
//! that was pending is done); otherwise 1, the code of every refusal of the
//! service: closed as `ineffective`, `unexpected` or `reload_failed`, still
//! waiting, Windows' `windows_restart_needed`, and ninety seconds without
//! an end.

use gt_core::ceiling::ReloadAnswer;
use gt_core::{OverrideState, OverrideStatus};
use gt_ipc::Method;
use serde_json::{json, Value};

use super::check::proof_on_trial;
use super::{explain_read, state_of};
use crate::commands::pretty;
use crate::source::{CliError, Source, DIRECT};
use crate::tune::Gpu;

pub(crate) mod link;
pub(crate) mod now;
pub(crate) mod text;
pub(crate) mod unload;
pub(crate) mod wait;

/// The command as the user types it, for messages.
pub const RELOAD_COMMAND: &str = "override reload";

/// The GPU a command that reloads is about, and how it was asked.
pub(crate) struct Asked<'a> {
    /// The GPU.
    pub gpu: &'a Gpu,
    /// The command named it with `--gpu`.
    pub named: bool,
    /// `--json` was given.
    pub json: bool,
}

impl Asked<'_> {
    /// ` --gpu <id>` when the command named the GPU, for the commands it
    /// shows; nothing otherwise.
    pub(crate) fn gpu_flag(&self) -> String {
        if self.named {
            format!(" --gpu {}", self.gpu.id)
        } else {
            String::new()
        }
    }
}

/// What came of one request to reload the graphics driver.
#[derive(Debug)]
pub(crate) enum Came {
    /// Windows answered that it cannot restart the adapter now and asks for
    /// a restart of Windows. Nothing else was done.
    WindowsRestartNeeded,
    /// The wait ended: the state no longer says a reload is under way.
    Ended(OverrideState),
    /// Ninety seconds without an end.
    TimedOut {
        /// The last state read, if any was.
        last: Option<OverrideState>,
        /// What was seen last.
        why: String,
    },
}

/// One reload: the service's answer as it came, the state it carried, and
/// what came of it.
pub(crate) struct Reloaded {
    /// The `reload_driver` result as it came.
    pub reply: Value,
    /// The state as the reload was begun.
    pub begun: OverrideState,
    /// What came of it.
    pub came: Came,
}

impl Reloaded {
    /// The state to show after the reload: the one it ended at, else the
    /// last one read, else the one it was begun with.
    pub(crate) fn state(&self) -> &OverrideState {
        match &self.came {
            Came::Ended(state) | Came::TimedOut { last: Some(state), .. } => state,
            Came::WindowsRestartNeeded | Came::TimedOut { last: None, .. } => &self.begun,
        }
    }

    /// How the reload ended, by name.
    pub(crate) fn ending(&self) -> Ending {
        match &self.came {
            Came::WindowsRestartNeeded => Ending::WindowsRestartNeeded,
            Came::TimedOut { .. } => Ending::TimedOut,
            Came::Ended(state) => Ending::of(state),
        }
    }

    /// Whether it ended where it was meant to: an override that was
    /// written is in force (the proof passed), a removal that was pending is
    /// done.
    pub(crate) fn as_meant(&self) -> bool {
        match (self.begun.status, self.ending()) {
            (OverrideStatus::Written, Ending::InForce | Ending::ProofPassed) => true,
            (OverrideStatus::RemovalPending, Ending::Removed) => true,
            _ => false,
        }
    }

    /// The `--json` form of this step: the service's answer, the ending by
    /// name and the state it ended at.
    pub(crate) fn json(&self) -> Value {
        json!({
            "step": Method::ReloadDriver.name(),
            "result": self.reply,
            "outcome": self.ending().name(),
            "state": self.state(),
        })
    }
}

/// How a reload ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ending {
    /// The proof is on trial: it passed.
    ProofPassed,
    /// Ceilings are in force, on trial (or kept).
    InForce,
    /// The override is gone and the driver reports the factory values.
    Removed,
    /// Closed by the service as `ineffective`, `unexpected` or
    /// `reload_failed`.
    Closed(OverrideStatus),
    /// Still `written` or `removal_pending`: the driver loaded again but
    /// did not report what the reload was for.
    StillWaiting(OverrideStatus),
    /// Any other state.
    Other(OverrideStatus),
    /// Windows asks for a restart of Windows.
    WindowsRestartNeeded,
    /// Ninety seconds without an end.
    TimedOut,
}

impl Ending {
    /// How the state `state`, which no longer says a reload is under way,
    /// ended it.
    pub(crate) fn of(state: &OverrideState) -> Self {
        match state.status {
            OverrideStatus::OnTrial if proof_on_trial(state) => Self::ProofPassed,
            OverrideStatus::OnTrial | OverrideStatus::Kept => Self::InForce,
            OverrideStatus::None => Self::Removed,
            status @ (OverrideStatus::Ineffective
            | OverrideStatus::Unexpected
            | OverrideStatus::ReloadFailed) => Self::Closed(status),
            status @ (OverrideStatus::Written | OverrideStatus::RemovalPending) => {
                Self::StillWaiting(status)
            }
            status => Self::Other(status),
        }
    }

    /// Its name in `--json`.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::ProofPassed => "proof_passed",
            Self::InForce => "in_force",
            Self::Removed => "removed",
            Self::Closed(OverrideStatus::Ineffective) => "ineffective",
            Self::Closed(OverrideStatus::Unexpected) => "unexpected",
            Self::Closed(_) => "reload_failed",
            Self::StillWaiting(_) => "still_waiting",
            Self::Other(_) => "other",
            Self::WindowsRestartNeeded => "windows_restart_needed",
            Self::TimedOut => "timed_out",
        }
    }
}

/// Asks the service to reload the graphics driver of `gpu`, and waits for
/// what came of it through `world` (not when Windows asks for a restart of
/// Windows: there is nothing to wait for then). Never the in-process engine.
/// The request goes through `link` ([`link::Link::deliver`]): a connection
/// lost before its answer is tried again, and a reload already under way
/// is not asked for twice. `last` is the state at the last read, for the
/// message when the request never gets through.
pub(crate) fn reload(
    link: &mut link::Link<'_>,
    world: &mut dyn wait::World,
    gpu: &Gpu,
    last: Option<&OverrideState>,
) -> Result<Reloaded, CliError> {
    if link.current().is_some_and(|source| source.name() == DIRECT) {
        return Err(CliError::OverrideNeedsService { command: RELOAD_COMMAND });
    }
    let request = link::Request {
        method: Method::ReloadDriver,
        params: json!({ "gpu": gpu.id }),
        command: RELOAD_COMMAND,
        gpu,
    };
    let (reply, begun, answer) = match link.deliver(world, &request, last)? {
        link::Delivered::Answer(reply) => {
            let begun = state_of(&reply, &gpu.id)?;
            let answer: ReloadAnswer =
                serde_json::from_value(reply["answer"].clone()).map_err(|e| {
                    CliError::Data(format!(
                        "Windows' answer to the reload of the driver on {}: {e}",
                        gpu.id
                    ))
                })?;
            (reply, begun, answer)
        }
        // The answer was lost, but the reload is under way: Windows is
        // restarting the adapter. The reply is made from the state read.
        link::Delivered::UnderWay(state) => {
            let reply = json!({ "state": state, "answer": "restarting", "answer_lost": true });
            (reply, state, ReloadAnswer::Restarting)
        }
        // The answer was lost, and the reload has ended since: there is
        // nothing left to wait for. The connection the state was read on
        // may still be dropped by the service's disconnect, as after a wait.
        link::Delivered::Ended(state) => {
            link.stale();
            let reply = json!({ "state": state, "answer": "restarting", "answer_lost": true });
            let begun = last.cloned().unwrap_or_else(|| state.clone());
            return Ok(Reloaded { reply, begun, came: Came::Ended(state) });
        }
    };
    let came = match answer {
        ReloadAnswer::WindowsRestartNeeded => Came::WindowsRestartNeeded,
        ReloadAnswer::Restarting => match wait::wait(link, gpu, world)? {
            wait::Waited::Ended(state) => Came::Ended(state),
            wait::Waited::TimedOut { last, why } => Came::TimedOut { last, why },
        },
    };
    Ok(Reloaded { reply, begun, came })
}

/// The GPU's utilisation in the latest telemetry, in percent: the graphics
/// engine, the video encoder and the video decoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Busy {
    /// The graphics engine.
    pub graphics: Option<u32>,
    /// The video encoder.
    pub encoder: Option<u32>,
    /// The video decoder.
    pub decoder: Option<u32>,
}

impl Busy {
    /// Whether the GPU is idle: nothing above 0 %.
    pub(crate) fn idle(self) -> bool {
        [self.graphics, self.encoder, self.decoder].iter().all(|v| v.unwrap_or(0) == 0)
    }
}

/// The utilisation of `gpu` in the latest telemetry, or why it cannot be
/// told. Only reads; a failure costs the command nothing else.
pub(crate) fn utilisation(source: &mut dyn Source, gpu: &Gpu) -> Result<Busy, String> {
    let reply = source.call(Method::GetTelemetry, json!({})).map_err(|e| e.to_string())?;
    let sample = crate::commands::list(&reply["gpus"])
        .iter()
        .find(|item| item["gpu"].as_str() == Some(gpu.id.as_str()))
        .map(|item| &item["sample"])
        .filter(|sample| sample.is_object())
        .ok_or_else(|| "the latest telemetry has no sample of this GPU".to_owned())?;
    let percent = |key: &str| sample[key].as_u64().and_then(|v| u32::try_from(v).ok());
    let busy = Busy {
        graphics: percent("gpu_util_percent"),
        encoder: percent("encoder_util_percent"),
        decoder: percent("decoder_util_percent"),
    };
    if busy.graphics.is_none() {
        return Err("the latest telemetry does not say how busy the graphics engine is".to_owned());
    }
    Ok(busy)
}

/// What a command that would reload shows before it changes anything: the
/// state of `gpu` and its utilisation, as text pieces or as `--json`.
pub(crate) struct Before {
    /// The override's state.
    pub state: OverrideState,
    /// The utilisation, or why it cannot be told.
    pub busy: Result<Busy, String>,
}

impl Before {
    /// Reads the state and the utilisation of `gpu`. Only reads.
    pub(crate) fn read(source: &mut dyn Source, gpu: &Gpu) -> Result<Self, CliError> {
        let reply =
            source.call(Method::GetOverride, json!({ "gpu": gpu.id })).map_err(explain_read)?;
        let state = state_of(&reply, &gpu.id)?;
        let busy = utilisation(source, gpu);
        Ok(Self { state, busy })
    }

    /// The `--json` form: the state, the utilisation and why it could not
    /// be read.
    pub(crate) fn json(&self) -> String {
        let (busy, error) = match &self.busy {
            Ok(busy) => (
                json!({
                    "gpu_util_percent": busy.graphics,
                    "encoder_util_percent": busy.encoder,
                    "decoder_util_percent": busy.decoder,
                }),
                Value::Null,
            ),
            Err(why) => (Value::Null, Value::String(why.clone())),
        };
        pretty(&json!({ "state": self.state, "utilisation": busy, "utilisation_error": error }))
    }
}

/// `override reload` for the GPU of `asked`: without `yes` (`--yes`) only
/// the state and what a reload does; with it the reload, the wait and what
/// came of it.
pub(crate) fn run(
    source: &mut dyn Source,
    world: &mut dyn wait::World,
    asked: &Asked<'_>,
    yes: bool,
) -> Result<String, CliError> {
    if !yes {
        let before = Before::read(source, asked.gpu)?;
        if asked.json {
            return Ok(before.json());
        }
        return Ok(text::preview(source.name(), asked, &before));
    }
    let name = source.name();
    // The state is read before the reload is asked for, so that after an
    // answer that was lost the command can tell a reload that arrived (one
    // under way, or a status that has moved on) from one that never did,
    // and sends it again only then ([`link::Link::deliver`]). Only a read;
    // when it fails nothing is sent.
    let reply =
        source.call(Method::GetOverride, json!({ "gpu": asked.gpu.id })).map_err(explain_read)?;
    let before = state_of(&reply, &asked.gpu.id)?;
    let reloaded = reload(&mut link::Link::new(source), world, asked.gpu, Some(&before))?;
    let mut chain = now::Chain::new(RELOAD_COMMAND, name, asked);
    chain.reloaded(&reloaded);
    chain.finish_reload(&reloaded)
}

#[cfg(test)]
mod now_tests;
#[cfg(test)]
mod link_tests;
#[cfg(test)]
pub(crate) mod script;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod text_tests;
#[cfg(test)]
mod wait_tests;
