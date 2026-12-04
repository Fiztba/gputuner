//! Setting the limits, clearing them, the guard's hold, and every put-back:
//! the journal first, the write class by class, the read-back, and putting
//! back what was there before.

use gt_core::cpu_cap::{
    check_class_limit, check_cpu_cap, classes_words, ClassCaps, ClassLimits, ClassPresence,
    CpuCapIncident, CpuCapIncidentKind, CpuCapRefusal, CpuLimit, PlanCaps, CPU_CAP_CLASSES,
    NO_CLASS_ZERO,
};

use super::state::{read_plan, unavailable, CAP_SAFE_MODE, NO_POWER_PLAN};
use super::{
    before_caps, caps_text, changes, put_back_entry_target, written_text, CapEntry, CpuCap,
    CpuCapChange, CpuCapError, Ctx, PowerPlan,
};
use crate::tuning::store::Phase;
use crate::tuning::unix_now;

/// What a put-back found and did.
pub(super) enum PutBack {
    /// Some class still held this app's value: the plan held `now`, and
    /// `to` was written and read back.
    Done {
        /// What the plan held.
        now: PlanCaps,
        /// What it holds now.
        to: PlanCaps,
    },
    /// No class held this app's value any more (or already held what was
    /// there before): nothing was written. The plan holds `now`.
    Nothing {
        /// What the plan holds.
        now: PlanCaps,
    },
}

/// Which classes a put-back takes for this app's.
#[derive(Clone, Copy)]
pub(super) enum Whose {
    /// Those that hold a value this app wrote there.
    Ours,
    /// Every class: a write of this app's that has just failed, so whatever
    /// a class reads, it is what that write left.
    Every,
}

/// What a request asks of the limits.
#[derive(Debug, Clone)]
pub(crate) enum Request {
    /// The same limit for every group (the single number of an older client,
    /// and the budget's cap).
    Every(u32),
    /// A limit, or none, for the classes named; the others are left.
    Limits(Vec<CpuLimit>),
    /// The guard's hold, or none, for the classes named. Never stored.
    Hold(Vec<CpuLimit>),
}

/// An incident of `kind`, now.
pub(super) fn incident(kind: CpuCapIncidentKind, detail: String) -> CpuCapIncident {
    CpuCapIncident { at_unix_s: unix_now(), kind, detail }
}

/// The plan of `ctx`, or why the cap cannot be reached.
fn power<'a>(ctx: &Ctx<'a>) -> Result<&'a dyn PowerPlan, CpuCapError> {
    ctx.plan.ok_or_else(|| CpuCapError::NotAvailable(NO_POWER_PLAN.to_owned()))
}

/// The lower of two limits, where there are any.
fn lower(a: Option<u32>, b: Option<u32>) -> Option<u32> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (one, None) | (None, one) => one,
    }
}

/// Which classes have cores, from the machine's groups.
pub(super) fn with_cores(power: &dyn PowerPlan) -> Result<ClassPresence, String> {
    let groups = power.core_groups()?;
    Ok(std::array::from_fn(|class| groups.iter().any(|group| group.class == class && group.cores > 0)))
}

/// Why no class can be limited here.
const NO_GROUP: &str = "no group of cores can be limited on this machine";

impl CpuCap {
    /// Puts back what `entry` recorded from before, in its plan, where the
    /// plan still holds one of the values this app wrote ([`Whose::Ours`]),
    /// or in every class ([`Whose::Every`]), and reads it back. Only the
    /// classes that change are written. **Writes the power plan** when
    /// anything is to change. `Err` is a sentence that says what the plan
    /// holds.
    pub(super) fn put_back_entry(
        &self,
        ctx: &Ctx<'_>,
        entry: &CapEntry,
        whose: Whose,
    ) -> Result<PutBack, String> {
        let power = ctx.plan.ok_or_else(|| NO_POWER_PLAN.to_owned())?;
        let plan = &entry.plan;
        let now = power.mains_caps(plan).map_err(|why| {
            format!("the power plan {plan}'s maximum processor frequency cannot be read: {why}")
        })?;
        // A class that is absent is never written and never expected back,
        // whatever the entry holds for it.
        let to = match whose {
            Whose::Ours => put_back_entry_target(&now, entry),
            Whose::Every => before_caps(entry, now.present),
        };
        if to == now {
            return Ok(PutBack::Nothing { now });
        }
        if let Err(why) = power.write_mains_caps(plan, &changes(&now, &to)) {
            let holds = power.mains_caps(plan).map_or_else(
                |error| format!("cannot be read ({error})"),
                |caps| format!("holds {} on mains", caps_text(&caps)),
            );
            return Err(format!(
                "Windows refused to put back {} in the power plan {plan}: {why}; the plan {holds}",
                caps_text(&to)
            ));
        }
        match power.mains_caps(plan) {
            Ok(back) if back == to => Ok(PutBack::Done { now, to }),
            Ok(back) => Err(format!(
                "{} was put back in the power plan {plan} and reads back as {}",
                caps_text(&to),
                caps_text(&back)
            )),
            Err(why) => Err(format!(
                "{} was put back in the power plan {plan} and cannot be read back: {why}",
                caps_text(&to)
            )),
        }
    }

