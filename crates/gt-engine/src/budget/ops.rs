//! What a calibration does: start (with every refusal), each pass, the
//! tick, and every way it ends.

use std::sync::Arc;

use gt_core::budget::{
    CalibrationOutcome, CalibrationStep, RESERVE_PHASE_SECONDS,
};
use gt_core::cpu_cap::{CpuCapStatus, CPU_CAP_FLOOR_MHZ};
use gt_core::SystemSample;

use super::run::{
    ended_text, refused_text, step_words, stored_text, EndReason, Measured, Reading, Run, Step,
    CPU_MINIMUM_UNCAPPED_SECONDS,
};
use super::{
    file, Budget, BudgetChange, BudgetError, Ctx, Running, CALIBRATION_SAFE_MODE,
    NO_LOAD,
};

/// How a run ends.
enum Close {
    /// Its time was up, and this is what it came to.
    Judged(Result<Measured, String>),
    /// It ended early.
    Ended(EndReason),
}

/// The account a cap the calibration sets is written for: it says that the
/// calibration set it, and for whom.
pub fn cap_account(client: &str) -> String {
    format!("the calibration of the CPU minimum, for {client}")
}

/// Why an engine with no data folder it writes stores nothing.
pub(super) fn no_folder(memory_reason: &str) -> String {
    format!(
        "the budget's numbers are measured and stored only by the installed service, which keeps \
         them in its data folder: {memory_reason}"
    )
}

impl Budget {
    /// Why `step` may not start now, as the error to answer; `None` when it
    /// may. Reads the cap's state for the CPU minimum, nothing else.
    fn refusal(&self, ctx: &Ctx<'_>, step: CalibrationStep) -> Option<BudgetError> {
        let (under_way, unreadable, newest) = {
            let mem = self.mem();
            let under_way = mem.run.as_ref().map(|running| {
                let left = running.run.view().ends_at_unix_s.saturating_sub(ctx.now_ms / 1_000);
                (running.run.step(), left)
            });
            (under_way, mem.file.as_ref().err().cloned(), mem.newest)
        };
        if let Some((step, left)) = under_way {
            return Some(BudgetError::Underway(format!(
                "a calibration of {} is under way and ends in {left} s: wait for it, or cancel it, \
                 and start again",
                step_words(step)
            )));
        }
        let not_available = |text: String| Some(BudgetError::NotAvailable(text));
        if ctx.cap.safe_mode {
            return not_available(CALIBRATION_SAFE_MODE.to_owned());
        }
        if ctx.folder().is_none() {
            return not_available(no_folder(ctx.cap.home.memory_reason));
        }
        if let Some(why) = unreadable {
            return not_available(format!(
                "the budget's numbers' file cannot be used, so nothing is calibrated: {why}"
            ));
        }
        if ctx.load.is_none() {
            return not_available(NO_LOAD.to_owned());
        }
        if let Err(why) = &ctx.meter {
            return not_available(format!(
                "the CPU package's draw cannot be read here, so nothing can be calibrated: {why}"
            ));
        }
        let Some(newest) = newest else {
            return Some(BudgetError::WrongState(
                "the power state has not been read yet: try again in a few seconds".to_owned(),
            ));
        };
        match step {
            CalibrationStep::CpuMinimum => self.cpu_minimum_refusal(ctx, &newest),
            CalibrationStep::Reserve => super::reserve::reserve_refusal(&newest),
        }
    }

    fn cpu_minimum_refusal(&self, ctx: &Ctx<'_>, newest: &SystemSample) -> Option<BudgetError> {
        if self.enabled() {
            return Some(BudgetError::NotAvailable(
                "the adapter budget is on and steers the cap on the processor's frequency itself, \
                 so the CPU minimum is not measured: switch the budget off first, then start the \
                 calibration again"
                    .to_owned(),
            ));
        }
        if newest.on_ac != Some(true) {
            return Some(BudgetError::WrongState(
                "the CPU minimum is measured on mains, where the cap on the processor's frequency \
                 acts: plug the power adapter in and start again"
                    .to_owned(),
            ));
        }
        let cap = ctx.caps.state(&ctx.cap);
        if cap.status == CpuCapStatus::Unavailable {
            let reason = cap.reason.unwrap_or_default();
            return Some(BudgetError::NotAvailable(format!(
                "the cap on the processor's frequency cannot be set here, so the CPU minimum \
                 cannot be measured: {reason}"
            )));
        }
        if let Some(entry) = ctx.caps.entry() {
            return Some(BudgetError::CapApplied(format!(
                "a cap of {} MHz on the processor's frequency is applied by hand: clear it first, \
                 then start the calibration again",
                entry.applied_mhz
            )));
        }
        None
    }

