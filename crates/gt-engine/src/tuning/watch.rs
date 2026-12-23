//! Watching what is applied.
//!
//! The values these controls change live in the driver and are lost when
//! the driver restarts. [`Tuning::check_applied`] reads them back and never
//! applies anything again by itself: values that are gone are marked
//! dropped, and a profile that was on trial with them has failed. What was
//! applied with them and is still in place never goes unwatched: from a kept
//! profile it stays applied, otherwise it is put back. Besides that it
//! writes nothing, with these exceptions:
//!
//! - a raised entry (one that holds a value above its control's factory
//!   maximum) that is found changed is set aside by the safeguard, which
//!   puts back what is still applied ([`super::safeguard`]);
//! - a fan setting of this app's that would be left holding a speed nobody
//!   watches is handed to the driver: when no fan loop runs it, and when a
//!   hand-back failed before ([`super::fan_loop`]);
//! - a kept fan setting found gone after the machine woke or an adapter
//!   restarted is applied again, once (the owner's decision of 2026-12-08,
//!   brief P61-B);
//! - a power limit the driver let go of because the machine was unplugged
//!   or plugged in, or runs on battery, is written again
//!   ([`super::sharing`]).

use gt_core::{
    Commanded, ControlId, ControlReading, GpuId, IncidentKind, Partial, Profile, ProfileEvent,
    ProfileState, TuningState, TuningValues,
};

use super::apply::Request;
use super::recover::{describe, plain, stays_after};
use super::revert::settled_out;
use super::safeguard::{Aside, Done};
use super::sharing::limit_let_go;
use super::store::{Journal, JournalEntry, Phase};
use super::write::{check_with, current_of, handed_back, named, put_back, Check, PutBack};
use super::{no_map, no_raised, unix_now, ApplyLevel, Home, Target, Tuning};

/// Why a profile is `failed` after its values were found gone while it was
/// on trial.
pub const DROPPED_ON_TRIAL: &str = "the values were dropped while this profile was on trial: the \
    driver was reset or another program changed them";

/// Why a fan setting of this app's is let go of when no loop runs it.
const NO_LOOP: &str = "nothing in this run of the service watches it";

/// What a look found of an apply: every control that reads something else,
/// each with its sentence.
#[derive(Debug, Default)]
pub(super) struct Gone {
    /// The controls that read something else, each with `fan control reads
    /// automatic where fixed 60 % was applied`.
    changed: Vec<(ControlId, String)>,
}

impl Gone {
    /// Whether nothing was found changed.
    pub(super) fn is_empty(&self) -> bool {
        self.changed.is_empty()
    }

    /// Whether `id` is what changed, and nothing else.
    pub(super) fn only(&self, id: ControlId) -> bool {
        matches!(self.changed.as_slice(), [(one, _)] if *one == id)
    }

    /// The controls that changed.
    fn lost(&self) -> Vec<ControlId> {
        self.changed.iter().map(|(id, _)| *id).collect()
    }

    /// What changed as the object of a verb.
    fn it(&self) -> &'static str {
        if self.changed.len() == 1 { "it" } else { "them" }
    }

    /// The sentence for the incident, about what changed.
    fn sentence(&self) -> String {
        said(self.changed.iter().map(|(_, text)| text.as_str()).collect())
    }
}

/// The sentence for the incident about `changed`, each a control with both
/// its values.
fn said(changed: Vec<&str>) -> String {
    let it = if changed.len() == 1 { "it" } else { "them" };
    format!("{}: the driver was reset or another program changed {it}", changed.join(", "))
}

/// What `applied` reads as now: every control that reads something else,
/// with both values. A value that cannot be read is not judged: it may be
/// back at the next look.
///
/// The fans are read through their own read: against what the fan loop
/// last commanded where `commanded` names it, else by the loose rule
/// ([`check_with`]). A fan setting that no longer reads as in place is gone,
/// and the sentence says what the fans read now (`fan control reads
/// automatic where fixed 60 % was applied`).
pub(super) fn gone(
    target: &Target<'_>,
    read: &Partial<Vec<ControlReading>>,
    applied: &TuningValues,
    commanded: Option<Commanded>,
) -> Gone {
    let mut found = Gone::default();
    for (id, value) in named(applied) {
        match check_with(target, read, id, value, commanded) {
            Check::Differs(now) => found
                .changed
                .push((id, format!("{} reads {now} where {} was applied", id.label(), value.show(id)))),
            Check::Holds(_) | Check::Unread(_) => {}
        }
    }
    found
}

