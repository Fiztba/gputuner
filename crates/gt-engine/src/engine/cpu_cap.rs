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

use gt_core::cpu_cap::{CpuCapState, CpuLimit};

use super::Engine;
use crate::cpu_cap::apply::Request;
use crate::cpu_cap::{CapEntry, CpuCapChange, CpuCapError, Ctx, PowerPlan};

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
    /// The limits are the user's: they are stored and applied again at the
    /// next start of the service. The adapter power budget being on refuses
    /// nothing: while the guard holds a class, the plan holds the lower of
    /// the two.
    pub fn set_cpu_cap(&self, mhz: u32, who: &str) -> Result<CpuCapChange, CpuCapError> {
        self.tuning.cpu_cap.user(&self.cap_ctx(), Request::Every(mhz), who)
    }

    /// Sets the limits `limits` names, class by class, for the client `who`
    /// (`mhz` `None` takes that class's limit away; a class not named is
    /// left as it is). **Writes the power plan**, only the classes named
    /// and those whose value changes. Each limit only lowers what its class
    /// held before this app's first change. A class twice, a class without
    /// cores and a value outside the range are [`CpuCapError::Refused`]; a
    /// class Windows has no setting for is [`CpuCapError::NotAvailable`].
    /// The limits are stored as [`Engine::set_cpu_cap`]'s are.
    pub fn set_cpu_limits(&self, limits: &[CpuLimit], who: &str) -> Result<CpuCapChange, CpuCapError> {
        self.tuning.cpu_cap.user(&self.cap_ctx(), Request::Limits(limits.to_vec()), who)
    }

    /// Puts back what the plan held before this app's cap, reads it back and
    /// closes the journal's entry, for the client `who`, and forgets the
    /// stored limits. **Writes the power plan** where it still holds this
    /// app's cap; a class somebody else changed is left as it is. With
    /// nothing applied it changes nothing and answers the state. While the
    /// guard holds a class the hold stays.
    pub fn clear_cpu_cap(&self, who: &str) -> Result<CpuCapChange, CpuCapError> {
        self.tuning.cpu_cap.user_clear(&self.cap_ctx(), who)
    }

    /// The seam of the guard's hold (rule 18): gives or takes away a hold
    /// for each class named (`mhz` `None` takes it away). The plan then
    /// holds, for each class, the lower of the limit asked and the hold,
    /// through the same journal, read-back and watch. **Writes the power
    /// plan.** A hold is never stored. The budget's guard calls the seam
    /// itself ([`crate::cpu_cap::CpuCap::hold`]); this is for tests.
    #[allow(dead_code)]
    pub(crate) fn hold_cpu_classes(&self, holds: &[CpuLimit], who: &str) -> Result<CpuCapChange, CpuCapError> {
        self.tuning.cpu_cap.hold(&self.cap_ctx(), holds.to_vec(), who)
    }

    /// The classes whose hold the watch ended since the last time this was
    /// asked, because somebody else changed them (or every hold, when the
    /// whole apply was dropped). Reads memory only.
    #[allow(dead_code)]
    pub(crate) fn ended_cpu_holds(&self) -> Vec<usize> {
        self.tuning.cpu_cap.take_ended_holds()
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
    /// taken over as it is. Then the user's stored limits are applied again
    /// (**which writes the power plan**), the budget on or off. Returns the
    /// lines for the log.
    pub fn cpu_cap_at_start(&self) -> Vec<String> {
        self.tuning.cpu_cap.at_start(&self.cap_ctx(), true)
    }

    /// Puts the cap back for a stop of the service or a shutdown of Windows;
    /// `why` says which, in the words of the log ("for a stop of the
    /// service"). **Writes the power plan** where it still holds this app's
    /// cap. Returns the lines for the log.
    pub fn put_back_cpu_cap(&self, why: &str) -> Vec<String> {
        self.tuning.cpu_cap.put_back_for_stop(&self.cap_ctx(), why)
    }
}
