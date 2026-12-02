//! The watch over an applied cap, and what a start of the process does
//! about an entry it finds ("The cap as a control set by hand", its bullets
//! "The watch" and "When it goes away").

use gt_core::cpu_cap::{check_cpu_cap, CpuCapIncidentKind, CpuCapRefusal, PlanCaps, NO_CLASS_ZERO};

use super::apply::{incident, put_back_words, PutBack};
use super::{caps_text, put_back_target, CapEntry, CpuCap, Ctx, PowerPlan};
use crate::tuning::store::Phase;
use crate::tuning::unix_now;

impl CpuCap {
    /// One look at an applied cap, for the service's ticks. While an apply,
    /// a clear or a stop is in progress it looks again at the next tick
    /// instead of waiting. Returns the lines for the log; with nothing
    /// applied it costs one look at memory and reads nothing.
    pub(crate) fn watch(&self, ctx: &Ctx<'_>) -> Vec<String> {
        let Some(_op) = self.try_begin() else { return Vec::new() };
        let mut lines = self.take_unlogged();
        lines.extend(self.read_again(ctx));
        lines.extend(self.watch_locked(ctx));
        lines
    }

    /// Reads the journal again when the read at the start of the process
    /// failed (the file was held by another program at that moment, or
    /// the folder did not pass its check then). Until 2026-12-02 one
    /// failed read left the cap unusable for the whole run, and a cap a
    /// crashed run had left in the power plan stayed there. Once it can
    /// be read, what a start does with the entry it finds is done, late
    /// ([`CpuCap::at_start`]), **which may write the power plan**. With
    /// the operation held. Costs one look at memory when the journal is
    /// known.
    fn read_again(&self, ctx: &Ctx<'_>) -> Vec<String> {
        if self.mem().file.is_ok() || ctx.safe_mode || ctx.plan.is_none() {
            return Vec::new();
        }
        let Some((dir, trust)) = ctx.home.store else { return Vec::new() };
        let Ok(file) = super::journal::load(dir, trust) else { return Vec::new() };
        self.mem().file = Ok(file);
        let mut lines = vec!["cap: the cap's journal, which could not be read when the service \
                              started, is read now; what a start does about it is done now"
            .to_owned()];
        lines.extend(self.at_start_locked(ctx));
        lines
    }

    /// [`CpuCap::watch`], with the operation already held.
    ///
    /// - The active plan is another one than the entry's: the cap is put
    ///   back in the plan that was left and applied in the one that is
    ///   active, journal first; when that plan already holds a lower cap it
    ///   is left as it is and the apply ends there (`plan_changed`).
    /// - The active plan's value is no longer this app's: somebody else
    ///   changed it. The apply is dropped and not repeated; nothing is
    ///   written over their value (`dropped`).
    ///
    /// A plan that cannot be read decides nothing; the log says so once for
    /// each cause, and once when it can be read again (until 2026-12-02
    /// the watch was silent, and a cap nobody was watching looked
    /// watched). Only an applied entry of this process is watched; in Safe
    /// Mode nothing is.
    pub(super) fn watch_locked(&self, ctx: &Ctx<'_>) -> Vec<String> {
        let Some(power) = ctx.plan.filter(|_| !ctx.safe_mode) else { return Vec::new() };
        let watched = |entry: &CapEntry| entry.phase == Phase::Applied && entry.is_this_process();
        let Some(entry) = self.entry().filter(watched) else { return Vec::new() };
        let active = match power.active_plan() {
            Ok(active) => active,
            Err(why) => {
                return self.plan_unread(&entry, format!("the active power plan cannot be read ({why})"))
            }
        };
        if active != entry.plan {
            let mut lines = self.plan_read_again();
            lines.extend(self.plan_changed(ctx, power, &entry, &active));
            return lines;
        }
        // Only the classes that are there are compared: an absent class is
        // never taken for a change by somebody else.
        match power.mains_caps(&active) {
            Ok(now) => {
                let mut lines = self.plan_read_again();
                if now != PlanCaps::every(entry.applied_mhz, now.present) {
                    lines.extend(self.dropped(ctx, power, &entry, now));
                }
                lines
            }
            Err(why) => self.plan_unread(
                &entry,
                format!(
                    "the maximum processor frequency of the power plan {active} cannot be read \
                     ({why})"
                ),
            ),
        }
    }

