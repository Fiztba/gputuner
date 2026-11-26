//! The safeguard: what switches a limit above its control's factory maximum
//! off when it may be causing trouble ("The safeguard" under "The
//! power-ceiling override" in `docs/ARCHITECTURE.md`, and slice 6, part
//! (b)).
//!
//! "A raised limit" is an applied value above its control's factory
//! maximum; "a raised entry" a tuning journal entry that holds one. The apply
//! records which values of an entry lay above their factory maximum, in the
//! journal itself and in the same write as the entry
//! ([`super::store::Journal::raised_of`]), so that the safeguard knows a
//! raised entry from memory, at every sample and at the next start, without
//! reading anything.
//!
//! One function decides and carries out "set aside" for every case
//! ([`Tuning::set_aside`]):
//!
//! 1. where the raised limit is still applied, it is put back at once by the
//!    ordinary put-back, the platform controller's GPU target first;
//! 2. when the entry came from a profile, that profile becomes `suspect` and
//!    loses its start mark, so that no start applies it again;
//! 3. an incident `set_aside` is recorded, whose detail says what was seen
//!    and what was done;
//! 4. the lines for the log are returned.
//!
//! The cases, each in the code it belongs to: a raised entry found at the
//! service's start (`recover`), the watch that drops a raised entry
//! (`watch`), the boot guard (`crate::profiles`), and the hardware power
//! brake or thermal slowdown ([`Tuning::brake_sample`], here), whose count
//! is the pure [`brake_count`], and the battery's part
//! ([`Tuning::battery_aside`], here): the adapter budget's drain guard had
//! proof that the battery helps on mains while the CPU's cap stood at its
//! floor already, so that the raise is the one thing left that can give
//! way. An apply at or below the factory maximum is never set aside.

use std::sync::{Mutex, PoisonError};

use gt_core::{GpuId, IncidentKind, LimiterReason, LimiterReasons};

use super::above::AboveMax;
use super::recover::plain;
use super::store::{Journal, Phase, RaisedValue};
use super::{Home, Target, Tuning};

/// How many samples in a row that report a hardware power brake or a
/// hardware thermal slowdown set a raised limit aside. A setting once testing
/// has chosen it; five until then (the contract's slice 6, part (b)).
pub const BRAKE_SAMPLES: u32 = 5;

/// What the start of a profile's reason says when the safeguard has set its
/// limit above the factory maximum aside; the rest of the reason says what
/// was seen.
pub const SET_ASIDE_PROFILE: &str = "the safeguard set this profile's limit above the factory \
    maximum aside, because it may have been causing trouble, and it is not applied at start \
    again until it has been applied and kept again by hand, as an elevated administrator";

/// What one sample says about the hardware brakes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrakeSample {
    /// Its limiter reasons include the hardware power brake or the hardware
    /// thermal slowdown.
    Braking,
    /// Its limiter reasons include neither.
    Clean,
    /// Its limiter reasons could not be read.
    Unreadable,
}

impl BrakeSample {
    /// What the limiter reasons of one sample say: `None` is a sample whose
    /// reasons could not be read. Pure.
    pub fn of(reasons: Option<&LimiterReasons>) -> Self {
        match reasons {
            None => Self::Unreadable,
            Some(reasons)
                if reasons.contains(LimiterReason::PowerBrake)
                    || reasons.contains(LimiterReason::ThermalHardware) =>
            {
                Self::Braking
            }
            Some(_) => Self::Clean,
        }
    }
}

/// The count of samples in a row that report a hardware brake on one GPU,
/// after `sample`, from `count` before it, and whether the raised limit is to
/// be set aside now. Pure.
///
/// - Without a raised limit applied (`raised` false) nothing is counted.
/// - A braking sample counts one more; the [`BRAKE_SAMPLES`]th in a row sets
///   the limit aside, and the count starts again from nothing.
/// - A clean sample, or one that could not be read, starts the count again.
pub fn brake_count(count: u32, sample: BrakeSample, raised: bool) -> (u32, bool) {
    if !raised || sample != BrakeSample::Braking {
        return (0, false);
    }
    let count = count.saturating_add(1);
    if count >= BRAKE_SAMPLES {
        (0, true)
    } else {
        (count, false)
    }
}

/// The counts of braking samples, per GPU, kept in memory.
#[derive(Default)]
pub(crate) struct Brakes {
    counts: Mutex<Vec<(GpuId, u32)>>,
}