    /// Starts a calibration of `step` for the client `who`. The CPU minimum
    /// **starts the load** at once. See the module documentation of
    /// [`super`] for the refusals; with one, nothing is changed.
    pub(crate) fn start(
        &self,
        ctx: &Ctx<'_>,
        step: CalibrationStep,
        who: &str,
    ) -> Result<BudgetChange, BudgetError> {
        let _op = self.begin();
        if let Some(refusal) = self.refusal(ctx, step) {
            return Err(refusal);
        }
        // Checked by the refusals.
        let Some(load) = ctx.load.cloned() else {
            return Err(BudgetError::NotAvailable(NO_LOAD.to_owned()));
        };
        let run = Run::new(step, ctx.now_ms);
        let loaded = step == CalibrationStep::CpuMinimum;
        if loaded {
            load.start().map_err(|why| {
                BudgetError::NotAvailable(format!(
                    "the load could not be started, so nothing is calibrated: {why}"
                ))
            })?;
        }
        let seconds = run.seconds();
        let plan = match step {
            CalibrationStep::CpuMinimum => format!(
                "every logical processor is kept busy, and after {CPU_MINIMUM_UNCAPPED_SECONDS} s \
                 the cap on the processor's frequency is set to {CPU_CAP_FLOOR_MHZ} MHz"
            ),
            CalibrationStep::Reserve => format!(
                "the machine is read idle for {RESERVE_PHASE_SECONDS} s, then with every logical \
                 processor busy for {RESERVE_PHASE_SECONDS} s"
            ),
        };
        let (busy, busy_unread) = if loaded { open_busy(ctx) } else { (None, None) };
        self.mem().run =
            Some(Running { run, load, loaded, who: who.to_owned(), busy, busy_unread });
        let state = self.publish(ctx);
        let line = format!(
            "calibration: {} started, for {who}: {plan}; it ends in {seconds} s",
            step_words(step)
        );
        Ok(BudgetChange { state, lines: vec![line] })
    }

    /// Notes one GPU's sample (its draw and its power limit in force), for
    /// the pass under way.
    pub(crate) fn gpu_sample(&self, draw_mw: Option<u32>, limit_mw: Option<u32>) {
        self.mem().gpus.push(super::governor::GpuDraw { draw_mw, limit_mw });
    }

    /// Notes a system sample as the newest, for the refusals at a start,
    /// and forgets the GPU draws noted for its pass: what a pass does while
    /// no calibration is under way.
    pub(crate) fn note_system(&self, sample: &SystemSample) {
        let mut mem = self.mem();
        mem.newest = Some(*sample);
        mem.gpus.clear();
    }

    /// Takes one pass's system sample, with the GPU samples noted since the
    /// last, and moves a calibration under way on: it may **set the cap**
    /// (through the cap's control, which **writes the power plan**), **start
    /// the load**, or end the run. With the budget on, the same pass feeds
    /// the clamp, which may **write the power plan** too. Returns the lines
    /// for the log.
    pub(crate) fn system_sample(&self, ctx: &Ctx<'_>, sample: &SystemSample) -> Vec<String> {
        let _op = self.begin();
        let gpus = {
            let mut mem = self.mem();
            mem.newest = Some(*sample);
            std::mem::take(&mut mem.gpus)
        };
        let mut lines = if self.under_way() {
            let draws: Vec<Option<u32>> = gpus.iter().map(|gpu| gpu.draw_mw).collect();
            self.calibration_pass(ctx, sample, &draws)
        } else {
            Vec::new()
        };
        lines.extend(self.clamp_pass(ctx, sample, gpus));
        lines
    }