    /// Closes the entry, with `incident` as the newest when there is one,
    /// in memory whatever happens to the file. Returns why the file could
    /// not be written, as a line for the log, when it could not.
    pub(super) fn close(&self, ctx: &Ctx<'_>, incident: Option<CpuCapIncident>) -> Option<String> {
        // A file that cannot be read is never rewritten.
        let Ok(mut next) = self.file() else { return None };
        next.entry = None;
        if incident.is_some() {
            next.incident = incident;
        }
        self.record(ctx, next).map(|why| {
            format!("cap: the cap's journal could not be written after its entry was closed: {why}")
        })
    }

    /// Keeps the entry and records `incident` as the newest, in memory
    /// whatever happens to the file.
    pub(super) fn note(&self, ctx: &Ctx<'_>, incident: CpuCapIncident) {
        let Ok(mut next) = self.file() else { return };
        next.incident = Some(incident);
        let _ = self.record(ctx, next);
    }

    /// Writes `entry` to the journal first (flushed), then `wanted` to the
    /// classes of its plan in `wanted.present`, and reads them back. **Writes
    /// the power plan.** On success the entry is marked applied. A write that
    /// Windows refused or that does not read back is put back in every class
    /// (what was there before this app's first change), the entry closed,
    /// every hold ended and the incident `apply_failed` recorded; when the
    /// put-back fails too, the entry stays for the next start and the
    /// incident is `put_back_failed`. `Ok` holds a line for the log when the
    /// journal could not be marked applied. `on_failure`, when given, is
    /// called after a write that failed and before anything is put back.
    pub(super) fn write_entry(
        &self,
        ctx: &Ctx<'_>,
        entry: CapEntry,
        wanted: PlanCaps,
        on_failure: Option<&dyn Fn()>,
    ) -> Result<Option<String>, CpuCapError> {
        let power = power(ctx)?;
        let mut next = self.file().map_err(CpuCapError::NotAvailable)?;
        next.entry = Some(entry.clone());
        self.commit(ctx, next.clone())?;
        let plan = &entry.plan;
        let what = format!("a cap of {}", written_text(&entry.written(), &wanted_present(&wanted, &entry)));
        let written = if wanted.present.iter().any(|&class| class) {
            power.write_mains_caps(plan, &wanted)
        } else {
            Ok(())
        };
        let back = power.mains_caps(plan);
        let reads_back = |back: &PlanCaps| {
            (0..CPU_CAP_CLASSES).filter(|&class| wanted.present[class]).all(|class| back.mhz[class] == wanted.mhz[class])
        };
        let cause = match (&written, &back) {
            (Ok(()), Ok(back)) if reads_back(back) => {
                if let Some(held) = next.entry.as_mut() {
                    held.phase = Phase::Applied;
                    // Every class reads the new values: no earlier one is left.
                    held.earlier_mhz.clear();
                }
                let unsaved = self.record(ctx, next).map(|why| {
                    format!(
                        "cap: the cap's journal could not be marked applied ({why}); the entry \
                         written before stays, and a start of the service puts the cap back"
                    )
                });
                return Ok(unsaved);
            }
            (Err(why), _) => CpuCapError::Windows(format!(
                "Windows refused the write of {what} in the power plan {plan}: {why}"
            )),
            (Ok(()), Ok(back)) => CpuCapError::ReadbackMismatch(format!(
                "{what} written to the power plan {plan} reads back as {}",
                caps_text(back)
            )),
            (Ok(()), Err(why)) => CpuCapError::ReadbackMismatch(format!(
                "{what} written to the power plan {plan} cannot be read back: {why}"
            )),
        };
        if let Some(on_failure) = on_failure {
            on_failure();
        }
        Err(self.undo(ctx, &entry, &cause.to_string(), cause))
    }

