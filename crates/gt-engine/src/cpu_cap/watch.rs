//! The watch over an applied cap, and what a start of the process does
//! about an entry it finds ("The cap as a control set by hand", its bullets
//! "The watch" and "When it goes away").

use gt_core::cpu_cap::{
    check_class_limit, only_present, ClassCaps, ClassPresence, CpuCapIncidentKind, CpuCapRefusal,
    CpuLimit, PlanCaps, CPU_CAP_CLASSES, NO_CLASS_ZERO,
};

use super::apply::{incident, put_back_words, with_cores, PutBack, Request, Whose};
use super::{caps_text, changes, put_back_entry_target, written_text, CapEntry, CpuCap, Ctx, PowerPlan};
use crate::tuning::store::Phase;
use crate::tuning::unix_now;

/// Whom the log names for limits applied again at a start of the service.
pub const STORED_ACCOUNT: &str = "the stored CPU limits";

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
        // Only the classes this app wrote, and that are there, are compared:
        // an absent class, or one this app leaves as it is, is never taken
        // for a change by somebody else.
        match power.mains_caps(&active) {
            Ok(now) => {
                let mut lines = self.plan_read_again();
                let written = entry.written();
                let changed = (0..CPU_CAP_CLASSES)
                    .any(|class| now.present[class] && written[class] != 0 && now.mhz[class] != written[class]);
                if changed {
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
        let plan = &entry.plan;
        let to = put_back_entry_target(&now, entry);
        let tail = if to == now {
            String::new()
        } else {
            match power.write_mains_caps(plan, &changes(&now, &to)).and_then(|()| power.mains_caps(plan)) {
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
        let wrote = written_text(&entry.written(), &now.present);
        let detail = format!(
            "the power plan holds {} on mains where this app wrote {wrote}: somebody else \
             changed it; nothing was put back over their value{tail}",
            caps_text(&now)
        );
        let mut lines = vec![format!(
            "cap: dropped in the power plan {plan}: {detail}; it is not applied again by itself"
        )];
        lines.extend(self.close(ctx, Some(incident(CpuCapIncidentKind::Dropped, detail))));
        // Nothing of this app's is in the plan any more: every hold ends,
        // and the caller learns which ([`CpuCap::take_ended_holds`]).
        self.end_holds();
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
        let put_back = match self.put_back_entry(ctx, entry, Whose::Ours) {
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
            self.end_holds();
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
        // Each class this app wrote is judged by itself: none may raise what
        // the new plan holds for it.
        let written = only_present(&entry.written(), &caps.present);
        let raises = (0..CPU_CAP_CLASSES).filter(|&class| written[class] != 0).find_map(|class| {
            match check_class_limit(written[class], caps.mhz[class]) {
                Err(CpuCapRefusal::WouldRaise { existing, .. }) => Some(existing),
                _ => None,
            }
        });
        if let Some(existing) = raises {
            let detail = format!(
                "the active power plan became {active}, which already holds a lower cap of \
                 {existing} MHz on mains: it is left as it is, and this app's cap of {mhz} MHz, \
                 put back in {left}, ends there"
            );
            ends(&mut lines, detail);
            return lines;
        }
        if written.iter().all(|&value| value == 0) {
            ends(&mut lines, format!(
                "the active power plan became {active}, where no class of this app's is there: this \
                 app's cap of {mhz} MHz was put back in {left} and ends there"
            ));
            return lines;
        }
        let next = CapEntry {
            plan: active.to_owned(),
            before_mhz: caps.mhz,
            applied_mhz: written.iter().copied().max().unwrap_or(mhz),
            asked_mhz: Some(entry.asked()),
            written_mhz: Some(written),
            phase: Phase::Pending,
            applied_at_unix_s: unix_now(),
            boot_session: ctx.boot_session,
            who: entry.who.clone(),
            process: crate::ceiling::process_token(),
            earlier_mhz: Vec::new(),
        };
        let write: ClassPresence = std::array::from_fn(|class| written[class] != 0);
        let after: ClassCaps =
            std::array::from_fn(|class| if write[class] { written[class] } else { caps.mhz[class] });
        match self.write_entry(ctx, next, PlanCaps::new(written, write), None) {
            Ok(unsaved) => {
                lines.push(format!(
                    "cap: {} applied in the active power plan {active}, as for {}: {} -> \
                     {}; what a put-back writes: {}",
                    written_text(&written, &caps.present),
                    entry.who,
                    caps_text(&caps),
                    caps_text(&PlanCaps::new(after, caps.present)),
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
    ///
    /// Then, with `reapply` and no entry left, the user's stored limits are
    /// applied again ([`CpuCap::reapply`]), **which writes the power plan**.
    /// An unusable limits' file is set aside and said first.
    pub(crate) fn at_start(&self, ctx: &Ctx<'_>, reapply: bool) -> Vec<String> {
        let _op = self.begin();
        if ctx.safe_mode || ctx.plan.is_none() {
            return Vec::new();
        }
        let mut lines = self.limits_file_at_start(ctx);
        lines.extend(self.at_start_locked(ctx));
        if reapply && self.file().is_ok_and(|file| file.entry.is_none()) {
            lines.extend(self.reapply(ctx));
        }
        lines
    }

    /// What reading the limits' file found wrong, said once; an unusable
    /// file is moved aside.
    fn limits_file_at_start(&self, ctx: &Ctx<'_>) -> Vec<String> {
        let Some(loaded) = self.mem().limits_loaded.take() else { return Vec::new() };
        let why = loaded.failure.unwrap_or_default();
        if !loaded.unusable {
            return vec![format!("cap: the stored CPU limits cannot be read, so none are applied: {why}")];
        }
        let moved = match ctx.home.store {
            Some((dir, trust)) => match super::limits::set_aside(dir, trust) {
                Ok(()) => format!("it was moved to {}", super::LIMITS_CORRUPT_FILE),
                Err(error) => format!("it could not be moved aside ({error})"),
            },
            None => "it was left where it is".to_owned(),
        };
        vec![format!("cap: the stored CPU limits cannot be used, so none are applied: {why}; {moved}")]
    }

    /// Applies the user's stored limits again, at a start of the service.
    /// **Writes the power plan.** A limit that cannot be applied (its class
    /// has no cores or no setting now, or the plan holds a lower value)
    /// stays stored and is an incident; the others are applied.
    fn reapply(&self, ctx: &Ctx<'_>) -> Vec<String> {
        let stored = self.limits();
        if stored.iter().all(Option::is_none) {
            return Vec::new();
        }
        let Some(power) = ctx.plan else { return Vec::new() };
        let mut lines = Vec::new();
        let now = power.active_plan().and_then(|active| power.mains_caps(&active));
        let cores = with_cores(power);
        let (now, cores) = match (now, cores) {
            (Ok(now), Ok(cores)) => (now, cores),
            (Err(why), _) | (_, Err(why)) => {
                let detail = format!("the stored CPU limits could not be applied at start: {why}; they stay stored");
                self.note(ctx, incident(CpuCapIncidentKind::ApplyFailed, detail.clone()));
                let _ = self.publish(ctx);
                return vec![format!("cap: {detail}")];
            }
        };
        let mut apply = Vec::new();
        let mut not = Vec::new();
        for (class, mhz) in stored.iter().enumerate().filter_map(|(class, mhz)| mhz.map(|mhz| (class, mhz))) {
            if !cores[class] {
                not.push(format!("class {class} has no cores now"));
            } else if !now.present[class] {
                not.push(format!("Windows has no setting for class {class} here"));
            } else if let Err(refusal) = check_class_limit(mhz, now.mhz[class]) {
                not.push(format!("class {class}: {refusal}"));
            } else {
                apply.push(CpuLimit { class, mhz: Some(mhz) });
            }
        }
        if !apply.is_empty() {
            match self.set_locked(ctx, Request::Limits(apply), STORED_ACCOUNT, None, &mut lines) {
                Ok(change) => {
                    lines = change.lines;
                    lines.push("cap: the stored CPU limits were applied again at start".to_owned());
                }
                Err(error) => {
                    let detail = format!("the stored CPU limits could not be applied at start: {error}; they stay stored");
                    // A failed write has its own incident already.
                    if !matches!(error, super::CpuCapError::Windows(_) | super::CpuCapError::ReadbackMismatch(_)) {
                        self.note(ctx, incident(CpuCapIncidentKind::ApplyFailed, detail.clone()));
                    }
                    lines.push(format!("cap: {detail}"));
                }
            }
        }
        if !not.is_empty() {
            let detail = format!("a stored CPU limit could not be applied at start ({}); it stays stored", not.join("; "));
            self.note(ctx, incident(CpuCapIncidentKind::ApplyFailed, detail.clone()));
            lines.push(format!("cap: {detail}"));
        }
        let _ = self.publish(ctx);
        lines
    }

    /// [`CpuCap::at_start`]'s look at the entry, with the operation held.
    fn at_start_locked(&self, ctx: &Ctx<'_>) -> Vec<String> {
        if ctx.safe_mode || ctx.plan.is_none() {
            return Vec::new();
        }
        self.settle_locked(ctx, Occasion::Start).lines
    }

    /// What is done with an entry another process left, at a start of the
    /// service and at `service uninstall` (`occasion`): the one
    /// implementation of both. The entry is put back where the plan still
    /// holds what this app wrote (**which writes the power plan**) and
    /// closed either way, with the incident `put_back_at_start`; when the
    /// put-back fails it stays, with the incident `put_back_failed`, for
    /// the next start. An entry of this process is taken over as it is.
    /// With the operation held. The lines carry the log's `cap: `. On the
    /// uninstall path a line says nothing of what happens next: whether a
    /// service is left to try again is the caller's to say.
    pub(super) fn settle_locked(&self, ctx: &Ctx<'_>, occasion: Occasion) -> Settled {
        let when = occasion.words();
        let entry = match self.file() {
            Ok(file) => file.entry,
            Err(why) => {
                let then = match occasion {
                    Occasion::Start => "; it is read again at every look",
                    Occasion::Uninstall => "",
                };
                return Settled::failed(
                    format!(
                        "cap: the cap's journal cannot be used, so the cap can be neither set nor \
                         put back until it can be read: {why}{then}"
                    ),
                    SettleFailure::Unreadable { why },
                );
            }
        };
        let Some(entry) = entry else { return Settled { lines: Vec::new(), failure: None } };
        if entry.is_this_process() {
            let how = if entry.phase == Phase::Applied { "applied" } else { "not put back" };
            return Settled {
                lines: vec![format!(
                    "cap: the cap of {} MHz in the power plan {}, {how} in this run of the service \
                     for {}, is taken over by this engine as it is",
                    entry.applied_mhz, entry.plan, entry.who
                )],
                failure: None,
            };
        }
        let settled = match self.put_back_entry(ctx, &entry, Whose::Ours) {
            Ok(done) => {
                let detail = match &done {
                    PutBack::Done { .. } => format!(
                        "a run of the service left a cap behind (written for {}), and it was put \
                         back {when}: {}",
                        entry.who,
                        put_back_words(&entry, &done)
                    ),
                    PutBack::Nothing { .. } => format!(
                        "a run of the service left the entry of a cap behind (written for {}), \
                         and {when} {}",
                        entry.who,
                        put_back_words(&entry, &done)
                    ),
                };
                let mut lines = vec![format!("cap: {detail}")];
                let found = incident(CpuCapIncidentKind::PutBackAtStart, detail);
                // A journal that cannot be rewritten afterwards is said, and
                // the settling is still complete: the plan was read back
                // without this app's cap. The entry left in the file is
                // found again by the next start or uninstall, which finds
                // nothing of this app's in the plan and closes it.
                lines.extend(self.close(ctx, Some(found)));
                Settled { lines, failure: None }
            }
            Err(why) => {
                let detail = format!(
                    "a run of the service left a cap of {} MHz behind in the power plan {}, and it \
                     could not be put back {when}: {why}",
                    entry.applied_mhz, entry.plan
                );
                self.note(ctx, incident(CpuCapIncidentKind::PutBackFailed, detail.clone()));
                let then = match occasion {
                    Occasion::Start => "; it is tried again at the next start",
                    Occasion::Uninstall => "",
                };
                Settled::failed(
                    format!("cap: {detail}{then}"),
                    SettleFailure::NotPutBack { plan: entry.plan.clone() },
                )
            }
        };
        let _ = self.publish(ctx);
        settled
    }
}

/// When an entry another process left is settled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Occasion {
    /// At a start of the service, on every engine taken into use.
    Start,
    /// By `service uninstall`, once the service has stopped.
    Uninstall,
}

impl Occasion {
    /// The words of the log for when it was done.
    fn words(self) -> &'static str {
        match self {
            Self::Start => "at start",
            Self::Uninstall => "by uninstall",
        }
    }
}

/// What settling an entry another process left came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settled {
    /// The lines for the log, each beginning with `cap: `; empty when there
    /// was no journal or no entry.
    pub lines: Vec<String>,
    /// Why it did not finish; `None` when nothing of this app's is known to
    /// be left in the power plan.
    pub failure: Option<SettleFailure>,
}

impl Settled {
    fn failed(line: String, failure: SettleFailure) -> Self {
        Self { lines: vec![line], failure: Some(failure) }
    }

    /// Whether it finished: no cap of this app's is known to be left.
    pub fn complete(&self) -> bool {
        self.failure.is_none()
    }
}

/// Why settling did not finish. In each case a cap of this app's may still
/// be in the power plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettleFailure {
    /// Windows did not let a value be put back in the plan `plan`; the
    /// entry is kept.
    NotPutBack {
        /// The plan's id, as Windows writes it.
        plan: String,
    },
    /// The journal file could not be used (not valid, or it failed the file
    /// check), and was set aside as `aside` in the data folder. What it
    /// said is not known.
    SetAside {
        /// The name it was given, in the data folder.
        aside: String,
        /// Why it could not be used.
        why: String,
    },
    /// The journal could not be read and was left as it is: the data folder
    /// fails its check, the file could not be opened, or setting it aside
    /// failed. `why` names the cause.
    Unreadable {
        /// The cause.
        why: String,
    },
}