    /// One pass of a calibration under way, with the GPUs' draws of the
    /// pass (`None`: not read).
    fn calibration_pass(
        &self,
        ctx: &Ctx<'_>,
        sample: &SystemSample,
        gpus: &[Option<u32>],
    ) -> Vec<String> {
        let busy_permille = {
            let mut mem = self.mem();
            let busy = mem.run.as_mut().and_then(|running| running.busy.as_mut());
            busy.and_then(|busy| busy.busy_percent()).map(to_permille)
        };
        let reading = Reading {
            busy_permille,
            on_ac: sample.on_ac,
            battery_rate_mw: sample.battery_rate_mw,
            cpu_mw: sample.cpu_package_power_mw,
            gpus_mw: gpus.iter().flatten().fold(0u32, |sum, mw| sum.saturating_add(*mw)),
            gpu_unread: gpus.len() < ctx.gpu_count || gpus.iter().any(Option::is_none),
        };
        if let Some(lines) = self.cap_lost(ctx) {
            return lines;
        }
        let step = {
            let mut mem = self.mem();
            let Some(running) = mem.run.as_mut() else { return Vec::new() };
            running.run.pass(ctx.now_ms, &reading)
        };
        self.follow(ctx, step)
    }

    /// One look without a pass: ends a run whose readings have been missing
    /// for ten seconds (no pass came at all), or whose cap was taken away.
    /// Returns the lines for the log.
    pub(crate) fn tick(&self, ctx: &Ctx<'_>) -> Vec<String> {
        let _op = self.begin();
        let mut lines = self.calibration_tick(ctx);
        lines.extend(self.clamp_tick(ctx));
        lines
    }

    /// [`Budget::tick`] for a calibration under way.
    fn calibration_tick(&self, ctx: &Ctx<'_>) -> Vec<String> {
        if let Some(lines) = self.cap_lost(ctx) {
            return lines;
        }
        let step = {
            let mem = self.mem();
            let Some(running) = mem.run.as_ref() else { return Vec::new() };
            running.run.tick(ctx.now_ms)
        };
        self.follow(ctx, step)
    }

    /// Ends the run when the cap it set is no longer its own; `None` when
    /// there is no run, it set none, or the cap is still its own.
    fn cap_lost(&self, ctx: &Ctx<'_>) -> Option<Vec<String>> {
        let who = {
            let mem = self.mem();
            let running = mem.run.as_ref().filter(|running| running.run.cap_set())?;
            running.who.clone()
        };
        if cap_is_ours(ctx, &who) {
            return None;
        }
        Some(self.close(ctx, Close::Ended(EndReason::CapGone)))
    }

    /// Does what a pass asked for.
    fn follow(&self, ctx: &Ctx<'_>, step: Step) -> Vec<String> {
        match step {
            Step::Go => Vec::new(),
            Step::SetCap => self.set_cap(ctx),
            Step::StartLoad => self.start_load(ctx),
            Step::Done(result) => self.close(ctx, Close::Judged(result)),
            Step::End(reason) => self.close(ctx, Close::Ended(reason)),
        }
    }

    /// Sets the cap to its floor through the cap's control, for the CPU
    /// minimum. **Writes the power plan**, journal first.
    fn set_cap(&self, ctx: &Ctx<'_>) -> Vec<String> {
        if ctx.caps.entry().is_some() {
            return self.close(ctx, Close::Ended(EndReason::CapSetByHand));
        }
        let Some(who) = self.mem().run.as_ref().map(|running| running.who.clone()) else {
            return Vec::new();
        };
        match ctx.caps.set(&ctx.cap, CPU_CAP_FLOOR_MHZ, &cap_account(&who)) {
            Ok(change) => {
                if let Some(running) = self.mem().run.as_mut() {
                    running.run.mark_cap_set();
                }
                let mut lines = vec![format!(
                    "calibration: the CPU minimum, for {who}: the cap on the processor's \
                     frequency is set to its floor, {CPU_CAP_FLOOR_MHZ} MHz, through the cap's \
                     own control"
                )];
                lines.extend(change.lines);
                lines
            }
            Err(error) => self.close(ctx, Close::Ended(EndReason::CapFailed(error.to_string()))),
        }
    }

