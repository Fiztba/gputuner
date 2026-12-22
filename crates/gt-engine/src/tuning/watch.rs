//! Watching what is applied.
//!
//! The values these controls change live in the driver and are lost when
//! the driver restarts. [`Tuning::check_applied`] reads them back and never
//! applies anything again by itself: values that are gone are marked
//! dropped, and a profile that was on trial with them has failed. It writes
//! nothing, with these exceptions:
//!
//! - a raised entry (one that holds a value above its control's factory
//!   maximum) that is found changed is set aside by the safeguard, which
//!   puts back what is still applied ([`super::safeguard`]);
//! - a fan setting of this app's that would be left holding a speed nobody
//!   watches is handed to the driver: when the rest of its apply drops,
//!   when no fan loop runs it, and when a hand-back failed before
//!   ([`super::fan_loop`]);
//! - a kept fan setting found gone after the machine woke or an adapter
//!   restarted is applied again, once (the owner's decision of 2026-12-08,
//!   brief P61-B);
//! - a power limit the driver let go of because the machine was unplugged
//!   or plugged in, or runs on battery, is written again
//!   ([`super::sharing`]).

use gt_core::{
    Commanded, ControlId, ControlReading, FanSetting, GpuId, IncidentKind, Partial, Profile,
    ProfileEvent, TuningState, TuningValues,
};

use super::apply::Request;
use super::recover::describe;
use super::safeguard::{Aside, Done};
use super::sharing::limit_let_go;
use super::store::{JournalEntry, Phase};
use super::write::{check_with, current_of, named, Check};
use super::{no_map, no_raised, unix_now, ApplyLevel, Home, Target, Tuning};

/// Why a profile is `failed` after its values were found gone while it was
/// on trial.
pub const DROPPED_ON_TRIAL: &str = "the values were dropped while this profile was on trial: the \
    driver was reset or another program changed them";

/// Why a fan setting of this app's is let go of when no loop runs it.
const NO_LOOP: &str = "nothing in this run of the service watches it";

/// What a look found of an apply: every control that reads something else,
/// each with its sentence, and what is still in place.
#[derive(Debug, Default)]
pub(super) struct Gone {
    /// The controls that read something else, each with `fan control reads
    /// automatic where fixed 60 % was applied`.
    changed: Vec<(ControlId, String)>,
    /// The values that still read as applied.
    in_place: TuningValues,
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

    /// Whether the fans are among what changed.
    fn fans_changed(&self) -> bool {
        self.changed.iter().any(|(id, _)| *id == ControlId::Fans)
    }

    /// The sentence for the incident, about what changed in `only` (every
    /// control when `None`) and what is still in place of `in_place`.
    ///
    /// One changed value is enough for the whole apply to count as dropped.
    /// So when other values of the same apply are still in place, the
    /// sentence says that too, and that nothing watches them or puts them
    /// back from now on: they must not be taken for gone.
    fn sentence(&self, skip_fans: bool, in_place: &TuningValues) -> String {
        let changed: Vec<&str> = self
            .changed
            .iter()
            .filter(|(id, _)| !(skip_fans && *id == ControlId::Fans))
            .map(|(_, text)| text.as_str())
            .collect();
        let it = if changed.len() == 1 { "it" } else { "them" };
        let mut detail =
            format!("{}: the driver was reset or another program changed {it}", changed.join(", "));
        if !in_place.is_empty() {
            let (is, they, those) =
                if named(in_place).len() == 1 { ("is", "it", "it") } else { ("are", "they", "them") };
            detail.push_str(&format!(
                "; {}, applied with {it}, {is} still in place: {they} {is} no longer watched, and \
                 nothing puts {those} back",
                describe(in_place)
            ));
        }
        detail
    }
}

/// What `applied` reads as now: every control that reads something else,
/// with both values, and what is still in place. A value that cannot be
/// read is not judged: it may be back at the next look.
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
            Check::Holds(_) => found.in_place = found.in_place.overlaid_with(&applied.only(id)),
            Check::Unread(_) => {}
        }
    }
    found
}

