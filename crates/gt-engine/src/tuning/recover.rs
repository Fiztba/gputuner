//! Sorting out, at start, what a previous run of the service left in the
//! journal ("After a crash" in the contract).
//!
//! The values these controls change live in the driver and are lost when
//! Windows or the driver restarts. [`Tuning::recover_at_start`] never
//! applies anything again: it writes only to put back values that were left
//! applied with nobody watching them. It decides from what the hardware
//! holds, not from clocks:
//!
//! - the applied values are gone: the entry is closed as lost, and a profile
//!   that was on trial with them has `failed`;
//! - they are still there: they are put back, and the profile is `suspect`;
//! - some of them are still there and others are not: those that are, are
//!   put back, and the profile is `suspect`;
//! - something else is there: nothing is written and the entry is closed;
//! - the GPU cannot be looked at (it was not found, or the backend that
//!   serves it cannot read the control): nothing is written, the entry is
//!   **kept**, and what is applied to that GPU is `unknown` until a later
//!   call, on an engine that can look, or a revert settles it.
//!
//! Whatever was found, an entry that records the platform controller's GPU
//! target from before, and whose values are gone or not accounted for, has
//! the target written back to the recorded value (read back) before it is
//! closed, unless the target reads that value already: the service may have
//! ended between the target's write and the power limit's. When that write
//! fails, the entry is kept, as for any put-back that fails.
//!
//! A raised entry (one that holds a value above its control's factory
//! maximum) is, besides, set aside by the safeguard, whatever recovery did
//! with the hardware: an orderly stop or shutdown puts such a limit back and
//! closes its entry, so finding one at start means that the run that applied
//! it did not end in an orderly way. Its profile becomes `suspect` and loses
//! its start mark, and the incident is `set_aside` in place of recovery's
//! own; its detail says what recovery did ([`super::safeguard`]).

use gt_core::{
    fans_in_place, fans_present, ControlId, ControlReading, ControlValue, FanSetting, InPlace,
    IncidentKind, Partial, Present, Profile, ProfileEvent, ProfileState, TuningIncident,
    TuningValues, VfSetting,
};

use super::apply::curve_in_force;
use super::boot::BootSession;
use super::revert::settled_out;
use super::safeguard::{Aside, Done};
use super::store::{Journal, JournalEntry, Phase, RaisedValue};
use super::target::{plan_for_put_back, show as target_show, target_now, write_target, TargetFault};
use super::write::{current_of, handed_back, named, put_back, show, PutBack};
use super::{unix_now, Home, Target, Tuning};

/// Why a profile is `failed` after its values were found gone at start.
pub const LOST_ON_TRIAL: &str = "Windows or the driver restarted while this profile was on \
    trial: its values were gone when the service started";
/// Why a profile is `failed` after its values could not be accounted for
/// at start: other values stood in their place, or the GPU was another one.
pub const REPLACED_ON_TRIAL: &str = "this profile was on trial when the service ended, and its \
    values could not be accounted for when the service started again";
/// Why a profile is `suspect` after its values were found still applied.
pub const LEFT_UNWATCHED: &str = "this profile was still applied when the service started, with \
    nobody watching it; it has to be applied and kept again";

/// What the safeguard says it saw when a raised entry (one that holds a value
/// above its control's factory maximum) is found in the journal at start.
pub const FOUND_AT_START: &str = "it was found in the tuning journal when the service started, so \
    the run of the service that applied it did not end with it put back: a crash, a freeze, a \
    loss of power, or a service that died";

/// What the hardware holds at start, compared with a journal entry.
enum Found {
    /// Every applied value is still in place.
    StillThere,
    /// Every applied value is gone: each control reads what was there
    /// before, or the default the hardware reports. The text says what the
    /// controls read.
    Gone(String),
    /// A control the entry names could not be read at all. The text says
    /// which, and why.
    Unreadable(String),
    /// These are still in place, and others are not. The text says what was
    /// found of the others.
    Partly(Vec<ControlId>, String),
    /// Anything else: nothing is in place, and a value is neither what was
    /// applied nor what was there before. The text says what was found.
    Other(String),
}