    /// What a failed write ends with: what was written is put back, and
    /// the error says how that went.
    fn undo(
        &self,
        ctx: &Ctx<'_>,
        entry: &CapEntry,
        what: &str,
        cause: CpuCapError,
    ) -> CpuCapError {
        let rebuild = |text: String| match cause {
            CpuCapError::ReadbackMismatch(_) => CpuCapError::ReadbackMismatch(text),
            _ => CpuCapError::Windows(text),
        };
        match self.put_back_entry(ctx, entry, Whose::Every) {
            Ok(done) => {
                let held = match done {
                    PutBack::Done { to, .. } | PutBack::Nothing { now: to } => to,
                };
                let detail = format!(
                    "{what}; what was there before was put back, and the plan holds {} on mains",
                    caps_text(&held)
                );
                let failed = incident(CpuCapIncidentKind::ApplyFailed, detail.clone());
                let _ = self.close(ctx, Some(failed));
                self.end_holds();
                rebuild(detail)
            }
            Err(why) => {
                let detail = format!(
                    "{what}; it could not be put back: {why}. Its journal entry stays, and the \
                     next start of the service puts it back"
                );
                self.note(ctx, incident(CpuCapIncidentKind::PutBackFailed, detail.clone()));
                rebuild(detail)
            }
        }
    }

    /// Carries out `request` for `who`, with the operation held, calling
    /// `on_failure` (when given) as soon as a write has failed, before what
    /// was there before is put back. **Writes the power plan.** A request
    /// that fails after it changed something on the way keeps the lines
    /// about that for the next look of the watch. Nothing is stored here:
    /// [`CpuCap::user`] stores.
    pub(crate) fn request(
        &self,
        ctx: &Ctx<'_>,
        request: Request,
        who: &str,
        on_failure: Option<&dyn Fn()>,
    ) -> Result<CpuCapChange, CpuCapError> {
        let _op = self.begin();
        let mut lines = Vec::new();
        let outcome = self.set_locked(ctx, request, who, on_failure, &mut lines);
        if outcome.is_err() {
            self.keep_unlogged(lines);
        }
        outcome
    }

    /// A request of the user's (`set_cpu_cap`): carried out, then the
    /// user's limits stored, so that a start of the service applies them
    /// again. A class a request of limits does not name keeps its stored
    /// limit. **Writes the power plan** and the limits' file.
    pub(crate) fn user(&self, ctx: &Ctx<'_>, request: Request, who: &str) -> Result<CpuCapChange, CpuCapError> {
        let _op = self.begin();
        // The new limits are in memory before the state is published, so
        // that one event says all; put back if the request fails.
        let earlier = self.limits();
        let mut stored = earlier;
        match &request {
            Request::Every(mhz) => stored = [Some(*mhz); CPU_CAP_CLASSES],
            Request::Limits(named) => {
                for limit in named {
                    if let Some(slot) = stored.get_mut(limit.class) {
                        *slot = limit.mhz;
                    }
                }
            }
            Request::Hold(_) => {}
        }
        self.mem().limits = stored;
        let mut lines = Vec::new();
        let outcome = self.set_locked(ctx, request.clone(), who, None, &mut lines);
        let mut change = match outcome {
            Ok(change) => change,
            Err(error) => {
                self.mem().limits = earlier;
                self.keep_unlogged(lines);
                return Err(error);
            }
        };
        if let Request::Every(_) = request {
            // Only the groups got the number.
            stored = self.entry().map_or([None; CPU_CAP_CLASSES], |entry| entry.asked());
        }
        change.lines.extend(self.store_limits(ctx, stored, who));
        Ok(change)
    }