impl Brakes {
    /// Counts `sample` for `gpu` and says whether its raised limit is to be
    /// set aside now ([`brake_count`]).
    fn count(&self, gpu: &GpuId, sample: BrakeSample, raised: bool) -> bool {
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        let before = counts.iter().find(|(one, _)| one == gpu).map_or(0, |(_, count)| *count);
        let (after, set_aside) = brake_count(before, sample, raised);
        counts.retain(|(one, _)| one != gpu);
        if after > 0 {
            counts.push((gpu.clone(), after));
        }
        set_aside
    }

    /// The count of `gpu` now; for the tests.
    #[cfg(test)]
    pub(crate) fn of(&self, gpu: &GpuId) -> u32 {
        let counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        counts.iter().find(|(one, _)| one == gpu).map_or(0, |(_, count)| *count)
    }
}

/// The raised values of an entry as words: `the power limit of 180.0 W,
/// above its factory maximum of 175.0 W`.
pub(crate) fn raised_words(raised: &[RaisedValue]) -> String {
    let words = |value: &RaisedValue| {
        AboveMax { id: value.control, value: value.value, max: Some(value.factory_max) }.words()
    };
    let parts: Vec<String> = raised.iter().map(words).collect();
    if parts.is_empty() {
        "a limit above the factory maximum".to_owned()
    } else {
        parts.join(", and ")
    }
}

/// What sets a raised limit aside, and on which GPU.
pub(crate) struct Aside {
    /// The GPU.
    pub gpu: GpuId,
    /// The raised values, as the journal recorded them.
    pub raised: Vec<RaisedValue>,
    /// The profile the raised limit came from, when it came from one.
    pub profile: Option<String>,
    /// What was seen, as the end of a sentence: `the GPU reported ...`.
    pub seen: String,
}

/// What was done to the hardware for a set aside.
pub(crate) enum Done {
    /// The set aside puts back what is still applied, now.
    PutBackNow,
    /// The caller has already done what there was to do; the sentence says
    /// what.
    Already(String),
}

impl Tuning {
    /// The values above their factory maximum that the entry applied to
    /// `gpu` holds now, as the journal recorded them; empty when nothing is
    /// applied there, the entry holds none, or what is applied is not known.
    /// From memory: no file and no hardware is read.
    pub(crate) fn raised_now(&self, gpu: &GpuId) -> Vec<RaisedValue> {
        let mem = self.mem();
        let Ok(journal) = &mem.journal else { return Vec::new() };
        let applied = journal.entry(gpu).is_some_and(|entry| entry.phase == Phase::Applied);
        if !applied || mem.unknown_because(gpu).is_some() {
            return Vec::new();
        }
        journal.raised_of(gpu)
    }

    /// Sets a raised limit aside (see the module documentation), and
    /// returns the lines for the log. **Writes to hardware** with
    /// [`Done::PutBackNow`], where the entry of the GPU is still in the
    /// journal: the whole apply is put back, as a revert puts it back, the
    /// platform controller's GPU target first. `change` is made to the
    /// journal in the same write as the incident: what the caller did with
    /// the entry. The caller holds the operation ([`Tuning::begin`]).
    pub(crate) fn set_aside(
        &self,
        home: &Home<'_>,
        target: Option<&Target<'_>>,
        aside: Aside,
        done: Done,
        change: impl FnOnce(&mut Journal),
    ) -> Vec<String> {
        let gpu = &aside.gpu;
        let done = match done {
            Done::Already(text) => text,
            Done::PutBackNow => self.put_back_aside(home, target, gpu),
        };
        let profile = match &aside.profile {
            Some(id) => self.profile_aside(home, id, &aside.seen),
            None => "it was applied by hand, not from a profile".to_owned(),
        };
        // `the power limit of 190.0 W, above its factory maximum of 175.0 W,
        // was set aside`: the words end in a clause that a comma closes.
        let comma = if aside.raised.is_empty() { "" } else { "," };
        let detail = format!(
            "{}{comma} was set aside: {}; {done}; {profile}",
            raised_words(&aside.raised),
            aside.seen
        );
        self.incident(home, gpu, IncidentKind::SetAside, detail.clone(), change);
        vec![format!("safeguard for {gpu}: {detail}")]
    }