/// Where the fans stand against an entry that applied `applied` to them:
/// still in place, gone (under the driver's control, as a restart leaves
/// them, or at what the entry records from before), or something else.
/// Reads the fans only.
fn classify_fans(target: &Target<'_>, applied: FanSetting, before: Option<FanSetting>) -> OneFound {
    let label = ControlId::Fans.label();
    let reading = match target.backend.read_fans(target.id) {
        Ok(reading) => reading,
        Err(error) => return OneFound::Unreadable(format!("{label} could not be read ({error})")),
    };
    if let InPlace::Yes(_) = fans_in_place(&applied, &reading) {
        return OneFound::Still;
    }
    match fans_present(&reading) {
        Present::Unread(why) => OneFound::Unreadable(format!("{label} could not be read ({why})")),
        Present::One(now) if now == FanSetting::Automatic || Some(now) == before => {
            OneFound::Gone(format!("{label} reads {}", now.text()))
        }
        now => {
            let before = before.map_or_else(|| "not recorded".to_owned(), |b| b.text());
            OneFound::Other(format!(
                "{label} reads {}, which is neither what was applied ({}) nor what was there \
                 before ({before})",
                now.text(),
                applied.text()
            ))
        }
    }
}

/// Where the V/F curve stands against an entry that applied `applied` to
/// it: still in place (every changeable point reads the offset written
/// exactly; where they were made from a shape, the shape is not made again),
/// gone (every offset 0, the curve a restart of the driver leaves, or the
/// offsets the entry records from before), or something else. Reads the
/// curve only.
fn classify_curve(target: &Target<'_>, applied: VfSetting, before: Option<VfSetting>) -> OneFound {
    let label = ControlId::VfCurve.label();
    let now = match curve_in_force(target) {
        Ok(now) => now,
        Err(why) => return OneFound::Unreadable(format!("{label} could not be read ({why})")),
    };
    if Some(now) == applied.offsets() {
        return OneFound::Still;
    }
    if now.is_own() || Some(now) == before.and_then(|before| before.offsets()) {
        return OneFound::Gone(format!("{label} reads {}", now.text()));
    }
    let before = before.map_or_else(|| "not recorded".to_owned(), |b| b.text());
    OneFound::Other(format!(
        "{label} reads {}, which is neither what was applied ({}) nor what was there before \
         ({before})",
        now.text(),
        applied.text()
    ))
}

/// Where one control stands at start ([`classify_number`],
/// [`classify_fans`], [`classify_curve`]).
enum OneFound {
    Still,
    Gone(String),
    Unreadable(String),
    Other(String),
}

/// Sorts what `read` (and, for the fans, a read of the fans) holds into the
/// cases of "After a crash". Reads only.
///
/// A control that was applied at the value it had before, or at its
/// default, reads the same whether the apply is still there or not. It
/// says nothing beside others that do.
fn classify(target: &Target<'_>, read: &Partial<Vec<ControlReading>>, entry: &JournalEntry) -> Found {
    let (mut still, mut either) = (Vec::new(), 0);
    let (mut gone, mut other) = (Vec::new(), Vec::new());
    for (id, applied) in named(&entry.applied) {
        let (found, same) = match applied {
            ControlValue::Number(applied) => {
                let default = read.value.iter().find(|r| r.id == id).and_then(|r| r.default);
                let before = entry.before.value(id);
                let found = classify_number(read, id, applied, before, default);
                (found, [before, default].contains(&Some(applied)))
            }
            ControlValue::Fans(applied) => {
                let found = classify_fans(target, applied, entry.before.fans);
                (found, applied == FanSetting::Automatic || Some(applied) == entry.before.fans)
            }
            ControlValue::Curve(applied) => {
                let found = classify_curve(target, applied, entry.before.vf_curve);
                let offsets = applied.offsets();
                let before = entry.before.vf_curve.and_then(|before| before.offsets());
                let same = offsets.is_some_and(|offsets| offsets.is_own() || Some(offsets) == before);
                (found, same)
            }
        };
        match found {
            OneFound::Still if same => either += 1,
            OneFound::Still => still.push(id),
            OneFound::Gone(text) => gone.push(text),
            OneFound::Unreadable(text) => return Found::Unreadable(text),
            OneFound::Other(text) => other.push(text),
        }
    }
    let others = || other.join(", ");
    match (still.is_empty(), gone.is_empty(), other.is_empty()) {
        (true, true, true) if either == 0 => Found::Other("the entry names no control".to_owned()),
        (_, true, true) => Found::StillThere,
        (true, false, true) => Found::Gone(gone.join(", ")),
        (true, _, false) => Found::Other(others()),
        (false, _, true) => Found::Partly(
            still,
            format!("some values are still applied and others are not ({})", gone.join(", ")),
        ),
        (false, _, false) => Found::Partly(still, others()),
    }
}