    /// The watch could not read the plan, because of `why`: nothing is
    /// decided. The line for the log, when this cause was not said yet.
    fn plan_unread(&self, entry: &CapEntry, why: String) -> Vec<String> {
        let mut mem = self.mem();
        if mem.watch_unread.as_deref() == Some(why.as_str()) {
            return Vec::new();
        }
        let line = format!(
            "cap: {why}, so the watch over the cap of {} MHz in the power plan {} decides \
             nothing: a change of the plan or of the cap by somebody else is not seen until \
             it can be read; it is read again at every look",
            entry.applied_mhz, entry.plan
        );
        mem.watch_unread = Some(why);
        vec![line]
    }

    /// The watch read the plan: the line for the log, when it had said
    /// that it could not.
    fn plan_read_again(&self) -> Vec<String> {
        match self.mem().watch_unread.take() {
            Some(_) => vec!["cap: the power plan can be read again, and the watch over the cap \
                             goes on"
                .to_owned()],
            None => Vec::new(),
        }
    }

    /// The value in the active plan is no longer this app's. The classes
    /// that still hold this app's cap are put back, so that it is not left
    /// behind with nobody watching; nothing is written over another's
    /// value, and the entry is closed with the incident `dropped`.
    fn dropped(
        &self,
        ctx: &Ctx<'_>,
        power: &dyn PowerPlan,
        entry: &CapEntry,
        now: PlanCaps,
    ) -> Vec<String> {
        let (plan, mhz) = (&entry.plan, entry.applied_mhz);
        let to = put_back_target(&now, &entry.ours(), &entry.before_mhz);
        let tail = if to == now {
            String::new()
        } else {
            match power.write_mains_caps(plan, &to).and_then(|()| power.mains_caps(plan)) {
                Ok(back) if back == to => format!(
                    "; the classes that still held this app's cap were put back, and the plan \
                     holds {}",
                    caps_text(&back)
                ),
                Ok(back) => format!(
                    "; the classes that still held this app's cap were put back and read back \
                     as {}",
                    caps_text(&back)
                ),
                Err(why) => format!(
                    "; the classes that still held this app's cap could not be put back: {why}"
                ),
            }
        };
        let detail = format!(
            "the power plan holds {} on mains where this app wrote {mhz} MHz: somebody else \
             changed it; nothing was put back over their value{tail}",
            caps_text(&now)
        );
        let mut lines = vec![format!(
            "cap: dropped in the power plan {plan}: {detail}; it is not applied again by itself"
        )];
        lines.extend(self.close(ctx, Some(incident(CpuCapIncidentKind::Dropped, detail))));
        let _ = self.publish(ctx);
        lines
    }

    /// The active plan became `active`. The cap is put back in the plan
    /// that was left and, unless `active` already holds a lower cap, applied
    /// there, journal first.
    fn plan_changed(
        &self,
        ctx: &Ctx<'_>,
        power: &dyn PowerPlan,
        entry: &CapEntry,
        active: &str,
    ) -> Vec<String> {
        let (left, mhz) = (&entry.plan, entry.applied_mhz);
        let put_back = match self.put_back_entry(ctx, entry, Some(&entry.ours())) {
            Ok(done) => done,
            Err(why) => {
                let detail = format!(
                    "the active power plan became {active}, and this app's cap of {mhz} MHz could \
                     not be put back in the plan that was left, {left}: {why}"
                );
                // Said once, not at every tick: the entry stays, and the
                // next look tries again.
                let said = self.incident().is_some_and(|known| known.detail == detail);
                if said {
                    return Vec::new();
                }
                self.note(ctx, incident(CpuCapIncidentKind::PutBackFailed, detail.clone()));
                let _ = self.publish(ctx);
                return vec![format!("cap: {detail}; it is tried again at the next look")];
            }
        };
        let mut lines = vec![format!("cap: the active power plan became {active}: {}", {
            put_back_words(entry, &put_back)
        })];
        let ends = |lines: &mut Vec<String>, detail: String| {
            lines.push(format!("cap: {detail}"));
            lines.extend(self.close(ctx, Some(incident(CpuCapIncidentKind::PlanChanged, detail))));
            let _ = self.publish(ctx);
        };
        let caps = match power.mains_caps(active) {
            Ok(caps) => caps,
            Err(why) => {
                let detail = format!(
                    "the active power plan became {active}, whose maximum processor frequency \
                     cannot be read ({why}): this app's cap of {mhz} MHz was put back in {left} \
                     and ends there"
                );
                ends(&mut lines, detail);
                return lines;
            }
        };
        if !caps.present[0] {
            let detail = format!(
                "the active power plan became {active}, where {NO_CLASS_ZERO}: this app's cap of \
                 {mhz} MHz was put back in {left} and ends there"
            );
            ends(&mut lines, detail);
            return lines;
        }
        if let Err(CpuCapRefusal::WouldRaise { existing, .. }) = check_cpu_cap(mhz, &caps.mhz) {
            let detail = format!(
                "the active power plan became {active}, which already holds a lower cap of \
                 {existing} MHz on mains: it is left as it is, and this app's cap of {mhz} MHz, \
                 put back in {left}, ends there"
            );
            ends(&mut lines, detail);
            return lines;
        }
        let next = CapEntry {
            plan: active.to_owned(),
            before_mhz: caps.mhz,
            applied_mhz: mhz,
            phase: Phase::Pending,
            applied_at_unix_s: unix_now(),
            boot_session: ctx.boot_session,
            who: entry.who.clone(),
            process: crate::ceiling::process_token(),
            earlier_mhz: Vec::new(),
        };
        match self.write_entry(ctx, next, caps.present, None) {
            Ok(unsaved) => {
                lines.push(format!(
                    "cap: {mhz} MHz applied in the active power plan {active}, as for {}: {} -> \
                     {}; what a put-back writes: {}",
                    entry.who,
                    caps_text(&caps),
                    caps_text(&PlanCaps::every(mhz, caps.present)),
                    caps_text(&caps)
                ));
                lines.extend(unsaved);
            }
            Err(error) => lines.push(format!(
                "cap: the cap of {mhz} MHz was not applied in the active power plan {active}: \
                 {error}"
            )),
        }
        let _ = self.publish(ctx);
        lines
    }

