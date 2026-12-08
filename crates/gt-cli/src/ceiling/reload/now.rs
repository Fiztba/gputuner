//! `--now` on `override apply` and `override remove`: after the write or the
//! removal has succeeded, the same reload of the graphics driver and the
//! same wait as `override reload --yes`. `override apply --proof --now
//! --yes` runs the whole proof: write, reload, wait; when the proof has
//! passed, remove, reload, wait until the state is `none`. After each step
//! the report says what happened; where a step does not end as it should,
//! it stops there and says what the state is and which command takes the
//! values away.
//!
//! Without `--yes` nothing is changed: `override apply --now` shows the
//! plan with what the reload does, and `override remove --now` the state
//! with what the removal and the reload do.

use std::fmt::Write as _;

use gt_core::{KeyValue, OverrideRequest, OverrideState, OverrideStatus};
use gt_ipc::Method;
use serde_json::{json, Value};

use super::text::{self, ending_line, reload_step, take_away};
use super::link::{Delivered, Link, Request};
use super::wait::World;
use super::{reload, utilisation, Asked, Before, Ending, Reloaded};
use crate::ceiling::apply;
use crate::ceiling::remove;
use crate::ceiling::text::{key_value_words, own_kind, state_lines, written_value_lines};
use crate::commands::pretty;
use crate::source::{CliError, Source};
use crate::tune::when;

/// The report of a command that reloads: its heading, a line for each step
/// that was taken, and each step's `--json` form.
pub(crate) struct Chain<'a> {
    /// `override reload`, `override apply --now`, ... as typed.
    command: String,
    /// The first line.
    heading: String,
    /// The GPU and how it was asked.
    asked: &'a Asked<'a>,
    /// The numbered lines of the steps taken.
    lines: String,
    /// Each step's `--json` form.
    steps: Vec<Value>,
}

impl<'a> Chain<'a> {
    /// A report for `command` (as typed after `gputuner`) through `source`.
    pub(crate) fn new(command: &str, source: &str, asked: &'a Asked<'a>) -> Self {
        Self {
            command: command.to_owned(),
            heading: format!("GPUTuner power-ceiling {command} (source: {source})"),
            asked,
            lines: String::new(),
            steps: Vec::new(),
        }
    }

    /// Adds a numbered step line, and the lines under it after `under`.
    fn step(&mut self, line: &str, under: &str) {
        let _ = writeln!(self.lines, "{}. {line}", self.steps.len());
        self.lines.push_str(under);
    }

    /// The write of an override succeeded: `reply` as it came, with `state`.
    pub(crate) fn wrote(&mut self, reply: &Value, state: &OverrideState) {
        self.steps.push(json!({ "step": Method::ApplyOverride.name(), "result": reply }));
        let (line, under) = match &state.own {
            Some(own) => {
                let mut under = String::new();
                written_value_lines(&mut under, &own.values, "     ");
                let line = format!(
                    "Written to the GPU's driver key: {}, at {} ({}).",
                    own_kind(own),
                    when::utc(own.written_at_unix_s),
                    text::status_name(state.status)
                );
                (line, under)
            }
            None => (
                format!(
                    "Written to the GPU's driver key; the service's answer does not say what ({}).",
                    text::status_name(state.status)
                ),
                String::new(),
            ),
        };
        self.step(&line, &under);
    }

    /// The removal succeeded: `reply` as it came, with `state` and the
    /// values it left alone.
    pub(crate) fn removed(&mut self, reply: &Value, state: &OverrideState, left: &[KeyValue]) {
        self.steps.push(json!({ "step": Method::RemoveOverride.name(), "result": reply }));
        let mut under = String::new();
        if !left.is_empty() {
            let _ = writeln!(
                under,
                "   Left alone, because somebody else changed them after GPUTuner wrote them:"
            );
            for value in left {
                let words = key_value_words(value, state.map.is_some());
                let _ = writeln!(under, "     {}: {words}", value.name);
            }
        }
        let line = format!(
            "Removal: {} ({})",
            remove::outcome(state.status),
            text::status_name(state.status)
        );
        self.step(&line, &under);
    }

    /// A reload was asked for, and this came of it.
    pub(crate) fn reloaded(&mut self, reloaded: &Reloaded) {
        self.steps.push(reloaded.json());
        self.step(&reload_step(&reloaded.begun, reloaded.ending()), "");
    }