/// Where a control with a number stands against an entry that applied
/// `applied` to it. Pure.
fn classify_number(
    read: &Partial<Vec<ControlReading>>,
    id: ControlId,
    applied: i64,
    before: Option<i64>,
    default: Option<i64>,
) -> OneFound {
    let label = id.label();
    let now = match current_of(read, id) {
        Ok(now) => now,
        Err(why) => return OneFound::Unreadable(format!("{label} could not be read ({why})")),
    };
    if now == applied {
        return OneFound::Still;
    }
    if [before, default].contains(&Some(now)) {
        return OneFound::Gone(format!("{label} reads {}", show(id, now)));
    }
    let before = before.map_or_else(|| "not recorded".to_owned(), |b| show(id, b));
    OneFound::Other(format!(
        "{label} reads {}, which is neither what was applied ({}) nor what was there before \
         ({before})",
        show(id, now),
        show(id, applied)
    ))
}

/// The values of a set as text, every control named with its value in its
/// unit: `the GPU temperature limit of 80.0 C`, or `the power limit of
/// 150.0 W, the platform power budget of 250.0 W`. The fans are named with
/// their setting, in the singular the sentences around it use: `fan control
/// set to fixed 60 %`; the V/F curve with its setting in words, by the
/// shape it was made from where there was one: `the V/F curve set to
/// offset +45 MHz, voltage limit 900 mV`.
pub(crate) fn describe(values: &TuningValues) -> String {
    let part = |(id, value): (ControlId, ControlValue)| match value {
        ControlValue::Number(number) => format!("{} of {}", id.label(), show(id, number)),
        ControlValue::Fans(setting) => format!("{} set to {}", id.label(), setting.text()),
        ControlValue::Curve(setting) => format!("{} set to {}", id.label(), setting.text()),
    };
    let text = named(values).into_iter().map(part).collect::<Vec<_>>().join(", ");
    if text.is_empty() {
        "nothing".to_owned()
    } else {
        text
    }
}

/// The values of a set for a sentence that has just named what they are
/// the values of. One value stands alone: `87.0 C`. Several are each named
/// with their control, as [`describe`] names them: a bare list of numbers
/// would not say which is which.
pub(crate) fn plain(values: &TuningValues) -> String {
    match named(values)[..] {
        [(id, value)] => value.show(id),
        _ => describe(values),
    }
}

/// What a put-back that failed leaves applied, as the end of a sentence:
/// `the power limit of 150.0 W stays applied and a revert can be tried
/// again`.
pub(super) fn stays_after(left: &TuningValues) -> String {
    let stays = if named(left).len() > 1 { "stay" } else { "stays" };
    format!("{} {stays} applied and a revert can be tried again", describe(left))
}

/// The words that differ between a sentence about one value and a sentence
/// about several.
struct Agreeing {
    is: &'static str,
    was: &'static str,
    /// As the object of a verb.
    it: &'static str,
    /// As the subject of a verb.
    they: &'static str,
}

/// The words for a sentence about `values`.
fn agreeing_with(values: &TuningValues) -> Agreeing {
    if named(values).len() > 1 {
        Agreeing { is: "are", was: "were", it: "them", they: "they" }
    } else {
        Agreeing { is: "is", was: "was", it: "it", they: "it" }
    }
}

