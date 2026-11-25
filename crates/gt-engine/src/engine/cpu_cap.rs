//! The engine's calls for the cap on the processor's frequency: its state,
//! set, clear, the watch, the start and the stop.
//!
//! These are thin: each hands the engine's data folder, power plan and Safe
//! Mode to [`crate::cpu_cap`], where the rules are. `set_cpu_cap`,
//! `clear_cpu_cap`, the watch, the start and the stop are the engine's only
//! calls that **write the power plan**, and only through the plan it was
//! given ([`Engine::use_power_plan`]). None of them depends on the GPUs: a
//! closed engine ([`Engine::close_hardware`]) still reads, sets, clears and
//! watches the cap.

use std::sync::Arc;

use gt_core::cpu_cap::CpuCapState;

use super::Engine;
use crate::cpu_cap::{CapEntry, CpuCapChange, CpuCapError, Ctx, PowerPlan};

/// Why a client may not set or clear the cap while the adapter power budget
/// is on.
pub const BUDGET_OWNS_CAP: &str = "the adapter power budget is on and steers the cap on the \
    processor's frequency itself: switch the budget off first";

impl Engine {
    /// Gives the engine the power plan it reads and writes the cap through.
    /// Until it is given one, the cap is `unavailable` and nothing is read
    /// or written. The installed service gives its engines
    /// [`crate::PlatformPowerPlan::writing`], which **writes the machine's
    /// power plan**; tests give a fake.
    pub fn use_power_plan(&mut self, plan: Arc<dyn PowerPlan>) {
        self.power_plan = Some(plan);
    }

    /// Tells the engine whether Windows runs in Safe Mode: the cap is then
    /// `unavailable`, and nothing is set, put back or watched.
    pub fn set_safe_mode(&mut self, safe_mode: bool) {
        self.safe_mode = safe_mode;
    }

    pub(super) fn cap_ctx(&self) -> Ctx<'_> {
        Ctx {
            home: self.tuning_home(),
            plan: self.power_plan.as_deref(),
            safe_mode: self.safe_mode,
            boot_session: (self.boot_session)(),
        }
    }

    /// The cap as clients see it, from the journal and a fresh read of the
    /// power plan. Reads only. `unavailable`, with the reason, for an engine
    /// without a power plan, in Safe Mode, for an engine with no data folder
    /// it writes (the command line's direct mode), when the journal, the
    /// active plan or its caps cannot be read, and when Windows reports no
    /// nominal frequency above the floor.
    pub fn cpu_cap_state(&self) -> CpuCapState {
        self.tuning.cpu_cap.state(&self.cap_ctx())
    }

    /// The cap's journal entry, from memory: what this app applied (or is
    /// about to, or could not put back) and to which plan; `None` when there
    /// is none or the journal cannot be read. Reads neither the plan nor a
    /// file.
    pub fn cpu_cap_entry(&self) -> Option<CapEntry> {
        self.tuning.cpu_cap.entry()
    }

    /// Caps every efficiency class of the active power plan at `mhz` on
    /// mains, for the client `who`. **Writes the power plan.**
    ///
    /// The request is validated against what the plan held before this
    /// app's first change (the journal's values while a cap is applied in
    /// the active plan, else what it holds now): below the floor, off the
    /// step, above the sanity bound or above a cap the plan already holds is
    /// [`CpuCapError::Refused`], with nothing written. Then the journal is
    /// written and flushed, the cap written and read back. A second request
    /// replaces the first and keeps the journal's "before". A value that
    /// does not read back is put back and the apply fails (`apply_failed`).
    /// Every change is published as [`crate::EngineEvent::CpuCap`].
    ///
    /// While the adapter power budget is on it owns the cap, and a request
    /// is [`CpuCapError::NotAvailable`] with [`BUDGET_OWNS_CAP`]: nothing is
    /// written.
    pub fn set_cpu_cap(&self, mhz: u32, who: &str) -> Result<CpuCapChange, CpuCapError> {
        if self.tuning.budget.enabled() {
            return Err(CpuCapError::NotAvailable(BUDGET_OWNS_CAP.to_owned()));
        }
        self.tuning.cpu_cap.set(&self.cap_ctx(), mhz, who)
    }

    /// Puts back what the plan held before this app's cap, reads it back and
    /// closes the journal's entry, for the client `who`. **Writes the power
    /// plan** where it still holds this app's cap; a class somebody else
    /// changed is left as it is. With nothing applied it changes nothing and
    /// answers the state. Refused like [`Engine::set_cpu_cap`] while the
    /// adapter power budget is on.
    pub fn clear_cpu_cap(&self, who: &str) -> Result<CpuCapChange, CpuCapError> {
        if self.tuning.budget.enabled() {
            return Err(CpuCapError::NotAvailable(BUDGET_OWNS_CAP.to_owned()));
        }
        self.tuning.cpu_cap.clear(&self.cap_ctx(), who)
    }

    /// One look at an applied cap, for the service's ticks: a change of the
    /// active plan moves the cap to the new plan (or ends it there, when that
    /// plan already holds a lower cap), and a value somebody else replaced
    /// drops it. Either **may write the power plan**. Returns the lines for
    /// the log; with nothing applied it reads nothing.
    pub fn check_cpu_cap(&self) -> Vec<String> {
        self.tuning.cpu_cap.watch(&self.cap_ctx())
    }

    /// What a start of the process does with the cap's journal, on every
    /// engine taken into use: an entry another process left is put back
    /// where the plan still holds what this app wrote (**which writes the
    /// power plan**) and closed either way; an entry of this process is
    /// taken over as it is. Returns the lines for the log.
    pub fn cpu_cap_at_start(&self) -> Vec<String> {
        self.tuning.cpu_cap.at_start(&self.cap_ctx())
    }

    /// Puts the cap back for a stop of the service or a shutdown of Windows;
    /// `why` says which, in the words of the log ("for a stop of the
    /// service"). **Writes the power plan** where it still holds this app's
    /// cap. Returns the lines for the log.
    pub fn put_back_cpu_cap(&self, why: &str) -> Vec<String> {
        self.tuning.cpu_cap.put_back_for_stop(&self.cap_ctx(), why)
    }
}