    /// Starts the load for the reserve's second phase. **Keeps every core
    /// busy.**
    fn start_load(&self, ctx: &Ctx<'_>) -> Vec<String> {
        let Some((load, who, ends)) = self.mem().run.as_ref().map(|running| {
            (Arc::clone(&running.load), running.who.clone(), running.run.view().ends_at_unix_s)
        }) else {
            return Vec::new();
        };
        if let Err(why) = load.start() {
            return self.close(ctx, Close::Ended(EndReason::LoadFailed(why)));
        }
        let (busy, busy_unread) = open_busy(ctx);
        if let Some(running) = self.mem().run.as_mut() {
            running.loaded = true;
            running.busy = busy;
            running.busy_unread = busy_unread;
        }
        self.publish(ctx);
        let left = ends.saturating_sub(ctx.now_ms / 1_000);
        vec![format!(
            "calibration: the system reserve, for {who}: the idle phase is over, and every \
             logical processor is kept busy for the {left} s that are left"
        )]
    }

    /// Ends the run as `how` says: the load stopped, a cap it set taken
    /// away through the cap's control (**which writes the power plan**), the
    /// outcome written with its sentence and, for a good result, the number
    /// stored. Returns the lines for the log.
    ///
    /// The run stays in the state until its outcome, and a number it
    /// stores, take its place in one change under one lock: a client never
    /// reads a state with the run gone and its outcome not there yet.
    fn close(&self, ctx: &Ctx<'_>, how: Close) -> Vec<String> {
        let parts = self.mem().run.as_ref().map(|running| {
            let unchecked = running.busy_unread.clone();
            let load = Arc::clone(&running.load);
            (running.run.clone(), load, running.loaded, running.who.clone(), unchecked)
        });
        let Some((run, load, loaded, who, unchecked)) = parts else { return Vec::new() };
        if loaded {
            load.stop();
        }
        let mut lines = Vec::new();
        let mut cap_note = None;
        if run.cap_set() && cap_is_ours(ctx, &who) {
            match ctx.caps.clear(&ctx.cap, &cap_account(&who)) {
                Ok(change) => lines.extend(change.lines),
                Err(error) => {
                    cap_note = Some(format!(
                        "the cap it set could not be taken away ({error}); the next start of the \
                         service puts it back"
                    ));
                }
            }
        }
        let step = run.step();
        let judged = matches!(how, Close::Judged(_));
        let (measured, mut text) = match how {
            Close::Judged(Ok(measured)) => (Some(measured), stored_text(&measured)),
            Close::Judged(Err(refusal)) => (None, refused_text(step, &refusal)),
            Close::Ended(reason) => (None, ended_text(step, run.elapsed_s(ctx.now_ms), &reason)),
        };
        // A run judged without a single reading of how busy the processors
        // were says that its load could not be checked.
        if judged && !run.load_checked() {
            let why = unchecked.unwrap_or_else(|| {
                "Windows gave no reading of how busy the processors were".to_owned()
            });
            text.push_str(&format!("; the load could not be checked: {why}"));
        }
        if let Some(note) = &cap_note {
            text.push_str(&format!("; {note}"));
        }
        let at_unix_s = ctx.now_ms / 1_000;
        let (next, unsaved) = self.recorded(ctx, step, measured, text.clone(), at_unix_s);
        {
            // One change under one lock: the run ends and its outcome (with
            // a number it stores) appears together.
            let mut mem = self.mem();
            if let Some(next) = next {
                mem.file = Ok(next);
            }
            mem.run = None;
        }
        lines.extend(unsaved.map(|why| {
            format!("calibration: the budget's numbers' file could not be written: {why}")
        }));
        let outcome = self.state(ctx).last_calibration.map_or(text, |outcome| outcome.text);
        lines.insert(0, format!("calibration: {}, for {who}, ended: {outcome}", step_words(step)));
        self.publish(ctx);
        lines
    }

