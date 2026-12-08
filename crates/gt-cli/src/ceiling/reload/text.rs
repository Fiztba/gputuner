//! What the commands that reload the graphics driver print for people:
//! what a reload does, before anything is changed; one line on what came
//! of a reload; and, where a command stopped, which command takes the
//! values away.

use std::fmt::Write as _;

use gt_core::{OverrideState, OverrideStatus};

use super::{Asked, Before, Busy, Ending, RELOAD_COMMAND};
use crate::ceiling::text::{state_lines, status_words};
use crate::tune::when;

/// What a reload does, said before every one.
pub(crate) const RELOAD_DOES: &str = "What a reload does: the service restarts the GPU's display \
                                      adapter, so that the graphics driver loads again and reads \
                                      the values in its key. The screen may go black for a moment, \
                                      and a program that is using the GPU at that moment may lose \
                                      its picture or end: save its work, or close it, first.";

/// The other way, said wherever a reload is offered.
pub(crate) const OR_RESTART: &str =
    "Or restart Windows instead, which loads the graphics driver as well.";

/// The GPU's utilisation, in words, when it is not idle or cannot be told;
/// `None` when it is idle.
pub(crate) fn busy_line(busy: &Result<Busy, String>) -> Option<String> {
    let busy = match busy {
        Ok(busy) if busy.idle() => return None,
        Ok(busy) => busy,
        Err(why) => {
            return Some(format!(
                "How busy the GPU is could not be told from the latest telemetry ({why})."
            ))
        }
    };
    let mut parts = Vec::new();
    let named = [("graphics", busy.graphics), ("video encoder", busy.encoder), ("video decoder", busy.decoder)];
    for (what, percent) in named {
        if let Some(percent) = percent.filter(|p| *p > 0) {
            parts.push(format!("{what} {percent} %"));
        }
    }
    Some(format!(
        "The GPU is not idle in the latest telemetry: {}. A program is using it.",
        parts.join(", ")
    ))
}

/// What a reload would do for the override in `state`, or why there is
/// nothing to reload. `None` when there is something to reload.
fn nothing_to_reload(state: &OverrideState) -> Option<String> {
    match state.status {
        OverrideStatus::Written | OverrideStatus::RemovalPending => None,
        _ => Some(format!(
            "There is nothing to reload for: a reload is for an override that is written or whose \
             removal is pending, and this one is {} ({}).",
            short_status(state.status),
            status_name(state.status)
        )),
    }
}

/// What a reload is for, for the override in `state`.
fn reload_for(state: &OverrideState) -> &'static str {
    match state.status {
        OverrideStatus::RemovalPending => {
            "Here it lets go of the values that were deleted from the GPU's driver key: the service \
             then checks that the driver reports the factory values again."
        }
        _ => {
            "Here it loads the override written to the GPU's driver key: the service then checks at \
             once what the driver reports, and the override is in force, on trial, when exactly the \
             planned change shows and nothing else moved."
        }
    }
}

/// A status in a few words.
fn short_status(status: OverrideStatus) -> &'static str {
    match status {
        OverrideStatus::None => "not there",
        OverrideStatus::Written => "written",
        OverrideStatus::RemovalPending => "removal pending",
        OverrideStatus::OnTrial => "in force, on trial",
        OverrideStatus::Kept => "in force, kept",
        OverrideStatus::Ineffective => "closed as ineffective",
        OverrideStatus::Unexpected => "closed as unexpected",
        OverrideStatus::RemovedAtStart => "removed at start",
        OverrideStatus::IdentityChanged => "closed because the GPU's identity changed",
        OverrideStatus::RemovedInSafeMode => "removed in Safe Mode",
        OverrideStatus::RemovedExternally => "removed externally",
        OverrideStatus::ReloadFailed => "closed as reload failed",
        OverrideStatus::Unknown => "not known",
    }
}

/// A status's wire name.
pub(crate) fn status_name(status: OverrideStatus) -> String {
    serde_json::to_value(status)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| format!("{status:?}"))
}

/// `override reload` without `--yes` for the GPU of `asked`, read through
/// `source`: the state, what a reload does and how busy the GPU is, and how
/// to go on. Nothing was changed.
pub fn preview(source: &str, asked: &Asked<'_>, before: &Before) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "GPUTuner power-ceiling override reload (source: {source})");
    state_lines(&mut out, &asked.gpu.label(), &before.state);
    let _ = writeln!(out, "\n{RELOAD_DOES}");
    if let Some(line) = busy_line(&before.busy) {
        let _ = writeln!(out, "{line}");
    }
    if let Some(why) = nothing_to_reload(&before.state) {
        let _ = writeln!(out, "{why}");
        let _ = writeln!(out, "\nNothing was changed.");
        return out;
    }
    let _ = writeln!(out, "{}", reload_for(&before.state));
    let _ = writeln!(
        out,
        "\nNothing was changed. To reload the graphics driver now, run from this terminal:"
    );
    let _ = writeln!(out, "  gputuner {RELOAD_COMMAND} --yes{}", asked.gpu_flag());
    let _ = writeln!(out, "{OR_RESTART}");
    out
}