    /// The report with `state` and `last` (the line that says where it
    /// ended); `outcome` names the end in `--json`. With `ok` the text to
    /// print, otherwise [`CliError::ReloadUnfinished`] that carries it.
    fn finish(
        self,
        state: &OverrideState,
        last: &str,
        outcome: &str,
        ok: bool,
    ) -> Result<String, CliError> {
        if ok {
            Ok(self.report(state, last, outcome, ok))
        } else {
            Err(self.unfinished(state, last, outcome))
        }
    }

    /// The text to print: the heading, the steps, `state` and `last`, and
    /// unless `ok` which command takes the values away; with `--json` the
    /// steps, `outcome` and `state`.
    fn report(&self, state: &OverrideState, last: &str, outcome: &str, ok: bool) -> String {
        if self.asked.json {
            return pretty(&json!({ "steps": self.steps, "outcome": outcome, "state": state }));
        }
        let mut out = format!("{}\n", self.heading);
        out.push_str(&self.lines);
        state_lines(&mut out, &self.asked.gpu.label(), state);
        let _ = writeln!(out, "\n{last}");
        if !ok {
            let _ = writeln!(out, "{}", take_away(state, &self.asked.gpu_flag()));
        }
        out
    }

    /// [`CliError::ReloadUnfinished`] with the report that ends at `state`
    /// and `last`.
    fn unfinished(&self, state: &OverrideState, last: &str, outcome: &str) -> CliError {
        let report = self.report(state, last, outcome, false);
        let why = format!(
            "'gputuner {}' did not end where it was meant to ({}); what holds now is said above",
            self.command,
            outcome.replace('_', " ")
        );
        CliError::ReloadUnfinished { report, why }
    }

    /// The report of a chain whose last step was `reloaded`: the state it
    /// ended at and what came of it. An error unless it ended as meant.
    pub(crate) fn finish_reload(self, reloaded: &Reloaded) -> Result<String, CliError> {
        let ending = reloaded.ending();
        let why = match &reloaded.came {
            super::Came::TimedOut { why, .. } => Some(why.as_str()),
            _ => None,
        };
        let state = reloaded.state();
        let line = ending_line(ending, state, why, &self.asked.gpu_flag());
        self.finish(state, &line, ending.name(), reloaded.as_meant())
    }

    /// A step after the first failed with `error`: the report of the steps
    /// taken, where it stopped, `state` as last known and which command
    /// takes the values away.
    fn stopped(self, state: &OverrideState, error: &CliError) -> CliError {
        let said = error.to_string();
        let line = format!(
            "Stopped: {}. The state above is the last one the service gave; 'gputuner \
             override{}' shows it now.",
            said.trim_end_matches('.'),
            self.asked.gpu_flag()
        );
        self.unfinished(state, &line, "stopped")
    }
}

/// `override apply --now` for the GPU of `asked`: without `write` (`--yes`)
/// the plan, with what the reload does; with it the write, the reload and
/// the wait; for the proof the whole proof.
pub(crate) fn apply(
    source: &mut dyn Source,
    world: &mut dyn World,
    asked: &Asked<'_>,
    request: &OverrideRequest,
    write: bool,
) -> Result<String, CliError> {
    if !write {
        let busy = if asked.json { Ok(Default::default()) } else { utilisation(source, asked.gpu) };
        let words = text::apply_now_words(request.proof, &busy);
        return apply::preview(source, asked.gpu, asked.named, request, asked.json, Some(&words));
    }
    let (reply, state) = apply::send(source, asked.gpu, request)?;
    let mut chain = Chain::new("override apply --now", source.name(), asked);
    chain.wrote(&reply, &state);
    if state.status != OverrideStatus::Written {
        let line = format!(
            "The service did not leave the override written ({}), so the driver was not reloaded.",
            text::status_name(state.status)
        );
        return chain.finish(&state, &line, "not_written", false);
    }
    let mut link = Link::new(source);
    let reloaded = match reload(&mut link, world, asked.gpu, Some(&state)) {
        Ok(reloaded) => reloaded,
        Err(error) => return Err(chain.stopped(&state, &error)),
    };
    chain.reloaded(&reloaded);
    if !request.proof || reloaded.ending() != Ending::ProofPassed {
        return chain.finish_reload(&reloaded);
    }
    // The wait has made the link stale: the removal goes through a new
    // connection, never the one the reload's end was read on.
    remove_then_reload(&mut link, world, chain, Some(reloaded.state().clone()), true)
}

