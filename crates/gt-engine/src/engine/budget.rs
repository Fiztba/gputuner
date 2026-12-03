//! The engine's calls for the adapter power budget's numbers, their
//! calibration, the clamp and its drain guard: the state, start, cancel,
//! the reserve a user enters, switching the budget on and off, the total
//! draw limit, forgetting the learned limit, the sampler's passes, the tick,
//! the start and the stop.
//!
//! These are thin: each hands the engine's data folder, cap, load, meter,
//! clock and Safe Mode to [`crate::budget`], where the rules are. A
//! calibration **keeps every core busy** only through the load the engine
//! was given ([`Engine::use_calibration_load`]), and **writes the power
//! plan** only through the cap's own control and the plan the engine was
//! given ([`Engine::use_power_plan`]). So does the clamp, with the budget
//! switched on: its every move goes through the cap's own control, journal
//! first, with the account [`crate::budget::BUDGET_ACCOUNT`].

use std::sync::Arc;

use gt_core::budget::{BudgetState, CalibrationStep};
use gt_core::{ControlId, GpuId, GpuState, TelemetrySample};

use super::Engine;
use crate::budget::{
    self, BudgetChange, BudgetError, CalibrationLoad, Figures, GpuLimit, HighestLimits, LimitRead,
};
use crate::sampler::SampleEvent;

/// The draw the budget counts for a GPU's sample: its reading, and 0 W for
/// a GPU that Windows has switched off ("The idle GPU"), whose sample has
/// no readings and which draws nothing. Pure.
pub(super) fn counted_draw_mw(sample: &TelemetrySample) -> Option<u32> {
    match sample.state {
        GpuState::PoweredDown => Some(0),
        _ => sample.power_mw,
    }
}

impl Engine {
    /// Gives the engine the load a calibration makes. Until it is given
    /// one, every calibration is refused and no core is kept busy. The
    /// installed service gives its engines [`crate::ThreadLoad`], which
    /// **keeps every core busy** while a calibration needs it; tests give a
    /// fake.
    pub fn use_calibration_load(&mut self, load: Arc<dyn CalibrationLoad>) {
        self.calibration_load = Some(load);
    }