/// `override remove --now` without `--yes` for the GPU of `asked`, read
/// through `source`: the state, what the removal and the reload do and how
/// busy the GPU is, and the command that does it. Nothing was changed.
pub fn remove_preview(source: &str, asked: &Asked<'_>, before: &Before) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "GPUTuner power-ceiling override remove --now (source: {source})");
    state_lines(&mut out, &asked.gpu.label(), &before.state);
    let _ = writeln!(
        out,
        "\nWith --now, the service deletes GPUTuner's values from the GPU's driver key and then \
         reloads the graphics driver at once, so that the driver reports the factory values again \
         without a restart of Windows; the command waits for that."
    );
    let _ = writeln!(out, "{RELOAD_DOES}");
    if let Some(line) = busy_line(&before.busy) {
        let _ = writeln!(out, "{line}");
    }
    let _ = writeln!(
        out,
        "\nNothing was changed. To remove the override and reload the driver now, run from this \
         terminal:"
    );
    let _ = writeln!(out, "  gputuner override remove --now --yes{}", asked.gpu_flag());
    let _ = writeln!(
        out,
        "Or 'gputuner override remove{}' alone, and the driver lets go of the values at the next \
         restart of Windows.",
        asked.gpu_flag()
    );
    out
}

/// What `override apply --now` without `--yes` adds to the plan: that the
/// driver will be reloaded once the values are written, and what that does;
/// for the proof, that the whole proof runs.
pub(crate) fn apply_now_words(proof: bool, busy: &Result<Busy, String>) -> String {
    let mut out = String::new();
    if proof {
        let _ = writeln!(
            out,
            "With --now the whole proof runs at once: the value is written, the graphics driver is \
             reloaded and the service checks what it reports; once the proof has passed, the value \
             is removed, the driver is reloaded again, and the command checks that the factory \
             value is back. After each step it says what happened, and it stops where a step does \
             not end as it should."
        );
    } else {
        let _ = writeln!(
            out,
            "With --now, once the values are written, the graphics driver is reloaded at once and \
             the command waits for what came of it."
        );
    }
    let _ = writeln!(out, "{RELOAD_DOES}");
    if let Some(line) = busy_line(busy) {
        let _ = writeln!(out, "{line}");
    }
    out
}

/// The step line of a reload: what Windows answered, and when it began.
pub(crate) fn reload_step(begun: &OverrideState, ending: Ending) -> String {
    if ending == Ending::WindowsRestartNeeded {
        return "Reload of the graphics driver: Windows answered that it cannot restart the display \
                adapter now, so a restart of Windows is needed (windows_restart_needed)."
            .to_owned();
    }
    let at = begun
        .reload_begun_at_unix_s
        .map_or_else(String::new, |at| format!(", begun at {}", when::utc(at)));
    format!(
        "Reload of the graphics driver: the service restarted the display adapter{at}; what came \
         of it: {}.",
        short(ending)
    )
}

/// How a reload ended, in a few words.
pub(crate) fn short(ending: Ending) -> String {
    match ending {
        Ending::ProofPassed => "the proof passed".to_owned(),
        Ending::InForce => "the override is in force".to_owned(),
        Ending::Removed => "the driver reports the factory values again".to_owned(),
        Ending::Closed(status) | Ending::StillWaiting(status) | Ending::Other(status) => {
            format!("{} ({})", short_status(status), status_name(status))
        }
        Ending::WindowsRestartNeeded => "a restart of Windows is needed".to_owned(),
        Ending::TimedOut => "no end within 90 s".to_owned(),
    }
}