/// What a recovery that writes nothing says it wrote.
const NOTHING_WRITTEN: &str = "nothing was written";

/// **Writes to the platform controller** when `entry` records its GPU
/// target from before and the target reads anything else now (or cannot be
/// read): the target is written back to the recorded value and read back,
/// with the call a put-back uses. Returns what was written, as the end of a
/// sentence, or the fault and the recorded value when it could not be done.
/// Nothing else is written: the target's write clears the policy's own
/// limit, which leaves it at what the driver holds without one.
fn target_back(target: &Target<'_>, entry: &JournalEntry) -> Result<String, (TargetFault, u32)> {
    let Some(recorded) = entry.platform_target_before_mw else {
        return Ok(NOTHING_WRITTEN.to_owned());
    };
    let now = target_now(target.backend, target.id).ok();
    let Some(wanted) = plan_for_put_back(Some(recorded), now) else {
        return Ok(NOTHING_WRITTEN.to_owned());
    };
    write_target(target.backend, target.id, wanted).map_err(|fault| (fault, recorded))?;
    Ok(format!(
        "the platform controller's GPU target, which it had raised, was written back to its value \
         from before ({})",
        target_show(wanted)
    ))
}

/// Whether Windows has restarted since `entry` was written, as far as the
/// clock can tell; for the log only.
fn since_then(entry: &JournalEntry) -> &'static str {
    match entry.boot_session.zip(BootSession::current()) {
        Some((then, now)) if then.is_same_as(&now) => " (Windows has not restarted since)",
        Some(_) => " (Windows has restarted since)",
        None => "",
    }
}

