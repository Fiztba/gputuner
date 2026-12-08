//! Uninstall's put-back of a CPU cap that was left in the power plan
//! (`docs/ARCHITECTURE.md`, "Uninstall puts back a CPU cap that was left
//! behind"). The CPU cap is the one thing this app writes that stays in
//! Windows by itself; once the service has stopped and before its
//! registration is deleted, uninstall settles an open entry of the cap's
//! journal by the engine's own code, as the service does at its start.
//!
//! When that does not finish, uninstall stops there and removes nothing
//! more: a registered service is put back, and without one uninstall fails
//! before any program is removed. Every message gives the way out by hand
//! (the `powercfg` commands that take the limit out) and never promises a
//! service that is not there.
//!
//! The power plan is behind [`super::env::WaysOut::put_back_cpu_cap`]; the
//! real one **WRITES THE POWER PLAN**. What is here says what was done and
//! the words of the failures.

use std::path::Path;

use gt_engine::cpu_cap::{SettleFailure, Settled, CPU_CAP_FILE};
use gt_platform::power_plan::{plan_text, FREQUENCY_MAXIMUM, PROCESSOR_SUBGROUP};

use super::env::{CapFailure, CapPutBack, Env};
use super::Progress;

/// The name of the stage in messages, when only the cap was not settled.
pub const STEP: &str = "Putting back GPUTuner's CPU cap";

/// The beginning of every line said about the cap.
const HEAD: &str = "CPU cap in the power plan: ";

/// Whether a service is left that uninstall puts back when it stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    /// The service is registered and is put back as it was.
    PutBack,
    /// No service is registered.
    NotRegistered,
    /// The service is marked for deletion and cannot be changed or put back.
    Marked,
}

/// The engine's report as uninstall says it: its lines without the log's
/// `cap: `, and why it did not finish. Pure.
pub fn from_engine(settled: Settled) -> CapPutBack {
    let lines = settled
        .lines
        .into_iter()
        .map(|line| line.strip_prefix("cap: ").map(str::to_owned).unwrap_or(line))
        .collect();
    let failure = settled.failure.map(|failure| match failure {
        SettleFailure::NotPutBack { plan } => CapFailure::NotPutBack { plan },
        SettleFailure::SetAside { aside, why } => CapFailure::SetAside { aside, why },
        SettleFailure::Unreadable { why } => CapFailure::Unreadable { why },
    });
    CapPutBack { lines, failure }
}

/// Settles an open entry of the cap's journal in `data_dir` and says every
/// line of the report; nothing is said when there is no journal or no open
/// entry. Returns the report.
///
/// The lines that report what did not go as intended are warnings: every
/// line of a settling that did not finish (it says why), and in one that
/// finished every line after the first, which says what was done with the
/// entry; the engine adds after it only that the journal could not be
/// rewritten.
pub fn put_back(env: &Env<'_>, data_dir: &Path, progress: &mut Progress<'_>) -> CapPutBack {
    let done = env.ways_out.put_back_cpu_cap(data_dir);
    for (index, line) in done.lines.iter().enumerate() {
        let line = format!("{HEAD}{line}");
        if done.failure.is_some() || index > 0 {
            progress.warn(line);
        } else {
            progress.say(line);
        }
    }
    done
}

/// What happened, in one or two sentences: that a cap of GPUTuner's may
/// still be in the power plan, and why. Pure.
pub fn cause(failure: &CapFailure, data_dir: &Path) -> String {
    match failure {
        CapFailure::NotPutBack { plan } => format!(
            "Windows did not let GPUTuner's CPU cap be put back in the power plan {plan} (see \
             above), so a cap of GPUTuner's may still be in that plan."
        ),
        CapFailure::SetAside { aside, why } => format!(
            "The record of GPUTuner's CPU cap, {}, could not be read ({why}), so it was set aside \
             as {aside} in the same folder. A cap of GPUTuner's may still be in the power plan, \
             and what the plan held before it is not known.",
            data_dir.join(CPU_CAP_FILE).display()
        ),
        CapFailure::Unreadable { why } => format!(
            "The record of GPUTuner's CPU cap in {} could not be read ({why}), so a cap of \
             GPUTuner's may still be in the power plan.",
            data_dir.display()
        ),
    }
}