    /// Puts back what is applied to `gpu` for a set aside, and says what
    /// came of it. **Writes to hardware** when the entry is still there.
    fn put_back_aside(&self, home: &Home<'_>, target: Option<&Target<'_>>, gpu: &GpuId) -> String {
        let still = self.journal().is_some_and(|journal| journal.entry(gpu).is_some());
        if !still {
            return "nothing of it was still applied, so nothing was written".to_owned();
        }
        let Some(target) = target else {
            return "it could not be put back, because the GPU is not there to be written; it is \
                    looked at again when the service starts next"
                .to_owned();
        };
        match self.revert_locked(home, target) {
            Ok(reverted) if reverted.restored.is_empty() => {
                "nothing of it was still applied, so nothing was written".to_owned()
            }
            Ok(reverted) => format!(
                "what was applied was put back at once, to {}",
                plain(&reverted.restored)
            ),
            Err(error) => format!(
                "it could not be put back ({error}), and it may still be in place; the put-back \
                 is tried again the next time the safeguard looks"
            ),
        }
    }

    /// Makes the profile `id` suspect and takes its start mark away, for a
    /// set aside, and says so.
    fn profile_aside(&self, home: &Home<'_>, id: &str, seen: &str) -> String {
        let why = format!("{SET_ASIDE_PROFILE} ({seen})");
        let noted = self.profiles.set_aside(home, id, why);
        match self.profiles.get(id) {
            Some(profile) if noted.saved => format!(
                "the profile `{}` ({}) is suspect and is not applied at start again until it has \
                 been applied and kept again by hand, as an elevated administrator",
                profile.name, profile.id
            ),
            Some(profile) => format!(
                "the profile `{}` ({}) is suspect and is not applied at start again in this run, \
                 but its new state could not be stored",
                profile.name, profile.id
            ),
            None => format!("the profile {id} it came from is no longer stored"),
        }
    }

    /// The battery's part of the safeguard: sets the raised limit of every
    /// GPU that has one applied aside, because the adapter budget's drain
    /// guard saw `seen` (the end of a sentence). **Writes to hardware**
    /// then, through [`Tuning::set_aside`]: the limit is put back at once.
    /// Returns the lines for the log; none where no raised limit is
    /// applied, which costs one look at memory for each GPU.
    pub(crate) fn battery_aside(&self, home: &Home<'_>, targets: &[Target<'_>], seen: &str) -> Vec<String> {
        let mut lines = Vec::new();
        for target in targets {
            let gpu = target.id;
            if self.raised_now(gpu).is_empty() {
                continue;
            }
            let _op = self.begin();
            // Looked at again with the operation held: a revert may have
            // come in between.
            let raised = self.raised_now(gpu);
            let journal = self.journal().unwrap_or_default();
            let Some(entry) = journal.entry(gpu).filter(|_| !raised.is_empty()) else {
                continue;
            };
            let aside = Aside {
                gpu: gpu.clone(),
                raised,
                profile: self.profile_of(entry).map(|profile| profile.id),
                seen: seen.to_owned(),
            };
            lines.extend(self.set_aside(home, Some(target), aside, Done::PutBackNow, |_| {}));
        }
        lines
    }

    /// Counts one sample's limiter reasons for `gpu` (`None`: they could not
    /// be read), and sets the raised limit applied there aside once
    /// [`BRAKE_SAMPLES`] samples in a row report a hardware power brake or a
    /// hardware thermal slowdown. **Writes to hardware** then, through
    /// [`Tuning::set_aside`]. Returns the lines for the log; none while
    /// nothing is to be done. Without a raised limit applied it costs one
    /// look at memory and counts nothing.
    pub(crate) fn brake_sample(
        &self,
        home: &Home<'_>,
        targets: &[Target<'_>],
        gpu: &GpuId,
        reasons: Option<&LimiterReasons>,
    ) -> Vec<String> {
        let raised = !self.raised_now(gpu).is_empty();
        if !self.brakes.count(gpu, BrakeSample::of(reasons), raised) {
            return Vec::new();
        }
        let _op = self.begin();
        // Looked at again with the operation held: a revert may have come
        // in between.
        let raised = self.raised_now(gpu);
        let journal = self.journal().unwrap_or_default();
        let Some(entry) = journal.entry(gpu).filter(|_| !raised.is_empty()) else {
            return Vec::new();
        };
        let aside = Aside {
            gpu: gpu.clone(),
            raised,
            profile: self.profile_of(entry).map(|profile| profile.id),
            seen: format!(
                "the GPU reported a hardware power brake or a hardware thermal slowdown in \
                 {BRAKE_SAMPLES} samples in a row"
            ),
        };
        let target = targets.iter().find(|target| target.id == gpu);
        self.set_aside(home, target, aside, Done::PutBackNow, |_| {})
    }
}

#[cfg(test)]
#[path = "safeguard_tests.rs"]
mod tests;