impl Tuning {
    /// Sorts out the journal entries a previous run left behind, after
    /// discovery (see the module documentation). Each case records an
    /// incident. Returns lines for the service log.
    ///
    /// It may be called again, and looks only at what is still left over:
    /// an entry it closed is gone, an entry this run applied is not a
    /// leftover, and an entry it could not look at is looked at again.
    pub(crate) fn recover_at_start(&self, home: &Home<'_>, targets: &[Target<'_>]) -> Vec<String> {
        let _op = self.begin();
        if let Err(why) = home.folder() {
            return vec![format!(
                "tuning recovery: no journal is kept, so there is nothing to recover; {why}"
            )];
        }
        if let Err(error) = self.reload_if_unknown(home) {
            return vec![format!(
                "tuning recovery: the journal could not be read, so nothing was recovered and \
                 nothing can be applied until it can: {error}"
            )];
        }
        let journal = self.journal().unwrap_or_default();
        let leftover = self.leftover();
        let left = |entry: &&JournalEntry| leftover.contains(&entry.gpu);
        let entries: Vec<&JournalEntry> = journal.entries.iter().filter(left).collect();
        let mut lines: Vec<String> = match (entries.is_empty(), journal.entries.is_empty()) {
            (true, true) => {
                vec!["tuning recovery: the journal holds no entry; nothing was left applied".into()]
            }
            (true, false) => vec!["tuning recovery: nothing is left to sort out; what the \
                                   journal holds was applied in this run of the service"
                .into()],
            (false, _) => entries
                .iter()
                .flat_map(|entry| {
                    let raised = journal.raised_of(&entry.gpu);
                    self.recover_entry(home, targets, entry, raised)
                })
                .collect(),
        };
        lines.extend(self.release_orphans(home));
        lines
    }

    /// Tells the profile `entry` was applied from what became of it at
    /// start. The entry is the proof that it was applied, whatever its
    /// stored state says: the state is written after the hardware, and the
    /// service may have ended in between.
    fn profile_at_start(
        &self,
        home: &Home<'_>,
        entry: &JournalEntry,
        event: ProfileEvent,
        why: &str,
    ) {
        let Some(profile) = self.profile_of(entry) else { return };
        let at = entry.applied_at_unix_s;
        self.profiles.note(home, &profile.id, ProfileEvent::Applied, None, at);
        self.profiles.note(home, &profile.id, event, Some(why.to_owned()), unix_now());
    }

    /// Sets the raised entry `entry` aside at start, for what recovery did
    /// with it (`done`), and returns the safeguard's lines. Recovery has
    /// already dealt with the hardware by its own rules; `change` is what it
    /// does with the entry, made in the same write as the incident, which is
    /// `set_aside` in place of recovery's own.
    fn aside_at_start(
        &self,
        home: &Home<'_>,
        entry: &JournalEntry,
        raised: Vec<RaisedValue>,
        done: &str,
        change: impl FnOnce(&mut Journal),
    ) -> Vec<String> {
        // The entry names the profile whatever its stored state says; one
        // whose values were changed since is not that profile any more.
        let profile = self.profile_of(entry).map(|profile| profile.id);
        // The boot guard, which looks next, sets the same crash aside once.
        if let Some(id) = profile.as_ref().filter(|_| entry.source.is_automatic()) {
            self.start_up.note_aside_at_start(&entry.gpu, id);
        }
        let seen = FOUND_AT_START.to_owned();
        let aside = Aside { gpu: entry.gpu.clone(), raised, profile, seen };
        let done = Done::Already(format!("at the service's start {done}"));
        self.set_aside(home, None, aside, done, change)
    }

    /// Deals with one journal entry at start and returns its log lines:
    /// recovery's own, and the safeguard's when the entry is a raised one
    /// (`raised` holds its values above the factory maximum).
    fn recover_entry(
        &self,
        home: &Home<'_>,
        targets: &[Target<'_>],
        entry: &JournalEntry,
        raised: Vec<RaisedValue>,
    ) -> Vec<String> {
        let gpu = &entry.gpu;
        // The record of the start-up apply this entry came from, if it is
        // still in progress, is settled by the start-up apply that follows
        // (`take_up_same_run`): its run ended with the values in place.
        if let Some(id) = entry.profile.as_deref().filter(|_| entry.source.is_automatic()) {
            self.start_up.note_found_at_start(gpu, id);
        }
        let what = describe(&entry.applied);
        let since = since_then(entry);
        let line = |detail: &str| format!("tuning recovery for {gpu}: {detail}{since}");
        // A raised entry is set aside, whatever recovery did with it: the
        // incident is the safeguard's, and says what recovery did.
        let raised = std::cell::RefCell::new(Some(raised).filter(|raised| !raised.is_empty()));
        let finish = |kind: IncidentKind, detail: String, change: &dyn Fn(&mut Journal)| {
            let mut lines = vec![line(&detail)];
            match raised.borrow_mut().take() {
                Some(raised) => {
                    lines.extend(self.aside_at_start(home, entry, raised, &detail, change));
                }
                // What a search left is no news of its own: the search says
                // what happened.
                None if self.search.left_applied(gpu) && kind != IncidentKind::PutBackFailed => {
                    self.record(home, change);
                    self.publish(home, gpu);
                }
                None => {
                    self.incident(home, gpu, kind, detail, change);
                }
            }
            lines
        };
        let close = |kind: IncidentKind, detail: String| {
            finish(kind, detail, &|journal: &mut Journal| {
                journal.close_entry(gpu);
            })
        };
        let unresolved_and = |why: String, written: &str| {
            let detail = format!(
                "{what}, applied earlier, could not be accounted for at start: {why}; {written} \
                 and the journal entry was closed"
            );
            self.profile_at_start(home, entry, ProfileEvent::ReplacedAtStart, REPLACED_ON_TRIAL);
            close(IncidentKind::UnresolvedAtStart, detail)
        };
        let unresolved = |why: String| unresolved_and(why, NOTHING_WRITTEN);
        // An entry that records the platform controller's GPU target from
        // before, whose values are not found in place: the service may have
        // ended between the target's write and the limit's. The target is
        // written back, read back, before the entry is closed; when that
        // fails the entry stays, as for any put-back that fails.
        let target_kept = |found: &str, fault: TargetFault, recorded: u32| {
            let detail = format!(
                "{what}, applied earlier, {found}; the platform controller's GPU target it had \
                 raised could not be put back to {}: {fault}; the journal entry is kept, what was \
                 applied may still be in place, and a revert can be tried again",
                target_show(recorded)
            );
            let mut kept = entry.clone();
            kept.phase = Phase::Applied;
            self.settle(gpu);
            finish(IncidentKind::PutBackFailed, detail, &|journal: &mut Journal| {
                journal.set_entry(kept.clone());
            })
        };
        let unknown = |why: String| {
            let (detail, news) = self.keep_unknown(home, entry, &why);
            let mut lines = vec![line(&detail)];
            // Set aside once, when the entry is first found unknown: the
            // profile is not applied at start while nobody knows.
            if let Some(raised) = raised.borrow_mut().take().filter(|_| news) {
                let done = "nothing was written, and the journal entry is kept until it can be \
                            looked at";
                lines.extend(self.aside_at_start(home, entry, raised, done, |_| {}));
            }
            lines
        };
        let Some(target) = targets.iter().find(|target| target.id == gpu) else {
            return unknown("that GPU was not found".to_owned());
        };
        if entry.pci.zip(target.pci).is_some_and(|(then, now)| then != now) {
            return unresolved("the GPU with that id is now a different model".to_owned());
        }
        let read = target.backend.read_controls(gpu);
        let Agreeing { is, was, it, they } = agreeing_with(&entry.applied);
        match classify(target, &read, entry) {
            Found::Unreadable(why) => unknown(why),
            Found::Other(why) => match target_back(target, entry) {
                Ok(written) => unresolved_and(why, &written),
                Err((fault, recorded)) => {
                    self.profile_at_start(home, entry, ProfileEvent::ReplacedAtStart, REPLACED_ON_TRIAL);
                    let found = format!("could not be accounted for at start: {why}");
                    target_kept(&found, fault, recorded)
                }
            },
            Found::Partly(still, why) => {
                self.profile_at_start(home, entry, ProfileEvent::StillThereAtStart, LEFT_UNWATCHED);
                let lost: Vec<ControlId> =
                    entry.applied.controls().into_iter().filter(|id| !still.contains(id)).collect();
                // Where the power limit is not in place, the controller's
                // target is put right by itself, as for one that is gone.
                let written = if still.contains(&ControlId::PowerLimit) {
                    String::new()
                } else {
                    match target_back(target, entry) {
                        Ok(written) if written == NOTHING_WRITTEN => String::new(),
                        Ok(written) => format!("; {written}"),
                        Err((fault, recorded)) => {
                            let found = format!("could not be accounted for at start: {why}");
                            return target_kept(&found, fault, recorded);
                        }
                    }
                };
                let rest = settled_out(entry, &lost);
                let Agreeing { was, .. } = agreeing_with(&rest.applied);
                let left = describe(&rest.applied);
                let before = plain(&handed_back(&rest.before));
                let start = format!("{what}, applied earlier, could not all be accounted for at start: {why}");
                match put_back(target, &rest.before, rest.platform_target_before_mw) {
                    PutBack::NotNeeded | PutBack::Done => close(
                        IncidentKind::RevertedAtStart,
                        format!("{start}; {left} {was} put back to {before}{written}"),
                    ),
                    PutBack::Failed { failure, settled } => {
                        let mut kept = settled_out(&rest, &settled);
                        kept.phase = Phase::Applied;
                        self.settle(gpu);
                        let detail = format!(
                            "{start}; {left} could not be put back to {before}: {}; {}{written}",
                            failure.naming_the_control(),
                            stays_after(&kept.applied)
                        );
                        finish(IncidentKind::PutBackFailed, detail, &|journal: &mut Journal| {
                            journal.set_entry(kept.clone());
                        })
                    }
                }
            }
            Found::Gone(reads) => {
                self.profile_at_start(home, entry, ProfileEvent::LostAtStart, LOST_ON_TRIAL);
                match target_back(target, entry) {
                    Ok(written) => close(
                        IncidentKind::Lost,
                        format!(
                            "{what}, applied earlier, {is} gone ({reads}): Windows or the driver \
                             restarted; the journal entry was closed as lost and {written}"
                        ),
                    ),
                    Err((fault, recorded)) => {
                        let found = format!("{is} gone ({reads})");
                        target_kept(&found, fault, recorded)
                    }
                }
            }
            Found::StillThere => {
                // The fans are given back to the driver, whatever they held.
                let before = plain(&handed_back(&entry.before));
                let outcome = put_back(target, &entry.before, entry.platform_target_before_mw);
                self.profile_at_start(home, entry, ProfileEvent::StillThereAtStart, LEFT_UNWATCHED);
                match outcome {
                    PutBack::NotNeeded | PutBack::Done => close(
                        IncidentKind::RevertedAtStart,
                        format!(
                            "{what} {was} still applied when the service started, with nobody \
                             watching {it}; {they} {was} put back to {before}"
                        ),
                    ),
                    PutBack::Failed { failure, settled } => {
                        // Still applied, and now watched again: the entry
                        // stays so that a revert can put it back. It stays
                        // for what is not back; what is back is no longer
                        // applied, and the entry stops naming it.
                        let mut kept = settled_out(entry, &settled);
                        kept.phase = Phase::Applied;
                        let detail = if named(&entry.applied).len() > 1 {
                            format!(
                                "{what} were still applied when the service started and could \
                                 not all be put back to {before}: {}; what was not put back ({}) \
                                 stays applied and a revert can be tried again",
                                failure.naming_the_control(),
                                describe(&kept.applied)
                            )
                        } else {
                            format!(
                                "{what} was still applied when the service started and could not \
                                 be put back to {before}: {failure}; it stays applied and a \
                                 revert can be tried again"
                            )
                        };
                        let kind = IncidentKind::PutBackFailed;
                        self.settle(gpu);
                        finish(kind, detail, &|journal: &mut Journal| {
                            journal.set_entry(kept.clone());
                        })
                    }
                }
            }
        }
    }

    /// Keeps an entry whose GPU cannot be looked at, and returns the
    /// sentence about it, and whether this is the first time it was found
    /// so. Nothing is written to hardware and the journal keeps the entry;
    /// the state of the GPU is `unknown` from here on. The incident is
    /// recorded once, however often the look fails.
    fn keep_unknown(&self, home: &Home<'_>, entry: &JournalEntry, why: &str) -> (String, bool) {
        let gpu = &entry.gpu;
        let detail = format!(
            "{}, applied earlier, could not be looked at when the service started: {why}; \
             nothing was written and the journal entry is kept. It is looked at again once the \
             GPU can be read, and putting back what was there before ({}) settles it too",
            describe(&entry.applied),
            plain(&handed_back(&entry.before))
        );
        let kind = IncidentKind::UnknownAtStart;
        let incident = TuningIncident { at_unix_s: unix_now(), kind, detail: detail.clone() };
        let news = self.mark_unknown(gpu, incident.clone());
        if news {
            self.record(home, |journal| journal.set_incident(gpu, incident));
            self.publish(home, gpu);
        }
        (detail, news)
    }

    /// Makes every profile untested again that says it is on trial while no
    /// journal entry names it: the service ended between taking its values
    /// away and writing that down. Returns one log line per such profile.
    fn release_orphans(&self, home: &Home<'_>) -> Vec<String> {
        let Some(journal) = self.journal() else { return Vec::new() };
        let named = |id: &str| journal.entries.iter().any(|e| e.profile.as_deref() == Some(id));
        let orphaned = |p: &Profile| p.state == ProfileState::OnTrial && !named(&p.id);
        let orphans = self.profiles.list().into_iter().filter(orphaned);
        let release = |profile: Profile| {
            self.profiles.note(home, &profile.id, ProfileEvent::PutBack, None, unix_now());
            format!(
                "tuning recovery: the profile `{}` ({}) was on trial and nothing is applied from \
                 it any more; it is untested again",
                profile.name, profile.id
            )
        };
        orphans.map(release).collect()
    }
}