    /// [`CpuCap::request`], with the operation held; `lines` gathers the
    /// lines for the log.
    pub(super) fn set_locked(
        &self,
        ctx: &Ctx<'_>,
        request: Request,
        who: &str,
        on_failure: Option<&dyn Fn()>,
        lines: &mut Vec<String>,
    ) -> Result<CpuCapChange, CpuCapError> {
        let read = read_plan(ctx);
        let file = self.file();
        if let Some(reason) = unavailable(ctx, read.as_ref(), file.as_ref().err()) {
            return Err(CpuCapError::NotAvailable(reason));
        }
        let power = power(ctx)?;
        // An entry that is not this process's watched cap (one a run left,
        // or one whose put-back failed) is put back first.
        let stale = |entry: &CapEntry| entry.phase == Phase::Pending || !entry.is_this_process();
        if let Some(entry) = self.entry().filter(stale) {
            lines.push(self.settle_stale(ctx, &entry)?);
        }
        // A change of the plan, or a value somebody replaced, is dealt with
        // as the watch deals with it, before anything is decided.
        lines.extend(self.watch_locked(ctx));
        let not_read = |why: String| CpuCapError::NotAvailable(why);
        let active = power
            .active_plan()
            .map_err(|why| not_read(format!("the active power plan cannot be read: {why}")))?;
        let now = power.mains_caps(&active).map_err(|why| {
            not_read(format!(
                "the active power plan's maximum processor frequency cannot be read: {why}"
            ))
        })?;
        // A cap of this app's that is still in another plan (its put-back
        // failed) would lose its entry to the new one: nothing new then.
        if let Some(left) = self.entry().filter(|entry| entry.plan != active) {
            return Err(CpuCapError::Windows(format!(
                "this app's cap of {} MHz is still in the power plan {}, which is no longer the \
                 active one, and could not be put back there, so no new cap was written",
                left.applied_mhz, left.plan
            )));
        }
        if !now.present[0] {
            return Err(CpuCapError::NotAvailable(NO_CLASS_ZERO.to_owned()));
        }
        let cores = with_cores(power).map_err(|why| {
            not_read(format!("the processor's groups of cores cannot be read: {why}"))
        })?;
        let settable: ClassPresence = std::array::from_fn(|class| cores[class] && now.present[class]);
        let in_force = |entry: &CapEntry| entry.phase == Phase::Applied && entry.plan == active;
        let held = self.entry().filter(in_force);
        let present_only = |caps: ClassCaps| -> ClassCaps {
            std::array::from_fn(|class| if now.present[class] { caps[class] } else { 0 })
        };
        let prev_written = held.as_ref().map_or([0; CPU_CAP_CLASSES], |entry| present_only(entry.written()));
        let prev_asked: ClassLimits = held.as_ref().map_or([None; CPU_CAP_CLASSES], CapEntry::asked);
        // What a class held before this app's first change: the journal's
        // value while this app's is in it, else what it holds now.
        let before: ClassCaps = std::array::from_fn(|class| match &held {
            Some(entry) if prev_written[class] != 0 => entry.before_mhz[class],
            _ => now.mhz[class],
        });
        let mut holds = self.holds();
        let (asked, touched) = decide(&request, &cores, &settable, &now, &before, prev_asked, &mut holds)?;
        // The plan holds, for each class, the lower of the asked limit and
        // the hold; a hold never raises what the class held before.
        let new_written: ClassCaps = std::array::from_fn(|class| {
            if !settable[class] {
                return 0;
            }
            let hold = holds[class].map(|hold| if before[class] != 0 { hold.min(before[class]) } else { hold });
            lower(asked[class], hold).unwrap_or(0)
        });
        let values: ClassCaps =
            std::array::from_fn(|class| if new_written[class] != 0 { new_written[class] } else { before[class] });
        // One number for every class writes each of them, as it always did;
        // a limit by class writes a class only when its value changes.
        let every = matches!(request, Request::Every(_));
        let write: ClassPresence = std::array::from_fn(|class| {
            now.present[class]
                && ((touched[class] && settable[class] && (every || values[class] != now.mhz[class]))
                    || new_written[class] != prev_written[class])
        });
        self.mem().holds = holds;
        if !write.iter().any(|&class| class) && new_written == prev_written {
            return Ok(CpuCapChange { state: self.publish(ctx), lines: std::mem::take(lines) });
        }
        if new_written.iter().all(|&mhz| mhz == 0) {
            return self.release(ctx, held, who, lines);
        }
        let wanted = PlanCaps::new(values, write);
        let earlier_mhz = held.as_ref().map_or_else(Vec::new, |entry| {
            entry.ours().into_iter().filter(|mhz| !new_written.contains(mhz)).collect()
        });
        let entry = CapEntry {
            plan: active.clone(),
            before_mhz: before,
            applied_mhz: new_written.iter().copied().max().unwrap_or(0),
            asked_mhz: Some(asked),
            written_mhz: Some(new_written),
            phase: Phase::Pending,
            applied_at_unix_s: unix_now(),
            boot_session: ctx.boot_session,
            who: held.as_ref().filter(|_| matches!(request, Request::Hold(_))).map_or_else(|| who.to_owned(), |entry| entry.who.clone()),
            process: crate::ceiling::process_token(),
            earlier_mhz,
        };
        let outcome = self.write_entry(ctx, entry, wanted, on_failure);
        let state = self.publish(ctx);
        let unsaved = outcome?;
        let after: ClassCaps = std::array::from_fn(|class| if write[class] { values[class] } else { now.mhz[class] });
        // One value in every class reads as it did before groups were known.
        let text = written_text(&new_written, &settable_or_present(&settable, &now.present));
        let what = if text.contains('/') {
            format!("{text} written by class to")
        } else {
            format!("{text} written to every class of")
        };
        lines.push(format!(
            "cap: {what} the power plan {active} on mains, for {who}: {} -> {}; what a \
             put-back writes: {}",
            caps_text(&now),
            caps_text(&PlanCaps::new(after, now.present)),
            caps_text(&PlanCaps::new(before, now.present))
        ));
        lines.extend(unsaved);
        Ok(CpuCapChange { state, lines: std::mem::take(lines) })
    }

