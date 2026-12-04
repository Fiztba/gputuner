//! What a calibration of the reserve does: start (with every refusal),
//! each pass, the tick, and every way it ends; and each pass's notes for
//! the measured total and the guard.

use std::sync::Arc;
use std::time::Duration;

use gt_core::budget::{CalibrationStep, RESERVE_PHASE_SECONDS};
use gt_core::guard::GAP_SECONDS;
use gt_core::{GpuId, SystemSample};

use super::file::RunStamp;
use super::run::{ended_text, refused_text, step_words, stored_text, EndReason, Measured, Reading, Run, Step};
use super::{Budget, BudgetChange, BudgetError, BudgetFile, Ctx, GpuDraw, Mem, Running, CALIBRATION_SAFE_MODE, NO_LOAD};

/// How a run ends.
enum Close {
    /// Its time was up, and this is what it came to.
    Judged(Result<Measured, String>),
    /// It ended early.
    Ended(EndReason),
}

/// Why an engine with no data folder it writes stores nothing.
pub(super) fn no_folder(memory_reason: &str) -> String {
    format!(
        "the budget's numbers are measured and stored only by the installed service, which keeps \
         them in its data folder: {memory_reason}"
    )
}

/// How often a numbers' file that could not be read is tried again: five
/// seconds, the pace of the service's other looks.
const READ_AGAIN_MS: u64 = 5_000;

/// Notes a system sample as the newest, with the GPUs gathered for its
/// pass: each GPU's limit in force as seen, and the most the package drew.
fn note(mem: &mut Mem, sample: &SystemSample) {
    mem.newest = Some(*sample);
    mem.newest_gpus = std::mem::take(&mut mem.gpus);
    let seen: Vec<(GpuId, u32)> =
        mem.newest_gpus.iter().filter_map(|(gpu, draw)| draw.limit_mw.map(|mw| (gpu.clone(), mw))).collect();
    for (gpu, mw) in seen {
        match mem.limits_seen.iter_mut().find(|(id, _)| *id == gpu) {
            Some(kept) => kept.1 = mw,
            None => mem.limits_seen.push((gpu, mw)),
        }
    }
    if let Some(cpu) = sample.cpu_package_power_mw {
        mem.most_cpu_mw = Some(mem.most_cpu_mw.map_or(cpu, |most| most.max(cpu)));
    }
}