/// `override remove --now` for the GPU of `asked`: without `yes` (`--yes`)
/// the state, with what the removal and the reload do; with it the removal,
/// the reload and the wait.
pub(crate) fn remove(
    source: &mut dyn Source,
    world: &mut dyn World,
    asked: &Asked<'_>,
    yes: bool,
) -> Result<String, CliError> {
    if !yes {
        let before = Before::read(source, asked.gpu)?;
        if asked.json {
            return Ok(before.json());
        }
        return Ok(text::remove_preview(source.name(), asked, &before));
    }
    let chain = Chain::new("override remove --now", source.name(), asked);
    remove_then_reload(&mut Link::new(source), world, chain, None, false)
}

/// Removes this app's values and, while the removal is pending, reloads
/// the driver and waits. `before` is the state the earlier steps left,
/// shown if the removal fails after them; `None` when the removal is the
/// first step, whose failure is passed on as it is (nothing was done).
/// `proof` says that this ends the proof's chain, which is done when the
/// driver reports the factory value again.
fn remove_then_reload(
    link: &mut Link<'_>,
    world: &mut dyn World,
    mut chain: Chain<'_>,
    before: Option<OverrideState>,
    proof: bool,
) -> Result<String, CliError> {
    let gpu = chain.asked.gpu;
    let removed = deliver_removal(link, world, gpu, before.as_ref());
    let (reply, state, left) = match (removed, before) {
        (Ok(removed), _) => removed,
        (Err(error), None) => return Err(error),
        (Err(error), Some(before)) => return Err(chain.stopped(&before, &error)),
    };
    chain.removed(&reply, &state, &left);
    if state.status != OverrideStatus::RemovalPending {
        return after_removal_without_reload(chain, &state, proof);
    }
    let reloaded = match reload(link, world, gpu, Some(&state)) {
        Ok(reloaded) => reloaded,
        Err(error) => return Err(chain.stopped(&state, &error)),
    };
    chain.reloaded(&reloaded);
    if proof && reloaded.ending() == Ending::Removed {
        return chain.finish(reloaded.state(), PROOF_DONE, "proof_done", true);
    }
    chain.finish_reload(&reloaded)
}

/// Asks the service through `link` to delete this app's values on `gpu`:
/// the reply as it came, the state in it and the values it left alone.
/// `before` is the state at the last read, for the message when the request
/// never gets through. Also what `service uninstall --reload-driver` sends
/// ([`super::unload`]).
pub(crate) fn deliver_removal(
    link: &mut Link<'_>,
    world: &mut dyn World,
    gpu: &crate::tune::Gpu,
    before: Option<&OverrideState>,
) -> Result<(Value, OverrideState, Vec<KeyValue>), CliError> {
    let request = Request {
        method: Method::RemoveOverride,
        params: json!({ "gpu": gpu.id }),
        command: remove::REMOVE_COMMAND,
        gpu,
    };
    // A removal is sent again as it is when its connection was lost before
    // an answer: one that already happened answers with the state it left.
    let reply = match link.deliver(world, &request, before)? {
        Delivered::Answer(reply) => reply,
        Delivered::UnderWay(state) | Delivered::Ended(state) => {
            json!({ "state": state, "left": [] })
        }
    };
    let (state, left) = remove::parse(&reply, gpu)?;
    Ok((reply, state, left))
}

/// Whether a removal that answered with `status` deleted none of this
/// app's values: the override is still written or in force, or the journal
/// cannot be read. Any other status but `removal_pending` means that the
/// values are gone and the driver holds none of them. Pure.
pub(crate) fn deleted_none(status: OverrideStatus) -> bool {
    matches!(
        status,
        OverrideStatus::Written
            | OverrideStatus::OnTrial
            | OverrideStatus::Kept
            | OverrideStatus::Unknown
    )
}

/// The last line of a proof that ran to its end.
pub(crate) const PROOF_DONE: &str = "The proof is done: it passed, and once it was removed the \
                                     driver reports the factory value again (none).";

/// The removal left nothing pending, so there is nothing to reload. For
/// `override remove --now` that is done when GPUTuner's values are gone,
/// and stopped when the service deleted none of them; for the proof's chain
/// it is a step that did not end as it should.
fn after_removal_without_reload(
    chain: Chain<'_>,
    state: &OverrideState,
    proof: bool,
) -> Result<String, CliError> {
    let kept = deleted_none(state.status);
    if !kept && !proof {
        return chain.finish(
            state,
            "There is nothing to reload: the driver holds none of GPUTuner's values.",
            "nothing_to_reload",
            true,
        );
    }
    let line = format!(
        "The removal left nothing pending ({}), so the driver was not reloaded.",
        text::status_name(state.status)
    );
    chain.finish(state, &line, "not_pending", false)
}