    /// Nothing of this app's is wanted in the plan any more: the classes
    /// that still hold its values are put back and the entry closed. With
    /// nothing held, nothing is written.
    fn release(
        &self,
        ctx: &Ctx<'_>,
        held: Option<CapEntry>,
        who: &str,
        lines: &mut Vec<String>,
    ) -> Result<CpuCapChange, CpuCapError> {
        let Some(entry) = held else {
            return Ok(CpuCapChange { state: self.publish(ctx), lines: std::mem::take(lines) });
        };
        match self.put_back_entry(ctx, &entry, Whose::Ours) {
            Ok(done) => {
                lines.push(format!("cap: {}, for {who}", put_back_words(&entry, &done)));
                lines.extend(self.close(ctx, None));
                Ok(CpuCapChange { state: self.publish(ctx), lines: std::mem::take(lines) })
            }
            Err(why) => {
                let detail = format!(
                    "the cap of {} MHz could not be put back in the power plan {}: {why}",
                    entry.applied_mhz, entry.plan
                );
                self.note(ctx, incident(CpuCapIncidentKind::PutBackFailed, detail.clone()));
                let _ = self.publish(ctx);
                Err(CpuCapError::Windows(format!("{detail}; it is still applied")))
            }
        }
    }

    /// Puts back an entry a run left, or one whose put-back failed, before
    /// a new cap is set. `Err` when it cannot be: nothing new is written.
    fn settle_stale(&self, ctx: &Ctx<'_>, entry: &CapEntry) -> Result<String, CpuCapError> {
        match self.put_back_entry(ctx, entry, Whose::Ours) {
            Ok(done) => {
                let line = format!("cap: {}, before a new cap is set", put_back_words(entry, &done));
                let unsaved = self.close(ctx, None);
                Ok(unsaved.map_or(line.clone(), |unsaved| format!("{line}; {unsaved}")))
            }
            Err(why) => {
                let detail = format!(
                    "a cap of {} MHz this app wrote to the power plan {} could not be put back: \
                     {why}",
                    entry.applied_mhz, entry.plan
                );
                self.note(ctx, incident(CpuCapIncidentKind::PutBackFailed, detail.clone()));
                let _ = self.publish(ctx);
                Err(CpuCapError::Windows(format!("{detail}; no new cap was written")))
            }
        }
    }

    /// Puts back what was there before this app's first change and closes
    /// the entry, for the client `who`, and forgets the stored limits.
    /// **Writes the power plan** where it still holds this app's cap, and
    /// the limits' file. With nothing applied it changes nothing and
    /// answers the state. While the guard holds a class, the hold stays in
    /// the plan: only the asked limits go.
    pub(crate) fn user_clear(&self, ctx: &Ctx<'_>, who: &str) -> Result<CpuCapChange, CpuCapError> {
        let _op = self.begin();
        let earlier = self.limits();
        self.mem().limits = [None; CPU_CAP_CLASSES];
        let mut change = match self.clear_locked(ctx, who) {
            Ok(change) => change,
            Err(error) => {
                self.mem().limits = earlier;
                return Err(error);
            }
        };
        if earlier.iter().any(Option::is_some) {
            change.lines.extend(self.store_limits(ctx, [None; CPU_CAP_CLASSES], who));
        }
        Ok(change)
    }