/// What uninstall did about it and what to run next, for `service`. Pure.
fn what_now(failure: &CapFailure, service: Service) -> String {
    let again = "run 'gputuner service uninstall' again";
    let stopped = match service {
        Service::PutBack => "So the service was not removed: it was put back as it was, and \
                             uninstall stopped here."
            .to_owned(),
        Service::NotRegistered => "So uninstall stopped here and removed nothing more: no service \
                                   is installed that could put the cap back, and GPUTuner is not \
                                   shown as removed while a cap of its own may be left."
            .to_owned(),
        Service::Marked => "So uninstall stopped here and removed nothing more: the service is \
                            marked for deletion and cannot be put back, and GPUTuner is not shown \
                            as removed while a cap of its own may be left."
            .to_owned(),
    };
    let next = match (failure, service) {
        (CapFailure::NotPutBack { .. }, Service::PutBack) => format!(
            "While it is installed the service puts the cap back at its next start; after that \
             start, {again}."
        ),
        (CapFailure::NotPutBack { .. }, _) => format!("Once the cause is put right, {again}."),
        (CapFailure::SetAside { .. }, _) => {
            format!("Then {again}: it finds no record and goes on.")
        }
        (CapFailure::Unreadable { .. }, _) => {
            format!("An administrator has to put that cause right; then {again}.")
        }
    };
    format!("{stopped} {next}")
}

/// The way out by hand: the commands that set the limit of "Maximum
/// processor frequency" for each group of cores to 0 (no limit), on mains
/// and on battery, in the plan the entry names (the active plan when that
/// is not known), and have Windows take them. The setting ids are those
/// the engine's own power plan code writes. Pure.
pub fn way_out(failure: &CapFailure) -> String {
    let (plan, which) = match failure {
        CapFailure::NotPutBack { plan } => (plan.clone(), format!("the power plan {plan}")),
        _ => ("SCHEME_CURRENT".to_owned(), "the active power plan".to_owned()),
    };
    let subgroup = plan_text(&PROCESSOR_SUBGROUP);
    let mut lines = vec![format!(
        "To take the cap out by hand instead, run these from an administrator terminal. They set \
         \"Maximum processor frequency\" of each group of cores in {which} to 0, which means no \
         limit, on mains and on battery (also where somebody else had set a limit), and have \
         Windows take the plan again; a line for a setting this Windows does not have fails and \
         can be ignored:"
    )];
    for setting in &FREQUENCY_MAXIMUM {
        let setting = plan_text(setting);
        lines.push(format!("  powercfg /setacvalueindex {plan} {subgroup} {setting} 0"));
        lines.push(format!("  powercfg /setdcvalueindex {plan} {subgroup} {setting} 0"));
    }
    lines.push("  powercfg /setactive SCHEME_CURRENT".to_owned());
    lines.push(match failure {
        CapFailure::NotPutBack { .. } => "After that the plan no longer holds what GPUTuner wrote, \
                                          and the next 'gputuner service uninstall' closes the \
                                          record and goes on."
            .to_owned(),
        _ => "After that no cap of GPUTuner's is left in the plan.".to_owned(),
    });
    lines.join("\n")
}

/// The whole message of a failure of the cap alone, for `service`. Pure.
pub fn message(failure: &CapFailure, data_dir: &Path, service: Service) -> String {
    format!("{} {}\n{}", cause(failure, data_dir), what_now(failure, service), way_out(failure))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engines_lines_are_said_without_the_logs_prefix() {
        let settled = Settled {
            lines: vec!["cap: put back".to_owned(), "no prefix".to_owned()],
            failure: Some(SettleFailure::Unreadable { why: "x".to_owned() }),
        };
        assert_eq!(
            from_engine(settled),
            CapPutBack {
                lines: vec!["put back".to_owned(), "no prefix".to_owned()],
                failure: Some(CapFailure::Unreadable { why: "x".to_owned() }),
            }
        );
    }

    #[test]
    fn the_way_out_names_the_engines_settings_and_the_plan() {
        let plan = "381b4222-f694-41f0-9685-ff5bb260df2e";
        let text = way_out(&CapFailure::NotPutBack { plan: plan.to_owned() });
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 9);
        assert_eq!(
            lines[1],
            format!(
                "  powercfg /setacvalueindex {plan} 54533251-82be-4824-96c1-47b60b740d00 \
                 75b0ae3f-bce0-45a7-8c89-c9611c25e100 0"
            )
        );
        assert_eq!(
            lines[6],
            format!(
                "  powercfg /setdcvalueindex {plan} 54533251-82be-4824-96c1-47b60b740d00 \
                 75b0ae3f-bce0-45a7-8c89-c9611c25e102 0"
            )
        );
        assert_eq!(lines[7], "  powercfg /setactive SCHEME_CURRENT");
        assert!(lines[0].contains("to 0, which means no limit"), "{}", lines[0]);
        let text = way_out(&CapFailure::SetAside { aside: "a".into(), why: "b".into() });
        assert!(text.contains("powercfg /setacvalueindex SCHEME_CURRENT "), "{text}");
        assert!(text.contains("in the active power plan"), "{text}");
    }
}