/// The line that says what came of a reload, `why` being what the wait saw
/// last when it ran out of time. `flag` is ` --gpu <id>` or nothing.
pub(crate) fn ending_line(
    ending: Ending,
    state: &OverrideState,
    why: Option<&str>,
    flag: &str,
) -> String {
    match ending {
        Ending::ProofPassed => "What came of the reload: the proof passed. The driver loaded the \
                                value and reported exactly the planned change, and nothing else \
                                moved (on_trial)."
            .to_owned(),
        Ending::InForce if state.status == OverrideStatus::Kept => {
            "What came of the reload: the override is in force, and kept (kept).".to_owned()
        }
        Ending::InForce => "What came of the reload: the override is in force, on trial. The \
                            driver loaded the values and reported exactly the planned change, and \
                            nothing else moved (on_trial)."
            .to_owned(),
        Ending::Removed if state.foreign_removed.as_ref().is_some_and(|f| {
            f.after_load.as_ref().is_some_and(|after| !after.at_factory)
        }) =>
        {
            let why = state.foreign_removed.as_ref().and_then(|f| f.after_load.as_ref());
            format!(
                "What came of the reload: the driver loaded again without the values GPUTuner did \
                 not write; whether it reports the factory values could not be checked: {} (none).",
                why.map_or("", |after| after.text.as_str())
            )
        }
        Ending::Removed if state.foreign_removed.is_some() => "What came of the reload: the \
                            values GPUTuner did not write are removed, and the driver reports the \
                            factory values of the firmware image again (none)."
            .to_owned(),
        Ending::Removed => "What came of the reload: the override is removed, and the driver \
                            reports the factory values again (none)."
            .to_owned(),
        Ending::Closed(OverrideStatus::Ineffective) => {
            "What came of the reload: closed as ineffective. The maximum the values set did not \
             move, so the override does not work on this machine; the service deleted the \
             values, and reloaded the driver once more only if it held a part of them \
             (ineffective)."
                .to_owned()
        }
        Ending::Closed(OverrideStatus::Unexpected) => {
            "What came of the reload: closed as unexpected. The driver reported a change that was \
             not planned; the service deleted the values and reloaded the driver once more \
             (unexpected)."
                .to_owned()
        }
        Ending::Closed(_) => "What came of the reload: closed as reload failed. The display \
                              adapter did not come back as it should; the service deleted the \
                              values and restarted the adapter once more. If the screen or the GPU \
                              is still not back, restart Windows (reload_failed)."
            .to_owned(),
        Ending::StillWaiting(OverrideStatus::RemovalPending) => {
            "What came of the reload: still waiting. The driver loaded again but still reports the \
             values that were deleted, so the removal is still pending (removal_pending)."
                .to_owned()
        }
        Ending::StillWaiting(_) => "What came of the reload: still waiting. The driver loaded \
                                    again but reports the factory values, so the override is \
                                    written and not in force (written)."
            .to_owned(),
        Ending::Other(_) => format!("What came of the reload: {}.", status_words(state)),
        Ending::WindowsRestartNeeded => format!(
            "Windows answered that it cannot restart the display adapter now: this machine needs a \
             restart of Windows for the driver to load again. Nothing else was done, and the \
             override stays {} ({}).",
            short_status(state.status),
            status_name(state.status)
        ),
        Ending::TimedOut => format!(
            "No end within 90 s: {}. The service goes on by itself; to look again: gputuner \
             override{flag}",
            why.unwrap_or("the state did not say what came of the reload")
        ),
    }
}

/// Which command takes the values away from where `state` stands, said
/// where a command stopped. `flag` is ` --gpu <id>` or nothing.
pub(crate) fn take_away(state: &OverrideState, flag: &str) -> String {
    match state.status {
        OverrideStatus::None => "Nothing of GPUTuner's is left to take away.".to_owned(),
        OverrideStatus::Written => format!(
            "GPUTuner's values are in the GPU's driver key, and the driver has not loaded them. To \
             take them away: gputuner override remove{flag} (from an elevated administrator \
             terminal)."
        ),
        OverrideStatus::OnTrial | OverrideStatus::Kept => format!(
            "GPUTuner's values are in force. To take them away: gputuner override remove --now \
             --yes{flag}, or 'gputuner override remove{flag}' and a restart of Windows (from an \
             elevated administrator terminal)."
        ),
        OverrideStatus::RemovalPending => format!(
            "GPUTuner's values are deleted from the GPU's driver key, but the driver holds them \
             until it loads again: gputuner override reload --yes{flag} (from an elevated \
             administrator terminal), or a restart of Windows."
        ),
        OverrideStatus::Ineffective
        | OverrideStatus::Unexpected
        | OverrideStatus::RemovedAtStart
        | OverrideStatus::IdentityChanged
        | OverrideStatus::RemovedInSafeMode
        | OverrideStatus::ReloadFailed => {
            "The service has already deleted GPUTuner's values from the GPU's driver key. Where the \
             driver still reports them ('gputuner override' shows what it reports), a restart of \
             Windows brings the factory values back."
                .to_owned()
        }
        OverrideStatus::RemovedExternally => {
            "GPUTuner's values are no longer in the GPU's driver key as it wrote them; 'gputuner \
             override' shows what is there."
                .to_owned()
        }
        OverrideStatus::Unknown => {
            "The override journal cannot be read, so the service writes and deletes nothing. \
             'gputuner override' shows what is in the GPU's driver key; without the service, \
             'gputuner override remove --offline' from an administrator terminal shows what the \
             offline removal would delete."
                .to_owned()
        }
    }
}