impl Tuning {
    /// Reads back what is applied on every GPU that has something applied.
    /// A value that is no longer what was applied closes the journal entry,
    /// records a `dropped` incident that says what was found, and tells the
    /// listeners; nothing is applied again by itself. A profile that was on
    /// trial with those values is `failed`; a kept one stays kept. Returns
    /// the new state of each GPU that dropped in this call, and the lines
    /// for the log.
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
    /// app's that no loop runs is let go of; fans that still hold a setting
    /// of this app's when the rest of their apply drops are handed to the
    /// driver; and a kept fan setting found gone after the machine woke or
    /// an adapter restarted is applied again, once. It also hands each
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
                let mut detail = found.sentence(false, &found.in_place);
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

    /// Drops `entry`, of which `found` says what is gone, as the watch drops
    /// it; for the watch and for the fan loop, which hold the operation.
    ///
    /// A kept fan setting among what is gone is applied again when the
    /// service saw the machine wake or an adapter restart since it was last
    /// seen in place ([`Tuning::apply_fans_again`]). Otherwise the entry is
    /// closed, the incident is `dropped`, and a profile on trial with it has
    /// failed; fans still in place at a setting of this app's are given back
    /// to the driver (**which writes to the driver**), since nothing would
    /// watch them. Returns the new state, unless the fans were applied
    /// again, and the lines for the log.
    pub(super) fn drop_gone(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        entry: &JournalEntry,
        found: &Gone,
    ) -> (Option<TuningState>, Vec<String>) {
        let gpu = target.id;
        self.fan_loops.stop(gpu);
        if found.fans_changed() {
            let again = self.kept_fans(entry).zip(self.fan_loops.since_seen(gpu));
            if let Some((profile, why)) = again {
                return self.apply_fans_again(home, target, entry, found, &profile, why);
            }
        }
        // Fans still at a setting of this app's are not left there.
        let held = found.in_place.fans.filter(|setting| *setting != FanSetting::Automatic);
        let in_place = TuningValues { fans: held.map_or(found.in_place.fans, |_| None), ..found.in_place };
        let mut detail = found.sentence(false, &in_place);
        let wrote = held.is_some();
        if let Some(setting) = held {
            let what = format!("{} set to {}", ControlId::Fans.label(), setting.text());
            match self.give_back(target) {
                Ok(()) => detail.push_str(&format!(
                    "; {what}, applied with it, was given back to the driver's own control, since \
                     nothing would watch it"
                )),
                Err(error) => {
                    self.fan_loops.owe(gpu, error.clone());
                    detail.push_str(&format!(
                        "; {what}, applied with it, could not be given back to the driver's own \
                         control yet ({error}); that is tried again every few seconds"
                    ));
                }
            }
        }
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
        let state = self.incident(home, gpu, IncidentKind::Dropped, detail.clone(), |journal| {
            journal.close_entry(gpu);
        });
        if wrote {
            // Not the drop's usual line, which says that nothing was
            // written: the fans were.
            return (None, vec![format!("tuning: what was applied to GPU {gpu} is gone: {detail}")]);
        }
        (Some(state), Vec::new())
    }

    /// Applies the kept fan setting of `entry` again, found gone after
    /// `why` (the end of a sentence): through the apply, as `profile`'s,
    /// with the entry's source. **Writes to the driver.** The entry is
    /// closed first; the other values it found changed are dropped by their
    /// own rule, with a `dropped` incident about them (values still in
    /// place are no longer watched, as for any drop). One line for the log
    /// when it works, nothing else; when it fails, the incident `dropped`
    /// gives both reasons.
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
        let others = found.changed.iter().any(|(id, _)| *id != ControlId::Fans);
        let in_place = TuningValues { fans: None, ..found.in_place };
        let mut lines = Vec::new();
        if others {
            // The other values are dropped by their own rule.
            let detail = format!(
                "{}; {} is applied again, because {why}",
                found.sentence(true, &in_place),
                describe(&entry.applied.only(ControlId::Fans))
            );
            lines.push(format!("tuning: what was applied to GPU {gpu} is gone: {detail}"));
            self.incident(home, gpu, IncidentKind::Dropped, detail, |journal| {
                journal.close_entry(gpu);
            });
        } else {
            self.record(home, |journal| {
                journal.close_entry(gpu);
            });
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