    /// What a start of the process does with the entry it finds, on every
    /// engine taken into use. An entry another process left (a run that
    /// ended without putting the cap back) is put back where the plan still
    /// holds what this app wrote, **which writes the power plan**, and
    /// closed either way, with the incident `put_back_at_start`; when the
    /// put-back fails it stays, with the incident `put_back_failed`, for
    /// the next start. An entry of this process (an engine that replaces
    /// another) is taken over as it is. Returns the lines for the log.
    pub(crate) fn at_start(&self, ctx: &Ctx<'_>) -> Vec<String> {
        let _op = self.begin();
        self.at_start_locked(ctx)
    }

    /// [`CpuCap::at_start`], with the operation already held.
    fn at_start_locked(&self, ctx: &Ctx<'_>) -> Vec<String> {
        if ctx.safe_mode || ctx.plan.is_none() {
            return Vec::new();
        }
        let entry = match self.file() {
            Ok(file) => file.entry,
            Err(why) => {
                return vec![format!(
                    "cap: the cap's journal cannot be used, so the cap can be neither set nor put \
                     back until it can be read: {why}; it is read again at every look"
                )]
            }
        };
        let Some(entry) = entry else { return Vec::new() };
        if entry.is_this_process() {
            let how = if entry.phase == Phase::Applied { "applied" } else { "not put back" };
            return vec![format!(
                "cap: the cap of {} MHz in the power plan {}, {how} in this run of the service for \
                 {}, is taken over by this engine as it is",
                entry.applied_mhz, entry.plan, entry.who
            )];
        }
        let lines = match self.put_back_entry(ctx, &entry, Some(&entry.ours())) {
            Ok(done) => {
                let detail = match &done {
                    PutBack::Done { .. } => format!(
                        "a run of the service left a cap behind (written for {}), and it was put \
                         back at start: {}",
                        entry.who,
                        put_back_words(&entry, &done)
                    ),
                    PutBack::Nothing { .. } => format!(
                        "a run of the service left the entry of a cap behind (written for {}), \
                         and at start {}",
                        entry.who,
                        put_back_words(&entry, &done)
                    ),
                };
                let mut lines = vec![format!("cap: {detail}")];
                let found = incident(CpuCapIncidentKind::PutBackAtStart, detail);
                lines.extend(self.close(ctx, Some(found)));
                lines
            }
            Err(why) => {
                let detail = format!(
                    "a run of the service left a cap of {} MHz behind in the power plan {}, and it \
                     could not be put back at start: {why}",
                    entry.applied_mhz, entry.plan
                );
                self.note(ctx, incident(CpuCapIncidentKind::PutBackFailed, detail.clone()));
                vec![format!("cap: {detail}; it is tried again at the next start")]
            }
        };
        let _ = self.publish(ctx);
        lines
    }
}
