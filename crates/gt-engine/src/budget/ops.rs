//! What a calibration does: start (with every refusal), each pass, the
//! tick, and every way it ends.

use std::sync::Arc;
use std::time::Duration;

use gt_core::budget::{watts_text, CalibrationStep, CURVE_STEP_MHZ, RESERVE_PHASE_SECONDS};
use gt_core::cpu_cap::{CpuCapRefusal, CpuCapStatus, CPU_CAP_FLOOR_MHZ};
use gt_core::{GpuId, SystemSample};

use crate::cpu_cap::CpuCapError;

use super::run::{
    ended_text, refused_text, step_words, stored_text, EndReason, Measured, Reading, Run, Step,
};
use super::file::RunStamp;
use super::{
    Budget, BudgetChange, BudgetError, BudgetFile, Ctx, Running, CALIBRATION_SAFE_MODE,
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

/// How often a numbers' file that could not be read is tried again: five
/// seconds, the pace of the service's other looks.
const READ_AGAIN_MS: u64 = 5_000;

impl Budget {
    /// Why `step` may not start now, as the error to answer; `None` when it
    /// may. Reads the cap's state for the CPU minimum, nothing else.
    fn refusal(&self, ctx: &Ctx<'_>, step: CalibrationStep) -> Option<BudgetError> {
        let (under_way, unreadable, newest) = {
            let mem = self.mem();
            let under_way = mem.run.as_ref().map(|running| {
                let left = running.run.left_s(ctx.steady_ms);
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
            // A cap an earlier run could not put back is not the user's:
            // said as what it is.
            if entry.who.starts_with(&cap_account("")) {
                return Some(BudgetError::CapApplied(format!(
                    "a cap of {} MHz on the processor's frequency that an earlier calibration set \
                     could not be put back yet: clear the cap on the processor's frequency (it puts \
                     back what the plan held before), or restart the service, then start the \
                     calibration again",
                    entry.applied_mhz
                )));
            }
            return Some(BudgetError::CapApplied(format!(
                "a cap of {} MHz on the processor's frequency is applied by hand: clear it first, \
                 then start the calibration again",
                entry.applied_mhz
            )));
        }
        self.gpu_refusal(ctx).err().map(BudgetError::WrongState)
    }

    /// Starts a calibration of `step` for the client `who`. The CPU minimum
    /// **sets the cap to its floor** (which **writes the power plan**), and
    /// only then **starts the load**. See the module documentation of
    /// [`super`] for the refusals; with one, nothing is changed.
    pub(crate) fn start(
        &self,
        ctx: &Ctx<'_>,
        step: CalibrationStep,
        who: &str,
    ) -> Result<BudgetChange, BudgetError> {
        // The CPU minimum is refused beside a GPU that draws, or whose
        // highest limit is not known: every GPU is read first, before the
        // operation is taken, a resting one too (a client asks on purpose).
        let fetched = self.fetch_if(ctx, step == CalibrationStep::CpuMinimum, true);
        let (_op, ctx) = self.begin(ctx);
        let ctx = &ctx;
        self.keep_if(fetched);
        if let Some(refusal) = self.refusal(ctx, step) {
            return Err(refusal);
        }
        // Checked by the refusals.
        let Some(load) = ctx.load.cloned() else {
            return Err(BudgetError::NotAvailable(NO_LOAD.to_owned()));
        };
        let loaded = step == CalibrationStep::CpuMinimum;
        let mut lines = Vec::new();
        let limits = if loaded { self.gpu_refusal(ctx).map_err(BudgetError::WrongState)? } else { Vec::new() };
        // The stamp first, as everything here: a service that dies before
        // the run ends leaves it, and its next start records the end.
        let stamp = RunStamp { step, started_at_unix_s: ctx.now_ms / 1_000 };
        self.stamp(ctx, Some(stamp)).map_err(|why| {
            BudgetError::NotAvailable(format!(
                "the start of the calibration could not be noted in the budget's numbers' file, so \
                 nothing is calibrated: {why}"
            ))
        })?;
        let run = if loaded {
            let allowance = self.mem().file.as_ref().ok().and_then(|file| {
                let allowance = super::clamp::allowance(file, ctx.rating_mw).ok()?;
                Some((allowance, super::clamp::limit_in_use(file, ctx.rating_mw)?))
            });
            // The cap first, then the load: no moment has the load running
            // without a cap that was measured.
            let set = match ctx.caps.set(&ctx.cap, CPU_CAP_FLOOR_MHZ, &cap_account(who)) {
                Ok(set) => set,
                Err(error) => {
                    let text = format!(
                        "the cap on the processor's frequency could not be set to its floor, so \
                         nothing is calibrated: {error}"
                    );
                    return Err(BudgetError::NotAvailable(self.unstamp_after(ctx, text)));
                }
            };
            lines.extend(set.lines);
            let run = Run::curve(ctx.steady_ms, limits, allowance).begun_at_unix(ctx.now_ms);
            // The load is told its own end: it stops by itself then, even
            // while nothing watches the run.
            if let Err(why) = load.start(Duration::from_millis(run.load_limit_ms(ctx.steady_ms))) {
                let mut text = format!("the load could not be started, so nothing is calibrated: {why}");
                if let Err(error) = ctx.caps.clear(&ctx.cap, &cap_account(who)) {
                    text.push_str(&format!("; {}", cap_left_text(CPU_CAP_FLOOR_MHZ, &error.to_string())));
                }
                return Err(BudgetError::NotAvailable(self.unstamp_after(ctx, text)));
            }
            run
        } else {
            Run::reserve(ctx.steady_ms).begun_at_unix(ctx.now_ms)
        };
        let seconds = run.seconds();
        let plan = match step {
            CalibrationStep::CpuMinimum => format!(
                "the cap on the processor's frequency is set to {CPU_CAP_FLOOR_MHZ} MHz, then every \
                 logical processor is kept busy and the cap is raised by {CURVE_STEP_MHZ} MHz a \
                 point at a time"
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
            "calibration: {} started, for {who}: {plan}; it ends in {seconds} s at the latest",
            step_words(step)
        );
        lines.insert(0, line);
        Ok(BudgetChange { state, lines })
    }

    /// Writes `stamp` (a run under way, or none) to the numbers' file and
    /// memory, the file first. `Err` says why it could not be written; then
    /// nothing changed.
    fn stamp(&self, ctx: &Ctx<'_>, stamp: Option<RunStamp>) -> Result<(), String> {
        let current = self.mem().file.clone().map_err(|why| format!("it cannot be read: {why}"))?;
        self.save_file(ctx, BudgetFile { under_way: stamp, ..current })
    }

    /// Takes the stamp of a run that did not start away again, and returns
    /// `text` with a note when that failed.
    fn unstamp_after(&self, ctx: &Ctx<'_>, mut text: String) -> String {
        if let Err(why) = self.stamp(ctx, None) {
            text.push_str(&format!(
                "; the note that it had started could not be taken out of the budget's numbers' \
                 file ({why}), so the next start of the service records it as ended because the \
                 service stopped"
            ));
        }
        text
    }

    /// What a start of the service does about a calibration the numbers'
    /// file says is under way while none is in this process: the process
    /// that ran it stopped without ending it (it was ended, or Windows
    /// stopped). Its outcome is recorded, with the time, and the stamp is
    /// cleared, in the file first; its cap is put back by the cap's own
    /// start. Nothing for an engine with no data folder it writes, or while
    /// a run is under way in this process (an engine that replaces another).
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
        lines.extend(unsaved.map(|why| {
            format!("calibration: the budget's numbers' file could not be written: {why}")
        }));
        self.publish(ctx);
        lines
    }

    /// Notes one GPU's sample (its draw and its power limit in force), for
    /// the pass under way.
    pub(crate) fn gpu_sample(&self, gpu: &GpuId, draw_mw: Option<u32>, limit_mw: Option<u32>) {
        self.mem().gpus.push((gpu.clone(), super::governor::GpuDraw { draw_mw, limit_mw }));
    }

    /// Notes a system sample as the newest, for the refusals at a start,
    /// and forgets the GPU draws noted for its pass: what a pass does while
    /// no calibration is under way.
    pub(crate) fn note_system(&self, sample: &SystemSample) {
        let mut mem = self.mem();
        mem.newest = Some(*sample);
        mem.newest_gpus = std::mem::take(&mut mem.gpus);
    }

    /// Takes one pass's system sample, with the GPU samples noted since the
    /// last, and moves a calibration under way on: it may **set the cap**
    /// (through the cap's control, which **writes the power plan**), **start
    /// the load**, or end the run. With the budget on, the same pass feeds
    /// the clamp, which may **write the power plan** too. Returns the lines
    /// for the log.
    ///
    /// The GPUs' limits the clamp needs are read first, before the operation
    /// is taken ([`Budget::clamp_read_due`]), and only stored under it: no
    /// vendor call is made with the operation held, so a stop, a switch-off
    /// and every request never wait behind a driver call. What the pass
    /// decides is decided under the operation, from the numbers' file as it
    /// is then: a switch-off that landed in between wins, and no cap is
    /// written after it.
    pub(crate) fn system_sample(&self, ctx: &Ctx<'_>, sample: &SystemSample) -> Vec<String> {
        let fetched = self.fetch_if(ctx, self.clamp_read_due(ctx), false);
        let (_op, ctx) = self.begin(ctx);
        let ctx = &ctx;
        self.keep_if(fetched);
        let gpus = {
            let mut mem = self.mem();
            mem.newest = Some(*sample);
            mem.newest_gpus = std::mem::take(&mut mem.gpus);
            mem.newest_gpus.clone()
        };
        let mut lines = if self.under_way() {
            let draws: Vec<(GpuId, Option<u32>)> =
                gpus.iter().map(|(gpu, draw)| (gpu.clone(), draw.draw_mw)).collect();
            self.calibration_pass(ctx, sample, draws)
        } else {
            Vec::new()
        };
        lines.extend(self.clamp_pass(ctx, sample, gpus.into_iter().map(|(_, gpu)| gpu).collect()));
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
            gpu_unread: gpus.len() < ctx.gpu_count || gpus.iter().any(|(_, mw)| mw.is_none()),
            gpu_draws: gpus,
        };
        if let Some(lines) = self.cap_lost(ctx) {
            return lines;
        }
        let step = {
            let mut mem = self.mem();
            let Some(running) = mem.run.as_mut() else { return Vec::new() };
            running.run.pass(ctx.steady_ms, &reading)
        };
        self.follow(ctx, step)
    }

    /// One look without a pass: ends a run whose readings have been missing
    /// for ten seconds (no pass came at all), or whose cap was taken away.
    /// Returns the lines for the log.
    pub(crate) fn tick(&self, ctx: &Ctx<'_>) -> Vec<String> {
        let (_op, ctx) = self.begin(ctx);
        let ctx = &ctx;
        let mut lines = self.read_again(ctx);
        lines.extend(self.calibration_tick(ctx));
        lines.extend(self.clamp_tick(ctx));
        lines
    }

    /// Reads the numbers' file again, every [`READ_AGAIN_MS`] at most, when
    /// the read at the start of the
    /// process failed (the file was held by another program at that
    /// moment, or the folder did not pass its check then). Until
    /// 2026-12-02 one failed read left the budget unavailable for the
    /// whole run: a budget the user had switched on did not clamp, and a
    /// learned limit was not in use. Once it can be read, what a start
    /// says of the budget is said, late, and the listeners are told the
    /// state. Reads the file only. With the operation held; costs one
    /// look at memory when the file is known.
    fn read_again(&self, ctx: &Ctx<'_>) -> Vec<String> {
        {
            // The tick comes several times a second: an unreadable file is
            // tried every five seconds, by the clock that cannot go back.
            let mut mem = self.mem();
            if mem.file.is_ok() || ctx.steady_ms < mem.read_again_at_steady_ms {
                return Vec::new();
            }
            mem.read_again_at_steady_ms = ctx.steady_ms.saturating_add(READ_AGAIN_MS);
        }
        let Some((dir, trust)) = ctx.cap.home.store else { return Vec::new() };
        let Ok(file) = super::file::load(dir, trust) else { return Vec::new() };
        self.mem().file = Ok(file);
        let mut lines = vec!["budget: the numbers' file, which could not be read when the service \
                              started, is read now"
            .to_owned()];
        // With the operation held: the GPUs' limits as read last (the
        // clamp's next pass reads them where they are due).
        lines.extend(self.started(ctx));
        let _ = self.publish(ctx);
        lines
    }

    /// [`Budget::tick`] for a calibration under way.
    fn calibration_tick(&self, ctx: &Ctx<'_>) -> Vec<String> {
        if let Some(lines) = self.cap_lost(ctx) {
            return lines;
        }
        let step = {
            let mut mem = self.mem();
            let Some(running) = mem.run.as_mut() else { return Vec::new() };
            running.run.tick(ctx.steady_ms)
        };
        self.follow(ctx, step)
    }

    /// Ends the run when the cap it set is no longer its own; `None` when
    /// there is no run, it set none, or the cap is still its own.
    fn cap_lost(&self, ctx: &Ctx<'_>) -> Option<Vec<String>> {
        let (who, mhz) = {
            let mem = self.mem();
            let running = mem.run.as_ref().filter(|running| running.run.cap_set())?;
            (running.who.clone(), running.run.cap_mhz())
        };
        if cap_is_ours(ctx, &who, mhz) {
            return None;
        }
        Some(self.close(ctx, Close::Ended(EndReason::CapGone)))
    }

    /// Does what a pass asked for.
    fn follow(&self, ctx: &Ctx<'_>, step: Step) -> Vec<String> {
        match step {
            Step::Go => Vec::new(),
            Step::SetCap(mhz) => self.set_cap(ctx, mhz),
            Step::StartLoad => self.start_load(ctx),
            Step::Done(result) => self.close(ctx, Close::Judged(result)),
            Step::End(reason) => self.close(ctx, Close::Ended(reason)),
        }
    }

    /// Raises the cap to `mhz` through the cap's control, for the curve's
    /// next point. **Writes the power plan**, journal first.
    fn set_cap(&self, ctx: &Ctx<'_>, mhz: u32) -> Vec<String> {
        let Some((who, point)) =
            self.mem().run.as_ref().map(|running| (running.who.clone(), running.run.points().last().copied()))
        else {
            return Vec::new();
        };
        if ctx.caps.entry().is_some_and(|entry| entry.who != cap_account(&who)) {
            return self.close(ctx, Close::Ended(EndReason::CapSetByHand));
        }
        // A raise that fails is put back by the cap control to no cap: the
        // load stops first, inside the same call, before that put-back.
        let load = self.mem().run.as_ref().map(|running| Arc::clone(&running.load));
        let stop = || {
            if let Some(load) = &load {
                load.stop();
            }
        };
        match ctx.caps.set_guarded(&ctx.cap, mhz, &cap_account(&who), Some(&stop)) {
            Ok(change) => {
                if let Some(running) = self.mem().run.as_mut() {
                    running.run.mark_cap_set(ctx.steady_ms);
                }
                let measured = point.map_or(String::new(), |point| {
                    format!(
                        "the point at {} MHz is {} W; ",
                        point.cap_mhz,
                        watts_text(i64::from(point.mw))
                    )
                });
                let mut lines = vec![format!(
                    "calibration: the CPU minimum, for {who}: {measured}the cap on the processor's \
                     frequency is raised to {mhz} MHz for the next point"
                )];
                lines.extend(change.lines);
                lines
            }
            // The plan's own cap is below the next point: nothing was
            // written, and above it the plan's cap binds. The curve ends
            // there, judged with what was measured (its cap is put back by
            // the end as on every way out).
            Err(CpuCapError::Refused(CpuCapRefusal::WouldRaise { asked, existing })) => {
                let ends = self
                    .mem()
                    .run
                    .as_mut()
                    .and_then(|running| running.run.plan_cap_binds(ctx.steady_ms, asked, existing));
                match ends {
                    Some(step) => self.follow(ctx, step),
                    None => {
                        let refusal = CpuCapRefusal::WouldRaise { asked, existing };
                        self.close(ctx, Close::Ended(EndReason::CapFailed(refusal.to_string())))
                    }
                }
            }
            Err(error) => self.close(ctx, Close::Ended(EndReason::CapFailed(error.to_string()))),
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
        let mut lines = Vec::new();
        // Whether the journal holds a cap of this run's is told by its
        // account alone: a raise refused before its write (the plan's own
        // lower cap, a plan or journal that cannot be read) leaves the
        // entry at the cap before, whatever the run asked for last, and
        // that cap is the run's to put back. (Until 2026-12-02 the cap was
        // the run's only at the megahertz it asked for last, and such a
        // cap stayed in the plan.)
        let mut ours = run.cap_set() && cap_held(ctx, &who).is_some();
        // Near the allowance, or with a GPU awake: the cap goes back to the
        // floor before the load stops.
        if ours && run.floor_first() && run.cap_mhz() > CPU_CAP_FLOOR_MHZ {
            // A put-back to the floor that fails stops the load before the
            // cap control puts back what was there before.
            let stop = || load.stop();
            match ctx.caps.set_guarded(&ctx.cap, CPU_CAP_FLOOR_MHZ, &cap_account(&who), Some(&stop)) {
                Ok(change) => lines.extend(change.lines),
                Err(_) => ours = cap_held(ctx, &who).is_some(),
            }
        }
        // The load always stops before the cap is cleared.
        if loaded {
            load.stop();
        }
        let mut cap_note = None;
        if let Some(mhz) = cap_held(ctx, &who).filter(|_| ours) {
            match ctx.caps.clear(&ctx.cap, &cap_account(&who)) {
                Ok(change) => lines.extend(change.lines),
                Err(error) => cap_note = Some(cap_left_text(mhz, &error.to_string())),
            }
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

    /// Cancels the calibration under way, for the client `who`: the load
    /// stopped, the cap taken away (**which writes the power plan**),
    /// nothing stored. With none under way it changes nothing.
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
    /// shutdown of Windows (`why` says which, in the words of the log):
    /// the load stopped and the cap taken away (**which writes the power
    /// plan**), before the cap's own put-back. Returns the lines for the
    /// log.
    ///
    /// With none under way it costs one look at memory: it does not wait
    /// for the operation, which the stop cannot afford (the cap's own
    /// put-back comes next on the same thread, within the stop's seconds).
    /// A run that a start in flight sets going after this look is ended by
    /// the stop's second look, once it has the gate for changes (the
    /// service's `settle_again_after_the_gate`).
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
        "the calibration of {}, begun at {} s since 1970, ended because the service stopped without \
         ending it (the service was ended, or Windows stopped, while it ran); nothing was stored, \
         and the cap it may have set is put back by the service's start",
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

/// Whether the cap's journal holds the cap of `mhz` a calibration for
/// `client` set: what a run under way checks at each look, where the cap it
/// set last and the journal's always agree unless somebody else changed it.
fn cap_is_ours(ctx: &Ctx<'_>, client: &str, mhz: u32) -> bool {
    cap_held(ctx, client) == Some(mhz)
}

/// The cap, in megahertz, the cap's journal holds under the account of a
/// calibration for `client`, whatever its megahertz; `None` without one.
fn cap_held(ctx: &Ctx<'_>, client: &str) -> Option<u32> {
    ctx.caps.entry().filter(|entry| entry.who == cap_account(client)).map(|entry| entry.applied_mhz)
}

/// What an outcome says when the cap of `mhz` a run set could not be put
/// back at its end, for `error`: that it stays, what the user can do now,
/// and what puts it back by itself. Pure.
pub(super) fn cap_left_text(mhz: u32, error: &str) -> String {
    format!(
        "the cap of {mhz} MHz it set on the processor's frequency could not be put back ({error}), \
         so it stays in the power plan for now: clear the cap on the processor's frequency to put \
         back what the plan held before, or the stop of the service and its next start put it back"
    )
}