    /// Gives the engine the clock the budget (a calibration, the governor,
    /// the drain guard and the clamp) counts its seconds by, in
    /// milliseconds since 1970, in place of the machine's: both the wall
    /// clock (for what is stored and shown) and the clock that never goes
    /// back (for every length), which this one stands for until
    /// [`Engine::use_calibration_wall_clock`] parts them. For tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn use_calibration_clock(&mut self, clock: Arc<dyn Fn() -> u64 + Send + Sync>) {
        self.tuning.budget.use_steady_clock(Arc::clone(&clock));
        self.calibration_clock = clock;
    }

    /// Gives the engine a wall clock of its own, in milliseconds since
    /// 1970, beside the clock [`Engine::use_calibration_clock`] gave: what
    /// is stored and shown is read from it, no length is. For tests of a
    /// wall clock that is set back.
    #[cfg(any(test, feature = "testing"))]
    pub fn use_calibration_wall_clock(&mut self, clock: Arc<dyn Fn() -> u64 + Send + Sync>) {
        self.calibration_clock = clock;
    }

    /// What the budget's calls need of the engine. The clocks, the rating
    /// and the meter are read here, and read again once the budget's
    /// operation is held ([`budget::Figures`]).
    fn budget_ctx(&self) -> budget::Ctx<'_> {
        budget::Ctx {
            cap: self.cap_ctx(),
            caps: &self.tuning.cpu_cap,
            load: self.calibration_load.as_ref(),
            system: self.system_source.as_ref(),
            meter: self.sampler.cpu_power(),
            now_ms: (self.calibration_clock)(),
            steady_ms: self.tuning.budget.steady_ms(),
            rating_mw: self.settings().adapter_rating_mw,
            gpu_count: self.gpus.len(),
            limits: self,
            figures: self,
        }
    }

    /// The adapter power budget's numbers as clients see them, for
    /// `get_budget`: the adapter rating from the machine's settings, the
    /// system reserve and the CPU minimum from the numbers' file, the
    /// calibration under way and how the newest one ended. With the budget
    /// off and an allowance known, what the clamp would hold is worked out
    /// from the GPUs' limits, which are read first (read-only, nothing
    /// locked meanwhile), except those of a GPU that rests: its limits are
    /// what was read last ("The idle GPU": an open window asks every few
    /// seconds, which is no reason to wake it). Everything else is memory.
    pub fn budget_state(&self) -> BudgetState {
        self.tuning.budget.state_read(&self.budget_ctx())
    }

    /// Whether a calibration is under way. From memory.
    pub fn calibration_under_way(&self) -> bool {
        self.tuning.budget.under_way()
    }

    /// The step of the calibration under way, if any: one look at memory,
    /// which cannot reach a backend, for a stop that abandons its threads
    /// because one is stuck in a driver call.
    pub fn calibration_step_under_way(&self) -> Option<CalibrationStep> {
        self.tuning.budget.running_step()
    }

    /// Starts a calibration of `step` for the client `who`.
    ///
    /// Refused, with nothing changed and a sentence that says what to do:
    /// while one is under way ([`BudgetError::Underway`]); in Safe Mode, for
    /// an engine with no data folder it writes or no load, with a numbers'
    /// file that cannot be read, and with no meter of the CPU package's
    /// draw ([`BudgetError::NotAvailable`]); before the first sample, and in
    /// the wrong power state: the CPU minimum off mains, the reserve off
    /// battery, with a battery whose rate cannot be read or shows no
    /// discharge, or that holds less than 30 % ([`BudgetError::WrongState`]);
    /// for the CPU minimum also with the cap unavailable
    /// ([`BudgetError::NotAvailable`]) and with a cap of this app's applied
    /// by hand ([`BudgetError::CapApplied`]); and while a GPU's highest
    /// limit or its draw cannot be read, or a GPU draws more than a third of
    /// its highest limit ([`BudgetError::WrongState`]).
    ///
    /// The CPU minimum measures the CPU's curve: it sets the cap to its
    /// floor, which **writes the power plan**, and only then **keeps every
    /// core busy**; the sampler's passes raise the cap a point at a time
    /// (each a write of the plan) until the curve is done. The reserve
    /// begins idle. Published as [`crate::EngineEvent::Budget`].
    pub fn start_calibration(
        &self,
        step: CalibrationStep,
        who: &str,
    ) -> Result<BudgetChange, BudgetError> {
        self.tuning.budget.start(&self.budget_ctx(), step, who)
    }

    /// Cancels the calibration under way, for the client `who`: the load is
    /// stopped, a cap it set is taken away (**which writes the power
    /// plan**), and the outcome says it was cancelled; nothing is stored.
    /// With none under way it changes nothing and answers the state.
    pub fn cancel_calibration(&self, who: &str) -> BudgetChange {
        self.tuning.budget.cancel(&self.budget_ctx(), who)
    }

    /// Stores a system reserve the user enters, in milliwatts, with the
    /// origin `entered` (a measured one's two figures are kept beside it),
    /// or forgets the reserve with `None`, for the client `who`. Writes the
    /// numbers' file and nothing else. Refused while a calibration runs
    /// ([`BudgetError::Underway`]), outside the bounds
    /// ([`BudgetError::OutOfRange`]), and for an engine with no data folder
    /// it writes ([`BudgetError::NotAvailable`]).
    pub fn set_system_reserve(
        &self,
        mw: Option<u32>,
        who: &str,
    ) -> Result<BudgetChange, BudgetError> {
        self.tuning.budget.set_reserve(&self.budget_ctx(), mw, who)
    }

    /// Hands the budget one of the sampler's samples, in the order the
    /// sampler published them: each GPU's draw and power limit in force is
    /// noted, and each system sample makes, with them, one second's
    /// readings. A calibration under way may then set the cap (**which
    /// writes the power plan**), **start the load**, or end; with the budget
    /// switched on, the drain guard judges the same sample first (a sag
    /// lowers the clamp's cap for a while; a proof stores a learned limit in
    /// the numbers' file), and the clamp may set, move or take away its cap
    /// (**which writes the power plan**). A proof of the guard's that comes
    /// with the cap at its floor already is handed to the safeguard, which
    /// **puts back a GPU's limit above its factory maximum** where one is
    /// applied ([`Engine::battery_aside`]); a put-back of it that fails is
    /// tried again at every system sample until nothing raised is left
    /// applied. Returns the lines for the log; with no calibration under
    /// way, the budget off and no setting aside owed it notes the sample
    /// and works out again what the budget would hold if it were switched
    /// on (reading the GPUs' limits only when a GPU's sample shows another
    /// limit in force than the one read last, never because time has
    /// passed), and publishes the
    /// state when that changed ([`crate::EngineEvent::Budget`]).
    pub fn calibration_sample(&self, event: &SampleEvent) -> Vec<String> {
        match event {
            SampleEvent::Gpu { gpu, sample } => {
                let draw_mw = counted_draw_mw(sample);
                self.tuning.budget.gpu_sample(gpu, draw_mw, sample.power_limit_mw);
                Vec::new()
            }
            SampleEvent::System { sample } => {
                // With none under way and the budget off the sample is only
                // noted, without asking anything of the engine's parts.
                let mut lines = if !self.calibration_under_way() && !self.budget_enabled() {
                    self.tuning.budget.note_system(sample);
                    // What the budget would hold, told when it changed
                    // (a GPU's limit, set by a profile).
                    if !self.tuning.budget.unread() {
                        self.tuning.budget.off_pass(&self.budget_ctx());
                    }
                    Vec::new()
                } else {
                    self.tuning.budget.system_sample(&self.budget_ctx(), sample)
                };
                // A setting aside that is owed is tried at every pass, also
                // once the budget is off, until nothing raised is left.
                lines.extend(self.battery_aside_owed());
                lines
            }
        }
    }

    /// One try of a setting aside the battery's part of the safeguard owes
    /// ([`Engine::battery_aside`]), when one is owed. **Puts back a GPU's
    /// limit above its factory maximum**, which writes to hardware. Returns
    /// the lines for the log; with nothing owed it costs one look at memory.
    ///
    /// At most [`budget::MOST_CAUSES_SAID`] causes of a failed put-back are
    /// logged for one setting aside: a later try's line for a cause the note
    /// did not keep is left out (each such line is the one line of its GPU
    /// in that try), and the line that fills the note is followed by one
    /// that says that further causes are not logged.
    fn battery_aside_owed(&self) -> Vec<String> {
        let Some(owed) = self.tuning.budget.battery_owed() else { return Vec::new() };
        let Some(pass) = self.battery_aside(&owed.seen, owed.tried, &owed.said) else {
            return Vec::new();
        };
        let kept = self.tuning.budget.battery_tried(&self.budget_ctx(), pass.owed, &pass.causes, &pass.aside);
        let mut lines = pass.lines;
        if owed.tried {
            let refused: Vec<String> = self
                .gpus
                .iter()
                .map(|gpu| gpu.identity.id.to_string())
                .filter(|gpu| kept.refused.iter().any(|cause| cause.starts_with(&format!("{gpu}: "))))
                .map(|gpu| format!("safeguard for {gpu}: "))
                .collect();
            lines.retain(|line| !refused.iter().any(|prefix| line.starts_with(prefix)));
        }
        if kept.filled {
            lines.push(budget::causes_full_line(&owed.seen));
        }
        lines
    }

    /// One look at a calibration under way, and at the clamp, without a
    /// sample: a calibration ends when the readings it needs have been
    /// missing for ten seconds (no sample came at all), or when the cap it
    /// set is no longer its own; the clamp lets go, taking its cap away,
    /// when no sample has come for ten seconds. Either may **write the power
    /// plan**. Returns the lines for the log; with none under way and the
    /// budget off it reads nothing. While the numbers' file could not be
    /// read (so that the budget is not known to be on or off) it reads the
    /// file again.
    pub fn calibration_tick(&self) -> Vec<String> {
        let unread = self.tuning.budget.unread();
        if !self.calibration_under_way() && !self.budget_enabled() && !unread {
            return Vec::new();
        }
        self.tuning.budget.tick(&self.budget_ctx())
    }

    /// Whether the adapter power budget is switched on. From memory.
    pub fn budget_enabled(&self) -> bool {
        self.tuning.budget.enabled()
    }

    /// Switches the adapter power budget on or off, for the client `who`;
    /// stored in the numbers' file, so it stays across restarts.
    ///
    /// Switching on is refused, with nothing changed and a sentence that
    /// says what is missing: for an engine with no data folder it writes or
    /// a numbers' file that cannot be read, with no adapter rating, no
    /// system reserve, a total draw limit that leaves nothing beside the
    /// reserve, no meter of the CPU package's draw, the cap unavailable, no
    /// curve of the CPU, and a GPU whose highest limit is not known
    /// ([`BudgetError::NotAvailable`]); while a calibration is under way
    /// ([`BudgetError::Underway`]); and while a cap of this app's is applied
    /// ([`BudgetError::CapApplied`]: clear it first). Once on, the standing
    /// cap for the CPU's share is set at once, which **writes the power
    /// plan**.
    ///
    /// Switching off takes away the cap the budget holds, if any, which
    /// **writes the power plan**. Asking for what is already so changes
    /// nothing. Published as [`crate::EngineEvent::Budget`].
    pub fn set_budget_enabled(&self, enabled: bool, who: &str) -> Result<BudgetChange, BudgetError> {
        self.tuning.budget.set_enabled(&self.budget_ctx(), enabled, who)
    }

    /// Stores the user's own total draw limit in milliwatts, or goes back
    /// to the adapter's rating with `None`, for the client `who`. Writes the
    /// numbers' file and nothing else. A limit above the adapter's rating,
    /// one that leaves nothing beside the system reserve, and any limit
    /// while no rating is stored is [`BudgetError::LimitRefused`]; for an
    /// engine with no data folder it writes, [`BudgetError::NotAvailable`].
    /// Published as [`crate::EngineEvent::Budget`].
    pub fn set_total_draw_limit(&self, mw: Option<u32>, who: &str) -> Result<BudgetChange, BudgetError> {
        self.tuning.budget.set_limit(&self.budget_ctx(), mw, who)
    }

    /// Forgets the total draw limit the drain guard learned, for the client
    /// `who`, with what the guard had seen before (a sag a later one would
    /// be paired with, the watch on the charge after one), and begins the
    /// guard's settling again; answers with the state. Writes the numbers'
    /// file and nothing else: the allowance and the share follow at once,
    /// the standing cap at the next pass, as for a change of the user's own
    /// limit. With nothing learned the numbers' file and the state are not
    /// changed (no settling); the guard forgets what it had seen all the
    /// same. Refused while a calibration is
    /// under way ([`BudgetError::Underway`]); for an engine with no data
    /// folder it writes, [`BudgetError::NotAvailable`]. Published as
    /// [`crate::EngineEvent::Budget`].
    pub fn forget_learned_limit(&self, who: &str) -> Result<BudgetChange, BudgetError> {
        self.tuning.budget.forget_learned(&self.budget_ctx(), who)
    }

    /// After a new adapter rating was stored (`before` was the rating until
    /// then): forgets the learned limit, which was learned for the adapter
    /// before, and what the drain guard had seen under that adapter (also
    /// when nothing is learned). Writes the numbers' file and nothing else.
    /// Returns the lines for the log.
    pub(super) fn forget_learned_for_rating(&self, before: Option<u32>) -> Vec<String> {
        self.tuning.budget.forget_for_rating(&self.budget_ctx(), before)
    }

    /// What a start of the service says about the clamp, on every engine
    /// taken into use, after [`Engine::cpu_cap_at_start`]: with the budget
    /// on, the CPU's share and the standing cap that is set as soon as the
    /// first sample on mains has come (or, on an engine that replaces
    /// another, that the clamp goes on as it was). Before that, a
    /// calibration the numbers' file says is under way while none is in
    /// this process (the service stopped without ending it) is recorded as
    /// ended so, with the time, and its stamp cleared: that **writes the
    /// numbers' file** and nothing else (its cap is put back by
    /// [`Engine::cpu_cap_at_start`]). With the budget on it reads the GPUs'
    /// controls for their highest limits, nothing locked meanwhile, except
    /// those of a GPU that rests. Returns the lines for the log; with the budget off
    /// and no such stamp there are none.
    pub fn budget_at_start(&self) -> Vec<String> {
        self.tuning.budget.at_start(&self.budget_ctx())
    }

    /// Ends the calibration under way for a stop of the service or a
    /// shutdown of Windows; `why` says which, in the words of the log ("for
    /// a stop of the service"). The load is stopped and a cap it set taken
    /// away (**which writes the power plan**) before anything else is put
    /// back. Returns the lines for the log. With none under way it costs one
    /// look at memory and waits for nothing.
    pub fn end_calibration(&self, why: &str) -> Vec<String> {
        self.tuning.budget.end_for_stop(&self.budget_ctx(), why)
    }
}

