//! What clients see of the cap ([`CpuCapState`]), worked out from the
//! journal and a fresh read of the power plan, and why it may not be set.

use gt_core::cpu_cap::{
    lowest_cap, CpuCapState, CpuCapStatus, CPU_CAP_FLOOR_MHZ, CPU_CAP_STEP_MHZ,
};

use super::{CpuCap, Ctx};
use crate::tuning::store::Phase;

/// Why an engine that was given no power plan has no cap.
pub const NO_POWER_PLAN: &str = "this engine was given no power plan to read or write";
/// Why the cap is not set in Safe Mode.
pub const CAP_SAFE_MODE: &str =
    "Windows is running in Safe Mode, where GPUTuner changes nothing, so the cap cannot be set";

/// Why the cap cannot be set by an engine with no data folder it writes.
pub(crate) fn no_folder(memory_reason: &str) -> String {
    format!(
        "the cap on the processor's frequency is set only through the installed service, which \
         keeps its journal: {memory_reason}"
    )
}

/// What a fresh read of the power plan found.
pub(super) struct Read {
    /// The active plan's id, or why it could not be read.
    pub(super) plan: Result<String, String>,
    /// Its caps on mains, or why they could not be read.
    pub(super) mains: Result<gt_core::cpu_cap::ClassCaps, String>,
}

impl CpuCap {
    /// The state as clients see it: from the journal in memory and a fresh
    /// read of the power plan. Reads, and writes nothing.
    ///
    /// It is `unavailable`, with the reason, for an engine with no power
    /// plan, in Safe Mode, for an engine with no data folder it writes (the
    /// command line's direct mode), when the journal cannot be read, when
    /// the active plan or its caps cannot be read, and when Windows does not
    /// report a nominal frequency above the floor. Otherwise it is `applied`
    /// while the journal holds an applied entry, and `none` without one. The
    /// applied values are shown whenever the journal holds an applied entry,
    /// whatever the status.
    pub(crate) fn state(&self, ctx: &Ctx<'_>) -> CpuCapState {
        let read = read_plan(ctx);
        let file = self.file();
        let entry = file.as_ref().ok().and_then(|file| file.entry.clone());
        let applied = entry.filter(|entry| entry.phase == Phase::Applied);
        let mut state = CpuCapState {
            status: CpuCapStatus::None,
            reason: None,
            plan: read.as_ref().and_then(|read| read.plan.clone().ok()),
            mains_mhz: read.as_ref().and_then(|read| read.mains.clone().ok()),
            applied_mhz: applied.as_ref().map(|entry| entry.applied_mhz),
            before_mhz: applied.as_ref().map(|entry| entry.before_mhz),
            applied_at_unix_s: applied.as_ref().map(|entry| entry.applied_at_unix_s),
            floor_mhz: CPU_CAP_FLOOR_MHZ,
            step_mhz: CPU_CAP_STEP_MHZ,
            highest_mhz: None,
            last_incident: self.incident(),
        };
        // The upper end is what was there before this app's first change:
        // the journal's while a cap is applied in the active plan, else what
        // the plan holds now.
        state.highest_mhz = match (&applied, &state.plan) {
            (Some(entry), Some(plan)) if &entry.plan == plan => lowest_cap(&entry.before_mhz),
            _ => state.mains_mhz.as_ref().and_then(lowest_cap),
        };
        match unavailable(ctx, read.as_ref(), file.as_ref().err()) {
            Some(reason) => {
                state.status = CpuCapStatus::Unavailable;
                state.reason = Some(reason);
            }
            None if applied.is_some() => state.status = CpuCapStatus::Applied,
            None => {}
        }
        state
    }
}

/// Reads the active plan and its caps on mains; `None` without a plan.
pub(super) fn read_plan(ctx: &Ctx<'_>) -> Option<Read> {
    let power = ctx.plan?;
    let plan = power.active_plan();
    let mains = match &plan {
        Ok(id) => power.mains_caps(id),
        Err(why) => Err(why.clone()),
    };
    Some(Read { plan, mains })
}

/// Why the cap cannot be set now, in the order the reasons are looked at;
/// `None` when it can. `read` is a fresh read of the plan, `unreadable` why
/// the journal cannot be read. Reads the nominal frequency, nothing else.
pub(super) fn unavailable(
    ctx: &Ctx<'_>,
    read: Option<&Read>,
    unreadable: Option<&String>,
) -> Option<String> {
    let (Some(power), Some(read)) = (ctx.plan, read) else {
        return Some(NO_POWER_PLAN.to_owned());
    };
    if ctx.safe_mode {
        return Some(CAP_SAFE_MODE.to_owned());
    }
    if ctx.folder().is_none() {
        return Some(no_folder(ctx.home.memory_reason));
    }
    if let Some(why) = unreadable {
        return Some(format!("the cap's journal cannot be used: {why}"));
    }
    if let Err(why) = &read.plan {
        return Some(format!("the active power plan cannot be read: {why}"));
    }
    if let Err(why) = &read.mains {
        return Some(format!(
            "the active power plan's maximum processor frequency cannot be read: {why}"
        ));
    }
    match power.nominal_mhz() {
        None => Some("Windows does not report the processor's nominal frequency".to_owned()),
        Some(nominal) if nominal <= CPU_CAP_FLOOR_MHZ => Some(format!(
            "the processor's nominal frequency, {nominal} MHz, is at or below {CPU_CAP_FLOOR_MHZ} \
             MHz, the lowest cap this app sets"
        )),
        Some(_) => None,
    }
}