impl Tuning {
    /// Reads back what is applied on every GPU that has something applied.
    /// A value that is no longer what was applied leaves the journal, a
    /// `dropped` incident says what was found, and the listeners are told;
    /// it is not applied again by itself. A profile that was on trial with
    /// it is `failed`; a kept one stays kept. What else the apply holds stays
    /// applied when a kept profile brought it, and is put back otherwise
    /// ([`Tuning::drop_gone`]). Returns the new state of each GPU on which
    /// all of an apply was gone, and the lines for the log about the others.
    ///
    /// With nothing applied it reads no hardware and no file. No lock is
    /// held while a backend is asked; when an apply or revert is running
    /// the look is skipped until the next call. An entry that could not be
    /// looked at when the service started is not watched: what it stands
    /// for is not known to be applied.
    ///
    /// While the journal cannot be read, each call tries to read it again,
    /// so that the state stops being `unknown` once the file can be used.
    ///
    /// A raised entry (one that holds a value above its control's factory
    /// maximum) that is found changed is not merely dropped: the safeguard
    /// sets it aside ([`Tuning::set_aside`]). What it applied is put back at
    /// once, which **writes to hardware** where something differs (the
    /// platform controller's GPU target first), the profile it came from is
    /// `suspect` and loses its start mark, and the incident is `set_aside`.
    ///
    /// For the fans ([`super::fan_loop`]), **it writes to the driver**: a
    /// hand-back that failed before is tried again; a fan setting of this
    /// app's that no loop runs is let go of; and a kept fan setting found
    /// gone after the machine woke or an adapter restarted is applied again,
    /// once. It also hands each
    /// loop the temperature limit read now, and notes when each fan setting
    /// was seen in place.
    ///
    /// A power limit the driver let go of when it shared out the power anew
    /// is **written again** and nothing is dropped ([`super::sharing`]).
    /// `anew` answers whether that may be why, and is asked only when such a
    /// limit is found, before the operation is taken.
    pub(crate) fn check_applied(
        &self,
        home: &Home<'_>,
        targets: &[Target<'_>],
        anew: &dyn Fn(&GpuId) -> bool,
    ) -> (Vec<TuningState>, Vec<String>) {
        let (mut dropped, mut lines) = (Vec::new(), self.hand_back_owed(targets, false));
        let (watched, mut generation) = {
            let mem = self.mem();
            let Ok(journal) = &mem.journal else {
                drop(mem);
                self.look_for_the_journal(home, targets);
                return (dropped, lines);
            };
            let seen = |entry: &&JournalEntry| mem.unknown_because(&entry.gpu).is_none();
            let watched =
                journal.entries.iter().filter(|entry| entry.phase == Phase::Applied).filter(seen);
            (watched.cloned().collect::<Vec<JournalEntry>>(), mem.generation)
        };
        for entry in watched {
            // What a search knows to be gone it puts back itself.
            if self.search.is_uncertain(&entry.gpu) {
                continue;
            }
            let Some(target) = targets.iter().find(|target| target.id == &entry.gpu) else {
                continue;
            };
            let read = target.backend.read_controls(target.id);
            if let Ok(limit_mc) = current_of(&read, ControlId::GpuTempLimit) {
                self.fan_loops.set_limit(target.id, limit_mc);
            }
            let unlooped = |tuning: &Self| {
                entry.applied.fans.is_some_and(|setting| setting.guarded())
                    && tuning.commanded_for(target.id, &entry.applied).is_none()
            };
            let commanded = self.commanded_for(target.id, &entry.applied);
            let found = gone(target, &read, &entry.applied, commanded);
            if found.is_empty() && !unlooped(self) {
                self.fan_loops.seen(target.id);
                self.sharing.done(target.id);
                continue;
            }
            let let_go = limit_let_go(&found, &read, &entry.applied) && anew(target.id);
            // What was read is only worth acting on when nothing changed
            // the journal meanwhile: an apply or a revert writes the
            // hardware on purpose, and so does the fan loop.
            let Some(_op) = self.try_begin() else { continue };
            if self.mem().generation != generation {
                continue;
            }
            if unlooped(self) {
                lines.extend(self.let_go(home, target, &entry, NO_LOOP));
                generation = self.mem().generation;
                continue;
            }
            let cut_out = let_go.then(|| self.cut_out(target.id)).flatten();
            if let_go && cut_out.is_none() {
                if let Some(said) = self.limit_again(target, &entry) {
                    lines.extend(said);
                    self.fan_loops.seen(target.id);
                    continue;
                }
            }
            self.sharing.done(target.id);
            let raised = self.raised_now(&entry.gpu);
            if !raised.is_empty() {
                let mut detail = found.sentence();
                detail.push_str(&cut_out.unwrap_or_default());
                let aside = Aside {
                    gpu: entry.gpu.clone(),
                    raised,
                    profile: self.profile_of(&entry).map(|profile| profile.id),
                    seen: format!(
                        "what was applied changed behind GPUTuner's back while it was watched \
                         ({detail})"
                    ),
                };
                lines.extend(self.set_aside(home, Some(target), aside, Done::PutBackNow, |_| {}));
                self.fan_loops.stop(target.id);
                generation = self.mem().generation;
                dropped.push(self.state(&entry.gpu));
                continue;
            }
            let (state, more) = self.drop_gone(home, target, &entry, &found);
            dropped.extend(state);
            lines.extend(more);
            generation = self.mem().generation;
        }
        (dropped, lines)
    }

    /// Drops what `found` says is gone of `entry`, as the watch drops it; for
    /// the watch and for the fan loop, which hold the operation.
    ///
    /// A kept fan setting among what is gone is applied again when the
    /// service saw the machine wake or an adapter restart since it was last
    /// seen in place ([`Tuning::apply_fans_again`]). Otherwise the incident
    /// is `dropped`, and a profile on trial with it has failed.
    ///
    /// The rest of the entry is never left in the driver with nobody
    /// watching it and no way back:
    ///
    /// - from a kept profile it stays applied, watched, and a revert puts it
    ///   back: it was tried and kept, and whoever changed one value of it
    ///   (a laptop's own control program, say) left it alone;
    /// - otherwise it is put back, **which writes to hardware**: a driver
    ///   that fell over a tune still under test may have lost only part of
    ///   it. A put-back that fails keeps the entry for what is not back, with
    ///   the incident `put_back_failed`.
    ///
    /// Returns the new state when all of it was gone, and otherwise the
    /// line for the log.
    pub(super) fn drop_gone(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        entry: &JournalEntry,
        found: &Gone,
    ) -> (Option<TuningState>, Vec<String>) {
        let gpu = target.id;
        let lost = found.lost();
        if self.search_lost(gpu, &found.sentence(), self.search.blames_a_reset(&lost)) {
            if lost.contains(&ControlId::Fans) {
                self.fan_loops.stop(gpu);
            }
            return (None, Vec::new());
        }
        if lost.contains(&ControlId::Fans) {
            self.fan_loops.stop(gpu);
            let again = self.kept_fans(entry).zip(self.fan_loops.since_seen(gpu));
            if let Some((profile, why)) = again {
                return self.apply_fans_again(home, target, entry, found, &profile, why);
            }
        }
        let kept = entry.profile.as_deref().and_then(|id| self.profiles.get(id));
        let kept = kept.is_some_and(|profile| profile.state == ProfileState::Kept);
        // The profile first, so that the list a listener asks for after the
        // tuning event already shows what became of it.
        if let Some(profile) = self.profile_of(entry) {
            // A sleep and a restart of the adapter take the values with
            // them; anything else may be the tune's own doing.
            if self.fan_loops.since_seen(gpu).is_none() {
                self.switching.lost(&profile.id);
            }
            let why = Some(DROPPED_ON_TRIAL.to_owned());
            self.profiles.note(home, &profile.id, ProfileEvent::Dropped, why, unix_now());
        }
        let rest = settled_out(entry, &lost);
        let dropped = IncidentKind::Dropped;
        if rest.applied.is_empty() {
            let state = self.incident(home, gpu, dropped, found.sentence(), |journal| {
                journal.close_entry(gpu);
            });
            return (Some(state), Vec::new());
        }
        let what = format!("{}; {}, applied with {}", found.sentence(), describe(&rest.applied), found.it());
        let several = named(&rest.applied).len() > 1;
        let line = |detail: &str| vec![format!("tuning: part of what was applied to GPU {gpu} is gone: {detail}")];
        // An engine that cannot keep the journal never writes to hardware.
        if kept || home.folder().is_err() {
            let detail = format!("{what}, {} applied", if several { "stay" } else { "stays" });
            self.incident(home, gpu, dropped, detail.clone(), |journal| journal.set_entry(rest));
            return (None, line(&detail));
        }
        let before = plain(&handed_back(&rest.before));
        let detail = match put_back(target, &rest.before, rest.platform_target_before_mw) {
            PutBack::NotNeeded | PutBack::Done => {
                self.fan_loops.stop(gpu);
                let detail = format!("{what}, {} put back to {before}", if several { "were" } else { "was" });
                self.incident(home, gpu, dropped, detail.clone(), |journal| {
                    journal.close_entry(gpu);
                });
                detail
            }
            PutBack::Failed { failure, settled } => {
                if settled.contains(&ControlId::Fans) {
                    self.fan_loops.stop(gpu);
                }
                let left = settled_out(&rest, &settled);
                let detail = format!(
                    "{what}, could not be put back to {before}: {}; {}",
                    failure.naming_the_control(),
                    stays_after(&left.applied)
                );
                self.mark_failed(gpu, failure.control(), &detail);
                let kind = IncidentKind::PutBackFailed;
                self.incident(home, gpu, kind, detail.clone(), |journal| journal.set_entry(left));
                detail
            }
        };
        (None, line(&detail))
    }

    /// Applies the kept fan setting of `entry` again, found gone after
    /// `why` (the end of a sentence): through the apply, as `profile`'s,
    /// with the entry's source. **Writes to the driver.** What else the
    /// entry holds stays applied, as for any kept profile; the other values
    /// found changed are dropped by their own rule, with a `dropped` incident
    /// about them. One line for the log when it works, nothing else; when it
    /// fails, the incident `dropped` gives both reasons.
    fn apply_fans_again(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        entry: &JournalEntry,
        found: &Gone,
        profile: &Profile,
        why: &str,
    ) -> (Option<TuningState>, Vec<String>) {
        let gpu = target.id;
        let Some(setting) = entry.applied.fans else { return (None, Vec::new()) };
        let fans_text = found.changed.iter().find(|(id, _)| *id == ControlId::Fans);
        let fans_text = fans_text.map_or_else(String::new, |(_, text)| text.clone());
        let others: Vec<&(ControlId, String)> =
            found.changed.iter().filter(|(id, _)| *id != ControlId::Fans).collect();
        let mut lost = found.lost();
        lost.push(ControlId::Fans);
        let rest = Some(settled_out(entry, &lost)).filter(|rest| !rest.applied.is_empty());
        let stays = rest.as_ref().map(|rest| describe(&rest.applied));
        let without_them = |journal: &mut Journal| match rest {
            Some(rest) => journal.set_entry(rest),
            None => {
                journal.close_entry(gpu);
            }
        };
        let mut lines = Vec::new();
        if others.is_empty() {
            self.record(home, without_them);
        } else {
            // The other values are dropped by their own rule.
            let detail = format!(
                "{}; {} is applied again, because {why}{}",
                said(others.iter().map(|(_, text)| text.as_str()).collect()),
                describe(&entry.applied.only(ControlId::Fans)),
                stays.map_or_else(String::new, |stays| format!("; still applied: {stays}"))
            );
            lines.push(format!("tuning: part of what was applied to GPU {gpu} is gone: {detail}"));
            self.incident(home, gpu, IncidentKind::Dropped, detail, without_them);
        }
        let again = Target {
            id: gpu,
            pci: target.pci,
            driver_branch: target.driver_branch.clone(),
            driver_version: target.driver_version.clone(),
            vbios_version: target.vbios_version.clone(),
            backend: target.backend,
            baseline: target.baseline.clone(),
            map: no_map(),
            raised: no_raised(),
        };
        let request = Request {
            values: entry.applied.only(ControlId::Fans),
            source: entry.source,
            profile: Some(profile),
            level: ApplyLevel::Tune,
        };
        match self.apply_locked(home, || again, &request) {
            Ok(_) => {
                lines.push(format!(
                    "fans of GPU {gpu}: {} set to {} was found gone after {why}, and was applied \
                     again",
                    ControlId::Fans.label(),
                    setting.text()
                ));
                (None, lines)
            }
            Err(error) => {
                let detail = format!(
                    "{fans_text}: the driver was reset or another program changed it; it was \
                     applied again because {why}, and that failed: {error}"
                );
                self.incident(home, gpu, IncidentKind::Dropped, detail.clone(), |_| {});
                lines.push(format!("tuning: what was applied to GPU {gpu} is gone: {detail}"));
                (None, lines)
            }
        }
    }

    /// Tries to read a journal that could not be read. When it can be read
    /// now, the listeners are told the state of every GPU: it is no longer
    /// `unknown`. Skipped while another operation runs.
    fn look_for_the_journal(&self, home: &Home<'_>, targets: &[Target<'_>]) {
        let Some(_op) = self.try_begin() else { return };
        if self.reload_if_unknown(home).is_ok() {
            for target in targets {
                self.publish(home, target.id);
            }
        }
    }
}
