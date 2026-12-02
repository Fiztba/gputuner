//! Setting the cap, clearing it, and every put-back: the journal first, the
//! write, the read-back, and putting back what was there before.

use gt_core::cpu_cap::{
    check_cpu_cap, ClassPresence, CpuCapIncident, CpuCapIncidentKind, PlanCaps, NO_CLASS_ZERO,
};

use super::state::{read_plan, unavailable, CAP_SAFE_MODE, NO_POWER_PLAN};
use super::{
    before_caps, caps_text, put_back_target, CapEntry, CpuCap, CpuCapChange, CpuCapError, Ctx,
    PowerPlan,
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

/// An incident of `kind`, now.
pub(super) fn incident(kind: CpuCapIncidentKind, detail: String) -> CpuCapIncident {
    CpuCapIncident { at_unix_s: unix_now(), kind, detail }
}

/// The plan of `ctx`, or why the cap cannot be reached.
fn power<'a>(ctx: &Ctx<'a>) -> Result<&'a dyn PowerPlan, CpuCapError> {
    ctx.plan.ok_or_else(|| CpuCapError::NotAvailable(NO_POWER_PLAN.to_owned()))
}

impl CpuCap {
    /// Puts back what `entry` recorded from before, in its plan, where the
    /// plan still holds one of the values this app wrote (`ours`), or in
    /// every class with `None` (a write of this app's that has just failed:
    /// whatever a class reads, it is what that write left), and reads it
    /// back. **Writes the power plan** when anything is to change. `Err` is
    /// a sentence that says what the plan holds.
    pub(super) fn put_back_entry(
        &self,
        ctx: &Ctx<'_>,
        entry: &CapEntry,
        ours: Option<&[u32]>,
    ) -> Result<PutBack, String> {
        let power = ctx.plan.ok_or_else(|| NO_POWER_PLAN.to_owned())?;
        let plan = &entry.plan;
        let now = power.mains_caps(plan).map_err(|why| {
            format!("the power plan {plan}'s maximum processor frequency cannot be read: {why}")
        })?;
        // A class that is absent is never written and never expected back,
        // whatever the entry holds for it.
        let to = match ours {
            Some(ours) => put_back_target(&now, ours, &entry.before_mhz),
            None => before_caps(entry, now.present),
        };
        if to == now {
            return Ok(PutBack::Nothing { now });
        }
        if let Err(why) = power.write_mains_caps(plan, &to) {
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

    /// Writes `entry` to the journal first (flushed), then its cap to every
    /// class of its plan that is in `present`, and reads it back. **Writes
    /// the power plan.** On
    /// success the entry is marked applied. A write that Windows refused or
    /// that does not read back is put back in every class (what was there
    /// before this app's first change), the entry closed and the incident
    /// `apply_failed` recorded;
    /// when the put-back fails too, the entry stays for the next start and
    /// the incident is `put_back_failed`. `Ok` holds a line for the log when
    /// the journal could not be marked applied. `on_failure`, when given, is
    /// called after a write that failed and before anything is put back.
    pub(super) fn write_entry(
        &self,
        ctx: &Ctx<'_>,
        entry: CapEntry,
        present: ClassPresence,
        on_failure: Option<&dyn Fn()>,
    ) -> Result<Option<String>, CpuCapError> {
        let power = power(ctx)?;
        if !present[0] {
            return Err(CpuCapError::NotAvailable(NO_CLASS_ZERO.to_owned()));
        }
        let mut next = self.file().map_err(CpuCapError::NotAvailable)?;
        next.entry = Some(entry.clone());
        self.commit(ctx, next.clone())?;
        let (plan, mhz) = (&entry.plan, entry.applied_mhz);
        let wanted = PlanCaps::every(mhz, present);
        let written = power.write_mains_caps(plan, &wanted);
        let back = power.mains_caps(plan);
        let cause = match (&written, &back) {
            (Ok(()), Ok(back)) if *back == wanted => {
                if let Some(held) = next.entry.as_mut() {
                    held.phase = Phase::Applied;
                    // Every class reads the new cap: no earlier one is left.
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
                "Windows refused the write of a cap of {mhz} MHz in the power plan {plan}: {why}"
            )),
            (Ok(()), Ok(back)) => CpuCapError::ReadbackMismatch(format!(
                "a cap of {mhz} MHz written to the power plan {plan} reads back as {}",
                caps_text(back)
            )),
            (Ok(()), Err(why)) => CpuCapError::ReadbackMismatch(format!(
                "a cap of {mhz} MHz written to the power plan {plan} cannot be read back: {why}"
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
        match self.put_back_entry(ctx, entry, None) {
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

    /// Sets a cap of `mhz` on every class of the active plan that this
    /// Windows has the setting for, for the client
    /// `who`. **Writes the power plan.** See the module documentation. A
    /// request that fails after it changed something on the way (it put
    /// back a cap a run left, or the watch it ran first moved or dropped
    /// the cap) keeps the lines about that for the next look of the watch.
    pub(crate) fn set(
        &self,
        ctx: &Ctx<'_>,
        mhz: u32,
        who: &str,
    ) -> Result<CpuCapChange, CpuCapError> {
        self.set_guarded(ctx, mhz, who, None)
    }

    /// [`CpuCap::set`], calling `on_failure` (when given) as soon as the
    /// write of the cap has failed, before what was there before is put
    /// back: a calibration stops its load there, so that a failed write
    /// never leaves its load running with no cap. **Writes the power plan.**
    pub(crate) fn set_guarded(
        &self,
        ctx: &Ctx<'_>,
        mhz: u32,
        who: &str,
        on_failure: Option<&dyn Fn()>,
    ) -> Result<CpuCapChange, CpuCapError> {
        let _op = self.begin();
        let mut lines = Vec::new();
        let outcome = self.set_locked(ctx, mhz, who, on_failure, &mut lines);
        if outcome.is_err() {
            self.keep_unlogged(lines);
        }
        outcome
    }

    /// [`CpuCap::set`], with the operation held; `lines` gathers the lines
    /// for the log.
    fn set_locked(
        &self,
        ctx: &Ctx<'_>,
        mhz: u32,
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
        let in_force = |entry: &CapEntry| entry.phase == Phase::Applied && entry.plan == active;
        let held = self.entry().filter(in_force);
        let before = held.as_ref().map_or(now, |entry| before_caps(entry, now.present));
        check_cpu_cap(mhz, &before.mhz)?;
        // The cap this one replaces stays this app's until the new one has
        // read back whole: a write that fails part way, with a put-back that
        // fails too, leaves it in some classes, and every put-back, at the
        // next start too, must take those back as well.
        let earlier_mhz = held.as_ref().map_or_else(Vec::new, |entry| {
            entry.ours().into_iter().filter(|&earlier| earlier != mhz).collect()
        });
        let entry = CapEntry {
            plan: active.clone(),
            before_mhz: before.mhz,
            applied_mhz: mhz,
            phase: Phase::Pending,
            applied_at_unix_s: unix_now(),
            boot_session: ctx.boot_session,
            who: who.to_owned(),
            process: crate::ceiling::process_token(),
            earlier_mhz,
        };
        let outcome = self.write_entry(ctx, entry, now.present, on_failure);
        let state = self.publish(ctx);
        let unsaved = outcome?;
        lines.push(format!(
            "cap: {mhz} MHz written to every class of the power plan {active} on mains, for {who}: \
             {} -> {}; what a put-back writes: {}",
            caps_text(&now),
            caps_text(&PlanCaps::every(mhz, now.present)),
            caps_text(&before)
        ));
        lines.extend(unsaved);
        Ok(CpuCapChange { state, lines: std::mem::take(lines) })
    }

    /// Puts back an entry a run left, or one whose put-back failed, before
    /// a new cap is set. `Err` when it cannot be: nothing new is written.
    fn settle_stale(&self, ctx: &Ctx<'_>, entry: &CapEntry) -> Result<String, CpuCapError> {
        match self.put_back_entry(ctx, entry, Some(&entry.ours())) {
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
    /// the entry, for the client `who`. **Writes the power plan** where it
    /// still holds this app's cap. With nothing applied it changes nothing
    /// and answers the state.
    pub(crate) fn clear(&self, ctx: &Ctx<'_>, who: &str) -> Result<CpuCapChange, CpuCapError> {
        let _op = self.begin();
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
        let outcome = self.put_back_entry(ctx, &entry, Some(&entry.ours()));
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

    /// Puts the cap back for a stop of the service or a shutdown of Windows
    /// (`why` says which, for the log). **Writes the power plan** where it
    /// still holds this app's cap. Returns the lines for the log.
    pub(crate) fn put_back_for_stop(&self, ctx: &Ctx<'_>, why: &str) -> Vec<String> {
        let _op = self.begin();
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
        let lines = match self.put_back_entry(ctx, &entry, Some(&entry.ours())) {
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