    /// [`CpuCap::clear`], with the operation held.
    fn clear_locked(&self, ctx: &Ctx<'_>, who: &str) -> Result<CpuCapChange, CpuCapError> {
        if ctx.safe_mode {
            return Err(CpuCapError::NotAvailable(CAP_SAFE_MODE.to_owned()));
        }
        let file = self.file().map_err(|why| {
            CpuCapError::NotAvailable(format!("the cap's journal cannot be used: {why}"))
        })?;
        let Some(entry) = file.entry else {
            return Ok(CpuCapChange { state: self.state(ctx), lines: Vec::new() });
        };
        power(ctx)?;
        if self.holds().iter().any(Option::is_some) {
            // Only the asked limits go; the hold stays in the plan.
            let none: Vec<CpuLimit> = (0..CPU_CAP_CLASSES)
                .filter(|&class| entry.asked()[class].is_some())
                .map(|class| CpuLimit { class, mhz: None })
                .collect();
            let mut lines = Vec::new();
            let outcome = self.set_locked(ctx, Request::Limits(none), who, None, &mut lines);
            if outcome.is_err() {
                self.keep_unlogged(lines);
            }
            return outcome;
        }
        let outcome = self.put_back_entry(ctx, &entry, Whose::Ours);
        let lines = match outcome {
            Ok(done) => {
                let mut lines = vec![format!("cap: {}, for {who}", put_back_words(&entry, &done))];
                lines.extend(self.close(ctx, None));
                lines
            }
            Err(why) => {
                let detail = format!(
                    "the cap of {} MHz could not be put back in the power plan {}: {why}",
                    entry.applied_mhz, entry.plan
                );
                self.note(ctx, incident(CpuCapIncidentKind::PutBackFailed, detail.clone()));
                let _ = self.publish(ctx);
                return Err(CpuCapError::Windows(format!("{detail}; it is still applied")));
            }
        };
        Ok(CpuCapChange { state: self.publish(ctx), lines })
    }

    /// Gives or takes away the guard's hold for the classes named (`mhz`
    /// `None` takes it away), for `who`. The plan then holds, for each
    /// class, the lower of the asked limit and the hold, through the same
    /// journal, read-back and watch. **Writes the power plan.** A hold is
    /// never stored.
    pub(crate) fn hold(&self, ctx: &Ctx<'_>, holds: Vec<CpuLimit>, who: &str) -> Result<CpuCapChange, CpuCapError> {
        self.request(ctx, Request::Hold(holds), who, None)
    }

    /// Puts the cap back for a stop of the service or a shutdown of Windows
    /// (`why` says which, for the log). **Writes the power plan** where it
    /// still holds this app's cap. Returns the lines for the log. The
    /// user's stored limits stay stored; every hold ends.
    pub(crate) fn put_back_for_stop(&self, ctx: &Ctx<'_>, why: &str) -> Vec<String> {
        let _op = self.begin();
        self.mem().holds = [None; CPU_CAP_CLASSES];
        let entry = match self.file() {
            Err(error) => {
                return vec![format!(
                    "cap: the cap's journal cannot be used ({error}), so nothing is put back {why}"
                )]
            }
            Ok(file) => file.entry,
        };
        let Some(entry) = entry else {
            return vec![format!(
                "cap: no cap of this app's is applied, so nothing is put back {why}"
            )];
        };
        if ctx.safe_mode || ctx.plan.is_none() {
            let reason = if ctx.safe_mode { CAP_SAFE_MODE } else { NO_POWER_PLAN };
            return vec![format!(
                "cap: the cap of {} MHz in the power plan {} is not put back {why}: {reason}; it is \
                 put back when the service starts next",
                entry.applied_mhz, entry.plan
            )];
        }
        let lines = match self.put_back_entry(ctx, &entry, Whose::Ours) {
            Ok(done) => {
                let mut lines = vec![format!("cap: {}, {why}", put_back_words(&entry, &done))];
                lines.extend(self.close(ctx, None));
                lines
            }
            Err(error) => {
                let detail = format!(
                    "the cap of {} MHz could not be put back in the power plan {} {why}: {error}",
                    entry.applied_mhz, entry.plan
                );
                self.note(ctx, incident(CpuCapIncidentKind::PutBackFailed, detail.clone()));
                vec![format!("cap: {detail}; it is put back when the service starts next")]
            }
        };
        let _ = self.publish(ctx);
        lines
    }
}