    /// Writes the outcome, and the number for a good result, to the file,
    /// and returns what memory is to hold then, with why the file could not
    /// be written when it could not. A number is to be taken into memory
    /// only when the file took it; the outcome always is. Memory itself is
    /// not changed here.
    fn recorded(
        &self,
        ctx: &Ctx<'_>,
        step: CalibrationStep,
        measured: Option<Measured>,
        text: String,
        at_unix_s: u64,
    ) -> (Option<super::BudgetFile>, Option<String>) {
        // A file that cannot be read is never rewritten.
        let Ok(current) = self.mem().file.clone() else {
            return (None, Some("it could not be read when the service started".to_owned()));
        };
        let mut next = current.clone();
        match measured {
            Some(Measured::CpuMinimum(minimum)) => next.cpu_minimum = Some(minimum),
            Some(Measured::Reserve(reserve)) => next.reserve = Some(reserve),
            None => {}
        }
        let stored = measured.is_some();
        let outcome = CalibrationOutcome { step, at_unix_s, stored, text: text.clone() };
        next.last_calibration = Some(outcome);
        let saved = match ctx.folder() {
            Some((dir, trust)) => file::save(dir, trust, &next).map_err(|e| e.to_string()),
            None => Err(no_folder(ctx.cap.home.memory_reason)),
        };
        match saved {
            Ok(()) => (Some(next), None),
            Err(why) => {
                // Nothing stored: memory keeps the numbers it had.
                let mut kept = current;
                let text = if stored {
                    format!("{text}; but it could not be stored: {why}")
                } else {
                    text
                };
                kept.last_calibration =
                    Some(CalibrationOutcome { step, at_unix_s, stored: false, text });
                (Some(kept), Some(why))
            }
        }
    }

    /// Cancels the calibration under way, for the client `who`: the load
    /// stopped, the cap taken away (**which writes the power plan**),
    /// nothing stored. With none under way it changes nothing.
    pub(crate) fn cancel(&self, ctx: &Ctx<'_>, who: &str) -> BudgetChange {
        let _op = self.begin();
        if !self.under_way() {
            return BudgetChange { state: self.state(ctx), lines: Vec::new() };
        }
        let mut lines = self.close(ctx, Close::Ended(EndReason::Cancelled));
        lines.insert(0, format!("calibration: cancelled by {who}"));
        BudgetChange { state: self.state(ctx), lines }
    }

    /// Ends the calibration under way for a stop of the service or a
    /// shutdown of Windows (`why` says which, in the words of the log):
    /// the load stopped and the cap taken away (**which writes the power
    /// plan**), before the cap's own put-back. Returns the lines for the
    /// log.
    pub(crate) fn end_for_stop(&self, ctx: &Ctx<'_>, why: &str) -> Vec<String> {
        let _op = self.begin();
        if !self.under_way() {
            return vec![format!("calibration: none is under way, so none is ended {why}")];
        }
        self.close(ctx, Close::Ended(EndReason::Stopped(why.to_owned())))
    }
}

/// Opens the meter of how busy the processors are, for a loaded phase:
/// the meter, or why there is none.
fn open_busy(ctx: &Ctx<'_>) -> (Option<Box<dyn super::BusyMeter>>, Option<String>) {
    match ctx.system.open_busy_meter() {
        Ok(meter) => (Some(meter), None),
        Err(why) => (None, Some(why)),
    }
}

/// A share in percent as tenths of a percent, within 0 to 1000.
fn to_permille(percent: f64) -> u32 {
    // Clamped to 0..=1000 first, so the cast cannot overflow.
    (percent * 10.0).round().clamp(0.0, 1_000.0) as u32
}

/// Whether the cap's journal holds the cap a calibration for `client` set.
fn cap_is_ours(ctx: &Ctx<'_>, client: &str) -> bool {
    let ours = |entry: &crate::cpu_cap::CapEntry| {
        entry.who == cap_account(client) && entry.applied_mhz == CPU_CAP_FLOOR_MHZ
    };
    ctx.caps.entry().is_some_and(|entry| ours(&entry))
}
