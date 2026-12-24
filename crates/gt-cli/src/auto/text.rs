//! What `gputuner tune auto` prints.

use std::fmt::Write as _;

use gt_core::search::{
    offset_words, SearchFailure, SearchFault, SearchGoal, SearchOutcome, SearchResult, SearchRun,
    SearchStage, SearchState,
};
use gt_core::validation::lasted_words;
use gt_core::vf::millivolts_text;

use crate::tune::when;

/// What it does, said before it is started.
const WHAT_IT_DOES: &str = "\
The auto-tuner finds how far a clock of this GPU can go. It raises it step by step until
something fails, tests what held for 20 min, and measures what that gains. What comes out is
applied as a profile, on trial.

  faster   The highest core clock that holds. Nothing else is changed.
  quieter  The speed of the GPU's own settings for less power: with a voltage limit, and with a
           lower power limit where it can be changed.
  memory   The highest memory clock that holds and still makes the memory faster. Everything
           else stays, so search the core clock first, keep it, and then this.

It takes 40 to 50 min at full power, longer when values fail. The screen may go black for a
moment, and programs that use the GPU may close or freeze, so save your work and close games
first. Leave the power adapter plugged in, stay signed in, and do not use the GPU for anything
else meanwhile.
";

/// What a stage does with the value under way.
fn stage_words(run: &SearchRun) -> String {
    let offset = offset_words(run.offset_khz);
    match run.stage {
        SearchStage::Settling if run.failures.is_empty() && run.goal == SearchGoal::Memory => {
            "warming the GPU up, 5 to 9 min".to_owned()
        }
        SearchStage::Settling if run.failures.is_empty() => {
            "warming the GPU up at its own settings, 5 to 9 min".to_owned()
        }
        SearchStage::Settling => "warming up again".to_owned(),
        SearchStage::Climbing => format!("trying {offset}{}", gain_words(run)),
        SearchStage::Proving => format!("testing {offset}{} for 20 min", power_words(run)),
        SearchStage::Fitting | SearchStage::Comparing => {
            format!("comparing {offset}{} with the GPU's own settings, about 3 min", power_words(run))
        }
        SearchStage::Recovering => "waiting for the graphics driver".to_owned(),
    }
}

/// How fast the memory was at the last value that held, after the value.
fn gain_words(run: &SearchRun) -> String {
    let Some((held, gain)) = run.held_khz.zip(run.memory_gain_hundredths) else { return String::new() };
    let than = if gain < 0 { "slower" } else { "faster" };
    let percent = f64::from(gain.abs()) / 100.0;
    format!("; at {} the memory is {percent:.1} % {than}", offset_words(held))
}

/// The power limit a search has set for the step, after the value.
fn power_words(run: &SearchRun) -> String {
    run.power_limit_mw.map(|mw| format!(" at {} W", watts(mw))).unwrap_or_default()
}

fn watts(mw: u32) -> u32 {
    (mw + 500) / 1000
}

/// How a value failed, in a sentence.
fn failure_words(failure: &SearchFailure) -> String {
    let offset = offset_words(failure.offset_khz);
    match failure.fault {
        SearchFault::WentDown => format!("{offset} failed: the machine went down"),
        SearchFault::Stopped => format!("{offset} counts as failed: you stopped it there"),
        SearchFault::Wrong | SearchFault::Reset => format!("{offset} failed: {}", failure.detail),
    }
}

/// What has been said of a search under way, so that each thing is said once.
#[derive(Debug, Default)]
pub(crate) struct Said {
    failures: usize,
    stage: Option<(SearchStage, i32, Option<u32>)>,
}

impl Said {
    /// What is new in `state`, a line each.
    pub(crate) fn new_lines(&mut self, state: &SearchState) -> Vec<String> {
        let Some(run) = &state.run else { return Vec::new() };
        let mut lines: Vec<String> = run.failures.iter().skip(self.failures).map(failure_words).collect();
        self.failures = run.failures.len();
        let now = Some((run.stage, run.offset_khz, run.power_limit_mw));
        if self.stage != now {
            self.stage = now;
            lines.push(stage_words(run));
        }
        lines
    }
}

/// Where the profile that holds a result stands now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Standing {
    /// Applied, and not kept yet.
    OnTrial,
    /// Applied and kept.
    Kept,
    /// Not applied.
    NotApplied,
    /// It could not be asked.
    Unknown,
}

/// What can be done with a result, by where its profile stands.
fn standing_words(standing: Standing) -> &'static str {
    match standing {
        Standing::OnTrial => {
            "  It is applied, on trial. To keep it: gputuner profile keep. To put it back: gputuner \
             tune revert\n"
        }
        Standing::Kept => "  It is applied and kept. To put it back: gputuner tune revert\n",
        Standing::NotApplied => "  It is not applied now.\n",
        Standing::Unknown => "",
    }
}