/// The classes the words of a write speak of: those with cores where there
/// are any, else those that are there.
fn settable_or_present(settable: &ClassPresence, present: &ClassPresence) -> ClassPresence {
    if settable.iter().any(|&class| class) {
        *settable
    } else {
        *present
    }
}

/// The classes the words of an entry's write speak of: those it writes to,
/// or those written at all.
fn wanted_present(wanted: &PlanCaps, entry: &CapEntry) -> ClassPresence {
    let written = entry.written();
    std::array::from_fn(|class| wanted.present[class] || written[class] != 0)
}

/// What `request` asks for each class, and which classes it names; the
/// holds are changed in `holds`. Refuses a class twice, a class without
/// cores, a class Windows has no setting for, and a value outside the range
/// or above what the class held before. Pure.
fn decide(
    request: &Request,
    cores: &ClassPresence,
    settable: &ClassPresence,
    now: &PlanCaps,
    before: &ClassCaps,
    prev_asked: ClassLimits,
    holds: &mut ClassLimits,
) -> Result<(ClassLimits, ClassPresence), CpuCapError> {
    let mut asked = prev_asked;
    let mut touched = [false; CPU_CAP_CLASSES];
    match request {
        Request::Every(mhz) => {
            if !settable.iter().any(|&class| class) {
                return Err(CpuCapError::NotAvailable(NO_GROUP.to_owned()));
            }
            // The lowest value from before among the groups bounds the one
            // number, as it did when one cap was written to every class.
            let lowest = (0..CPU_CAP_CLASSES).filter(|&class| settable[class]).map(|class| before[class]);
            let bounds: ClassCaps = {
                let mut bounds = [0; CPU_CAP_CLASSES];
                for (slot, value) in bounds.iter_mut().zip(lowest) {
                    *slot = value;
                }
                bounds
            };
            check_cpu_cap(*mhz, &bounds)?;
            for class in 0..CPU_CAP_CLASSES {
                asked[class] = settable[class].then_some(*mhz);
                touched[class] = settable[class];
            }
        }
        Request::Limits(named) | Request::Hold(named) => {
            let has: Vec<usize> = (0..CPU_CAP_CLASSES).filter(|&class| cores[class]).collect();
            let mut seen = Vec::new();
            for limit in named {
                if seen.contains(&limit.class) {
                    return Err(CpuCapRefusal::Repeated { class: limit.class }.into());
                }
                seen.push(limit.class);
                if limit.class >= CPU_CAP_CLASSES || !cores[limit.class] {
                    return Err(CpuCapRefusal::NoSuchGroup { class: limit.class, has: classes_words(&has) }.into());
                }
                if !now.present[limit.class] {
                    return Err(CpuCapError::NotAvailable(format!(
                        "Windows has no setting for efficiency class {} here, so its cores get no limit",
                        limit.class
                    )));
                }
                if let Some(mhz) = limit.mhz {
                    match request {
                        Request::Hold(_) => check_cpu_cap(mhz, &[0; CPU_CAP_CLASSES])?,
                        _ => check_class_limit(mhz, before[limit.class])?,
                    }
                }
                touched[limit.class] = true;
                match request {
                    Request::Hold(_) => holds[limit.class] = limit.mhz,
                    _ => asked[limit.class] = limit.mhz,
                }
            }
        }
    }
    Ok((asked, touched))
}

/// A put-back in the words of the log: the plan, what this app's cap was,
/// and the values before and after.
pub(super) fn put_back_words(entry: &CapEntry, done: &PutBack) -> String {
    let (plan, mhz) = (&entry.plan, entry.applied_mhz);
    match done {
        PutBack::Done { now, to } => format!(
            "the cap of {mhz} MHz was put back in the power plan {plan}: {} -> {}",
            caps_text(now),
            caps_text(to)
        ),
        PutBack::Nothing { now } => format!(
            "the cap of {mhz} MHz is no longer in the power plan {plan}, which holds {} on mains: \
             nothing was written over it, and the entry was closed",
            caps_text(now)
        ),
    }
}
