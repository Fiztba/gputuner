//! What `gputuner override apply` prints for people: without `--yes`, the
//! plan, what to do if the machine does not come back, and the command that
//! writes it; with `--yes`, what was written, that nothing changes for the
//! GPU until the driver loads again (a reload, or the next restart of
//! Windows), and how to take it back.

use std::fmt::Write as _;

use gt_core::{OverridePlan, OverrideRequest, OverrideState};

use crate::ceiling::plan::text::{body, verdict};
use crate::ceiling::text::{
    own_kind, restart_words, status_words, written_value_lines, BOTH_WAYS,
};
use crate::tune::{when, Gpu};

/// What to do if the machine does not come back after the restart that
/// puts an override in effect ("If the machine does not come back" in the
/// contract), in a few plain lines. Shown before every override is written,
/// and again after.
pub(crate) const RECOVERY: &str = "\
If Windows does not come back after the restart:
  1. Start Windows in Safe Mode (Windows offers it by itself after starts that failed). The
     NVIDIA driver is not loaded there. The GPUTuner service, when it is registered for Safe
     Mode ('gputuner service install' registers it; 'gputuner service status' says whether
     it is), removes the override there by itself. The next normal start is at the factory
     values.
  2. Where the service does not run, from an administrator terminal, in Safe Mode or not:
       gputuner override remove --offline --yes
     It needs neither the service nor the NVIDIA driver, and deletes the values GPUTuner
     wrote.
  3. Or by hand, in the registry editor: delete the romOverride values under the display
     adapter's class key, in its subkey (0000, 0001, ...) whose DriverDesc names the GPU. The
     class key is HKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Control\\Class\\
     {4d36e968-e325-11ce-bfc1-08002be10318}. Delete nothing else there.";

/// How to take an override back.
pub(crate) const TAKE_BACK: &str =
    "To take it back: gputuner override remove (from an elevated administrator terminal)";

/// A number of thousandths (milliwatts, milliamperes) as the command line
/// takes it: `230`, `280.5`, `20.125`.
fn decimal(thousandths: u32) -> String {
    let (whole, part) = (thousandths / 1000, thousandths % 1000);
    if part == 0 {
        return whole.to_string();
    }
    let digits = format!("{part:03}");
    format!("{whole}.{}", digits.trim_end_matches('0'))
}

/// The command line that writes `request` on the GPU `gpu`: the same
/// options, with `--yes`. `--gpu` is added when the command named one.
pub(crate) fn command_line(request: &OverrideRequest, gpu: Option<&str>) -> String {
    let mut line = String::from("gputuner override apply");
    if request.proof {
        line.push_str(" --proof");
    }
    let named = [
        ("--power", request.power_ceiling_mw),
        ("--core-amps", request.core_rail_ceiling_ma),
        ("--input-amps", request.input_current_ceiling_ma),
    ];
    for (option, value) in named {
        if let Some(value) = value {
            let _ = write!(line, " {option} {}", decimal(value));
        }
    }
    for warning in &request.acknowledged {
        let _ = write!(line, " --acknowledge {}", warning.as_str());
    }
    if let Some(gpu) = gpu {
        let _ = write!(line, " --gpu {gpu}");
    }
    line.push_str(" --yes");
    line
}

/// `line`, a command that ends in `--yes`, with `--now` before it.
pub(crate) fn with_now(line: &str) -> String {
    match line.strip_suffix(" --yes") {
        Some(start) => format!("{start} --now --yes"),
        None => format!("{line} --now"),
    }
}

/// `override apply` without `--yes` on `gpu`, read through `source`: the
/// plan of `request`, what to do if the machine does not come back, and the
/// command that writes it. `named` says that the command named the GPU.
/// With `now` (`--now`), the words that say that the driver will be
/// reloaded once the values are written and what that does; the command
/// that writes it then carries `--now`.
pub(crate) fn preview_with(
    source: &str,
    gpu: &Gpu,
    named: bool,
    request: &OverrideRequest,
    plan: &OverridePlan,
    now: Option<&str>,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "GPUTuner power-ceiling override apply (source: {source})");
    body(&mut out, &gpu.label(), request, plan);
    let _ = writeln!(out, "\n{}", verdict(plan));
    let _ = writeln!(out, "\n{RECOVERY}");
    let mut line = command_line(request, named.then_some(gpu.id.as_str()));
    if let Some(words) = now {
        let _ = writeln!(out, "\n{}", words.trim_end());
        line = with_now(&line);
    }
    if plan.can_apply() {
        let _ = writeln!(out, "\nNothing was written. To write it, run from this terminal:");
    } else {
        let _ = writeln!(
            out,
            "\nNothing was written. Once nothing stands in the way, this writes it:"
        );
    }
    let _ = writeln!(out, "  {line}");
    out
}

/// `override apply --yes` on the GPU `label`, read through `source`: what
/// the service says was written, the restart, how to take it back, and what
/// to do if the machine does not come back.
pub fn written(source: &str, label: &str, state: &OverrideState) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "GPUTuner power-ceiling override apply (source: {source})");
    let _ = writeln!(out, "\nGPU {label}");
    let _ = writeln!(out, "  what this app has done: {}", status_words(state));
    match &state.own {
        Some(own) => {
            let _ = writeln!(
                out,
                "  written to the GPU's driver key: {}, at {}",
                own_kind(own),
                when::utc(own.written_at_unix_s)
            );
            written_value_lines(&mut out, &own.values, "    ");
            if own.restart_needed {
                let _ = writeln!(
                    out,
                    "\nNothing changes for the GPU until the driver loads again: it reads these \
                     values only when it loads. It loads again with {BOTH_WAYS}."
                );
            } else {
                let _ = writeln!(out, "\nLoad of the driver: {}.", restart_words(false));
            }
        }
        None => {
            let _ = writeln!(
                out,
                "  the service's answer does not say what was written; 'gputuner override' shows \
                 what is in the GPU's driver key"
            );
            let _ = writeln!(
                out,
                "\nNothing changes for the GPU until the driver loads again: it reads override \
                 values only when it loads. It loads again with {BOTH_WAYS}."
            );
        }
    }
    let _ = writeln!(out, "{TAKE_BACK}");
    let _ = writeln!(out, "\n{RECOVERY}");
    out
}