/// What a search came to, below its first line.
fn came_to(out: &mut String, result: &SearchResult, standing: Standing, now_unix_s: u64) {
    let _ = writeln!(out, "  {}", result.detail);
    if let Some(before) = &result.failed_before {
        let when = when::ago(now_unix_s, before.at_unix_s).unwrap_or_else(|| "before".to_owned());
        let after = if before.after_s > 0 {
            format!(", after {}", lasted_words(before.after_s))
        } else {
            String::new()
        };
        let _ = writeln!(
            out,
            "  CAREFUL: {} failed a test {when}{after}, so this may fail as well",
            offset_words(before.offset_khz)
        );
    }
    if result.outcome == SearchOutcome::Found {
        out.push_str(standing_words(standing));
    }
    let failed: Vec<String> = result
        .failures
        .iter()
        .map(|failure| {
            let after = if failure.after_s > 0 {
                format!(" (after {})", lasted_words(failure.after_s))
            } else {
                String::new()
            };
            format!("{}{after}", offset_words(failure.offset_khz))
        })
        .collect();
    if !failed.is_empty() {
        let _ = writeln!(out, "  did not hold: {}", failed.join(", "));
    }
}

fn outcome_words(result: &SearchResult) -> String {
    match (result.outcome, result.offset_khz) {
        (SearchOutcome::Found, Some(offset)) => {
            let voltage = result.limit_uv.map(|uv| format!(", voltage limit {}", millivolts_text(uv)));
            let power = result.power_limit_mw.map(|mw| format!(", power limit {} W", watts(mw)));
            let (voltage, power) = (voltage.unwrap_or_default(), power.unwrap_or_default());
            let clock = if result.goal == SearchGoal::Memory { "memory" } else { "core" };
            format!("{clock} clock {}{voltage}{power}", offset_words(offset))
        }
        (SearchOutcome::Found, None) => "found".to_owned(),
        (SearchOutcome::Nothing, _) => match result.goal {
            SearchGoal::Faster => "nothing faster found".to_owned(),
            SearchGoal::Quieter => "nothing that saves power found".to_owned(),
            SearchGoal::Memory => "no faster memory clock found".to_owned(),
        },
        (SearchOutcome::OwnErrors, _) => "FAILED at its own settings".to_owned(),
        (SearchOutcome::Stopped, _) => "stopped".to_owned(),
        (SearchOutcome::Ended, _) => "not finished".to_owned(),
    }
}

/// The report of a search that has just ended on `gpu`.
pub(crate) fn report(gpu: &str, result: &SearchResult) -> String {
    let mut out = format!("Auto-tuner on GPU {gpu}: {}\n", outcome_words(result));
    // It has just been applied, and nobody has kept it yet.
    came_to(&mut out, result, Standing::OnTrial, result.at_unix_s);
    out
}

/// `gputuner tune auto`: how it stands, and what it does when none is under
/// way. `standing` is where the last result's profile stands.
pub(crate) fn show(state: &SearchState, standing: Standing, now_unix_s: u64) -> String {
    let mut out = String::new();
    if let Some(run) = &state.run {
        let stopping = if run.stopping { ", stopping" } else { "" };
        let _ = writeln!(out, "The auto-tuner is at work on GPU {}: {}{stopping}", run.gpu, stage_words(run));
        let _ = writeln!(out, "  about {} min left", run.left_s.div_ceil(60));
        if let Some(held) = run.held_khz {
            let _ = writeln!(out, "  highest that held: {}", offset_words(held));
        }
        for failure in &run.failures {
            let _ = writeln!(out, "  {}", failure_words(failure));
        }
        out.push_str("To stop it: gputuner tune auto stop\n");
        return out;
    }
    if let Some(left) = &state.left {
        let what = match left.stopped {
            true => "The auto-tuner was stopped at",
            false => "The machine went down while the auto-tuner tried",
        };
        let _ = writeln!(
            out,
            "{what} {} on GPU {}. Nothing of it is applied.\n\
             To go on below that: gputuner tune auto continue --yes\n\
             To forget it:        gputuner tune auto discard\n",
            offset_words(left.offset_khz),
            left.gpu
        );
    }
    if let Some(last) = &state.last {
        let ago = when::ago(now_unix_s, last.at_unix_s).map(|ago| format!(", {ago}"));
        let _ = writeln!(out, "Last result, on GPU {}{}: {}", last.gpu, ago.unwrap_or_default(), outcome_words(last));
        came_to(&mut out, last, standing, now_unix_s);
        out.push('\n');
    }
    out.push_str(WHAT_IT_DOES);
    out.push_str(
        "\nTo start it: gputuner tune auto faster --yes\n         or: gputuner tune auto quieter --yes\n         \
         or: gputuner tune auto memory --yes\n",
    );
    out
}