impl HighestLimits for Engine {
    /// The top of each GPU's power limit's range as [`Engine::controls`]
    /// works it out: the ceiling while an override's ceiling is in force,
    /// else the factory maximum; and the limit in force, from the same read.
    /// Reads each GPU's controls (a vendor call); writes nothing. A GPU the
    /// idle GPU's rule says rests (`self.idle.may_ask`, the rule the
    /// engine's other periodic work asks) is not read unless `wake`, which
    /// only a client's request made on purpose asks: switching the budget
    /// on and starting the calibration of the CPU minimum.
    fn highest_limits(&self, wake: bool) -> Vec<LimitRead> {
        let ids: Vec<GpuId> = self.gpus.iter().map(|gpu| gpu.identity.id.clone()).collect();
        ids.into_iter()
            .map(|gpu| {
                if !wake && !self.idle.may_ask(&gpu) {
                    return LimitRead::Resting(gpu);
                }
                let (highest, in_force) = self.power_limit_of(&gpu);
                LimitRead::Read(GpuLimit { gpu, highest, in_force })
            })
            .collect()
    }
}

impl Figures for Engine {
    fn wall_ms(&self) -> u64 {
        (self.calibration_clock)()
    }

    fn rating_mw(&self) -> Option<u32> {
        self.settings().adapter_rating_mw
    }