impl Budget {
    /// Why the reserve may not be measured now, as the error to answer;
    /// `None` when it may. Memory only.
    fn refusal(&self, ctx: &Ctx<'_>) -> Option<BudgetError> {
        let (under_way, unreadable, newest) = {
            let mem = self.mem();
            let under_way = mem.run.as_ref().map(|running| running.run.left_s(ctx.steady_ms));
            (under_way, mem.file.as_ref().err().cloned(), mem.newest)
        };
        if let Some(left) = under_way {
            return Some(BudgetError::Underway(format!(
                "A calibration is under way. It ends in {left} s, or cancel it."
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
            return not_available(format!("The budget's file cannot be used: {why}"));
        }
        if ctx.load.is_none() {
            return not_available(NO_LOAD.to_owned());
        }
        if let Err(why) = &ctx.meter {
            return not_available(format!("The CPU package's draw cannot be read: {why}"));
        }
        let Some(newest) = newest else {
            return Some(BudgetError::WrongState("The power state is not read yet. Try again soon.".to_owned()));
        };
        super::reserve::reserve_refusal(&newest)
    }

    /// Starts a calibration of `step` (the reserve) for the client `who`:
    /// forty-five seconds idle, then the load. A hold of the guard's ends
    /// first. See the module documentation of [`super`] for the refusals;
    /// with one, nothing is changed.
    pub(crate) fn start(
        &self,
        ctx: &Ctx<'_>,
        step: CalibrationStep,
        who: &str,
    ) -> Result<BudgetChange, BudgetError> {
        let (_op, ctx) = self.begin(ctx);
        let ctx = &ctx;
        if let Some(refusal) = self.refusal(ctx) {
            return Err(refusal);
        }
        // Checked by the refusals.
        let Some(load) = ctx.load.cloned() else {
            return Err(BudgetError::NotAvailable(NO_LOAD.to_owned()));
        };
        // The stamp first: a service that dies before the run ends leaves
        // it, and its next start records the end.
        let stamp = RunStamp { step, started_at_unix_s: ctx.now_ms / 1_000 };
        self.stamp(ctx, Some(stamp)).map_err(|why| {
            BudgetError::NotAvailable(format!("The start could not be noted in the budget's file: {why}"))
        })?;
        let mut lines = self.end_hold(ctx, "a calibration began");
        let run = Run::reserve(ctx.steady_ms).begun_at_unix(ctx.now_ms);
        let seconds = run.seconds();
        self.mem().run = Some(Running { run, load, loaded: false, who: who.to_owned(), busy: None, busy_unread: None });
        let state = self.publish(ctx);
        lines.insert(
            0,
            format!(
                "calibration: {} started, for {who}: {RESERVE_PHASE_SECONDS} s idle, then \
                 {RESERVE_PHASE_SECONDS} s loaded; at most {seconds} s",
                step_words(step)
            ),
        );
        Ok(BudgetChange { state, lines })
    }

    /// Writes `stamp` (a run under way, or none) to the numbers' file and
    /// memory, the file first. `Err` says why it could not be written; then
    /// nothing changed.
    fn stamp(&self, ctx: &Ctx<'_>, stamp: Option<RunStamp>) -> Result<(), String> {
        let current = self.mem().file.clone().map_err(|why| format!("it cannot be read: {why}"))?;
        self.save_file(ctx, BudgetFile { under_way: stamp, ..current })
    }

    /// What a start of the service does about a calibration the numbers'
    /// file says is under way while none is in this process: the process
    /// that ran it stopped without ending it. Its outcome is recorded, with
    /// the time, and the stamp is cleared. Nothing for an engine with no
    /// data folder it writes, or while a run is under way in this process.
    /// Returns the lines for the log.
    pub(super) fn stamp_left(&self, ctx: &Ctx<'_>) -> Vec<String> {
        let found = {
            let mem = self.mem();
            if mem.run.is_some() {
                return Vec::new();
            }
            mem.file.as_ref().ok().and_then(|file| file.under_way)
        };
        let Some(stamp) = found else { return Vec::new() };
        if ctx.folder().is_none() {
            return Vec::new();
        }
        let text = stopped_text(stamp);
        let (next, unsaved) = self.recorded(ctx, stamp.step, None, text.clone(), ctx.now_ms / 1_000);
        if let Some(next) = next {
            self.mem().file = Ok(next);
        }
        let mut lines = vec![format!("calibration: {}: {text}", step_words(stamp.step))];
        lines.extend(unsaved.map(|why| format!("calibration: the budget's file could not be written: {why}")));
        self.publish(ctx);
        lines
    }

    /// What a start of the service says about the budget, on every engine
    /// taken into use: a calibration left by the process before, recorded
    /// as ended, and whether the guard watches. Writes the numbers' file
    /// only for such a calibration; reads no GPU and no plan.
    pub(crate) fn at_start(&self, ctx: &Ctx<'_>) -> Vec<String> {
        self.started(ctx)
    }

    /// [`Budget::at_start`]; also what a numbers' file read late says.
    fn started(&self, ctx: &Ctx<'_>) -> Vec<String> {
        let mut lines = self.stamp_left(ctx);
        if self.enabled() {
            lines.push("budget: on; the drain guard watches.".to_owned());
        }
        lines
    }

    /// Notes one GPU's sample (its draw and its power limit in force), for
    /// the pass under way.
    pub(crate) fn gpu_sample(&self, gpu: &GpuId, draw_mw: Option<u32>, limit_mw: Option<u32>) {
        self.mem().gpus.push((gpu.clone(), GpuDraw { draw_mw, limit_mw }));
    }

    /// Notes a system sample as the newest, with the GPUs gathered for its
    /// pass: what a pass does while no calibration is under way and the
    /// budget is off. Reads nothing.
    pub(crate) fn note_system(&self, sample: &SystemSample) {
        note(&mut self.mem(), sample);
    }

    /// Takes one pass's system sample, with the GPU samples noted since the
    /// last: a calibration under way moves on (it may **start the load**,
    /// or end); with the budget on and none under way, the drain guard
    /// judges it, and its hold may **write the power plan**. What the pass
    /// decides is decided under the operation, from the numbers' file as it
    /// is then: a switch-off that landed in between wins. Returns the lines
    /// for the log.
    pub(crate) fn system_sample(&self, ctx: &Ctx<'_>, sample: &SystemSample) -> Vec<String> {
        let (_op, ctx) = self.begin(ctx);
        let ctx = &ctx;
        let gpus = {
            let mut mem = self.mem();
            note(&mut mem, sample);
            mem.newest_gpus.clone()
        };
        if self.under_way() {
            let draws: Vec<(GpuId, Option<u32>)> = gpus.iter().map(|(gpu, draw)| (gpu.clone(), draw.draw_mw)).collect();
            return self.calibration_pass(ctx, sample, draws);
        }
        let Some(file) = self.mem().file.clone().ok().filter(|file| file.enabled) else {
            return Vec::new();
        };
        let (lines, notable) = self.guard_pass(ctx, &file, sample);
        if notable {
            self.publish(ctx);
        }
        lines
    }

    /// One pass of a calibration under way, with the GPUs' draws of the
    /// pass (`None`: not read).
    fn calibration_pass(
        &self,
        ctx: &Ctx<'_>,
        sample: &SystemSample,
        gpus: Vec<(GpuId, Option<u32>)>,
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
            gpus_mw: gpus.iter().filter_map(|(_, mw)| *mw).fold(0u32, u32::saturating_add),
            gpu_unread: gpus.len() < ctx.gpu_ids.len() || gpus.iter().any(|(_, mw)| mw.is_none()),
        };
        let step = {
            let mut mem = self.mem();
            let Some(running) = mem.run.as_mut() else { return Vec::new() };
            running.run.pass(ctx.steady_ms, &reading)
        };
        self.follow(ctx, step)
    }

    /// One look without a pass: ends a run whose readings have been missing
    /// for ten seconds, and a hold of the guard's when no pass has come for
    /// [`GAP_SECONDS`]; reads the numbers' file again while it could not be
    /// read. Returns the lines for the log.
    pub(crate) fn tick(&self, ctx: &Ctx<'_>) -> Vec<String> {
        let (_op, ctx) = self.begin(ctx);
        let ctx = &ctx;
        let mut lines = self.read_again(ctx);
        lines.extend(self.calibration_tick(ctx));
        let stale = {
            let mem = self.mem();
            let last = mem.guard.read_at_ms().unwrap_or(0);
            mem.hold.active() && ctx.steady_ms.saturating_sub(last) > u64::from(GAP_SECONDS) * 1_000
        };
        if stale {
            lines.extend(self.end_hold(ctx, "no reading came"));
            self.publish(ctx);
        }
        lines
    }

    /// Reads the numbers' file again, every [`READ_AGAIN_MS`] at most, when
    /// the read at the start of the process failed (the file was held by
    /// another program at that moment, or the folder did not pass its check
    /// then). Once it can be read, what a start says of the budget is said,
    /// late, and the listeners are told the state. Reads the file only.
    fn read_again(&self, ctx: &Ctx<'_>) -> Vec<String> {
        {
            let mut mem = self.mem();
            if mem.file.is_ok() || ctx.steady_ms < mem.read_again_at_steady_ms {
                return Vec::new();
            }
            mem.read_again_at_steady_ms = ctx.steady_ms.saturating_add(READ_AGAIN_MS);
        }
        let Some((dir, trust)) = ctx.cap.home.store else { return Vec::new() };
        let Ok(file) = super::file::load(dir, trust) else { return Vec::new() };
        {
            let mut mem = self.mem();
            if mem.drain.is_none() {
                mem.drain = file.last_drain.clone();
            }
            mem.file = Ok(file);
        }
        let mut lines = vec!["budget: the budget's file is read now.".to_owned()];
        lines.extend(self.started(ctx));
        let _ = self.publish(ctx);
        lines
    }

    /// [`Budget::tick`] for a calibration under way.
    fn calibration_tick(&self, ctx: &Ctx<'_>) -> Vec<String> {
        let step = {
            let mut mem = self.mem();
            let Some(running) = mem.run.as_mut() else { return Vec::new() };
            running.run.tick(ctx.steady_ms)
        };
        self.follow(ctx, step)
    }

    /// Does what a pass asked for.
    fn follow(&self, ctx: &Ctx<'_>, step: Step) -> Vec<String> {
        match step {
            Step::Go => Vec::new(),
            Step::StartLoad => self.start_load(ctx),
            Step::Done(result) => self.close(ctx, Close::Judged(result)),
            Step::End(reason) => self.close(ctx, Close::Ended(reason)),
        }
    }

    /// Starts the load for the reserve's second phase. **Keeps every core
    /// busy.**
    fn start_load(&self, ctx: &Ctx<'_>) -> Vec<String> {
        let Some((load, who, left, limit_ms)) = self.mem().run.as_ref().map(|running| {
            let run = &running.run;
            let limit_ms = run.load_limit_ms(ctx.steady_ms);
            (Arc::clone(&running.load), running.who.clone(), run.left_s(ctx.steady_ms), limit_ms)
        }) else {
            return Vec::new();
        };
        // Told what is left until the run's load ends by itself.
        if let Err(why) = load.start(Duration::from_millis(limit_ms)) {
            return self.close(ctx, Close::Ended(EndReason::LoadFailed(why)));
        }
        let (busy, busy_unread) = open_busy(ctx);
        if let Some(running) = self.mem().run.as_mut() {
            running.run.mark_load_started(ctx.steady_ms);
            running.loaded = true;
            running.busy = busy;
            running.busy_unread = busy_unread;
        }
        self.publish(ctx);
        vec![format!("calibration: the system reserve, for {who}: idle phase over; loaded for {left} s")]
    }

    /// Ends the run as `how` says: the load stopped, the outcome written
    /// with its sentence and, for a good result, the reserve stored.
    /// Returns the lines for the log.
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
        let mut lines = Vec::new();
        if loaded {
            load.stop();
        }
        let step = run.step();
        let judged = matches!(how, Close::Judged(_));
        let (measured, mut text) = match how {
            Close::Judged(Ok(measured)) => {
                let text = stored_text(&measured);
                (Some(measured), text)
            }
            Close::Judged(Err(refusal)) => (None, refused_text(step, &refusal)),
            Close::Ended(reason) => (None, ended_text(step, run.elapsed_s(ctx.steady_ms), &reason)),
        };
        // A run judged without a single reading of how busy the processors
        // were says that its load could not be checked.
        if judged && !run.load_checked() {
            let why = unchecked.unwrap_or_else(|| "Windows gave no reading of how busy the processors were".to_owned());
            text.push_str(&format!("; the load could not be checked: {why}"));
        }
        let at_unix_s = ctx.now_ms / 1_000;
        let (next, unsaved) = self.recorded(ctx, step, measured, text.clone(), at_unix_s);
        {
            // One change under one lock.
            let mut mem = self.mem();
            if let Some(next) = next {
                mem.file = Ok(next);
            }
            mem.run = None;
        }
        lines.extend(unsaved.map(|why| format!("calibration: the budget's file could not be written: {why}")));
        let outcome = self.state(ctx).last_calibration.map_or(text, |outcome| outcome.text);
        lines.insert(0, format!("calibration: {}, for {who}, ended: {outcome}", step_words(step)));
        self.publish(ctx);
        lines
    }

    /// Cancels the calibration under way, for the client `who`: the load
    /// stopped, nothing stored. With none under way it changes nothing.
    pub(crate) fn cancel(&self, ctx: &Ctx<'_>, who: &str) -> BudgetChange {
        let (_op, ctx) = self.begin(ctx);
        let ctx = &ctx;
        if !self.under_way() {
            return BudgetChange { state: self.state(ctx), lines: Vec::new() };
        }
        let mut lines = self.close(ctx, Close::Ended(EndReason::Cancelled));
        lines.insert(0, format!("calibration: cancelled by {who}"));
        BudgetChange { state: self.state(ctx), lines }
    }

    /// Ends the calibration under way for a stop of the service or a
    /// shutdown of Windows (`why` says which, in the words of the log): the
    /// load stopped. Returns the lines for the log.
    ///
    /// With none under way it costs one look at memory: it does not wait
    /// for the operation, which the stop cannot afford.
    pub(crate) fn end_for_stop(&self, ctx: &Ctx<'_>, why: &str) -> Vec<String> {
        let none = || vec![format!("calibration: none is under way, so none is ended {why}")];
        if !self.under_way() {
            return none();
        }
        let (_op, ctx) = self.begin(ctx);
        let ctx = &ctx;
        // A pass may have ended it while this waited.
        if !self.under_way() {
            return none();
        }
        self.close(ctx, Close::Ended(EndReason::Stopped(why.to_owned())))
    }
}

/// The outcome of a run whose service stopped without ending it, with when
/// it began. Pure.
pub(super) fn stopped_text(stamp: RunStamp) -> String {
    format!(
        "the calibration of {}, begun at {} s since 1970, ended because the service stopped while it ran; \
         nothing was stored",
        step_words(stamp.step),
        stamp.started_at_unix_s
    )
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