    fn meter(&self) -> Result<(), String> {
        self.sampler.cpu_power()
    }
}

impl Engine {
    /// The highest power limits of every GPU but `planned`, together, as
    /// far as they are known, and whether one of them is not known: what a
    /// power ceiling on `planned` has beside it at the adapter. With no
    /// other GPU nothing is read. Reads the other GPUs' controls; writes
    /// nothing.
    pub(super) fn other_gpus_highest(&self, planned: &GpuId) -> (u32, bool) {
        let others = self.gpus.iter().map(|gpu| &gpu.identity.id).filter(|id| *id != planned);
        let (mut sum, mut unknown) = (0u32, false);
        for gpu in others {
            match self.power_limit_of(gpu).0 {
                Ok(mw) => sum = sum.saturating_add(mw),
                Err(_) => unknown = true,
            }
        }
        (sum, unknown)
    }

    /// One GPU's highest power limit, or why it is not known, and its limit
    /// in force when known.
    fn power_limit_of(&self, gpu: &GpuId) -> (Result<u32, String>, Option<u32>) {
        let controls = match self.controls(gpu) {
            Ok(controls) => controls,
            Err(error) => return (Err(error.to_string()), None),
        };
        let Some(limit) = controls.into_iter().find(|info| info.id == ControlId::PowerLimit) else {
            return (Err("this app reads no power limit for it".to_owned()), None);
        };
        let in_force = limit.current.and_then(|mw| u32::try_from(mw).ok());
        (Self::top_of(&limit), in_force)
    }

    /// The top of a power limit's range, or why it is not known.
    fn top_of(limit: &gt_core::ControlInfo) -> Result<u32, String> {
        let top = limit.ceiling.or(limit.max).ok_or_else(|| {
            limit
                .state
                .reason()
                .map(str::to_owned)
                .or(limit.note.clone())
                .unwrap_or_else(|| "the top of its power limit's range is not known".to_owned())
        })?;
        u32::try_from(top).map_err(|_| format!("its power limit's top, {top} mW, is not one a GPU has"))
    }
}
