//! The profile that is in force by what feeds the machine
//! (`docs/ARCHITECTURE.md`, "Milestone 4: a profile for each power source").
//!
//! A profile can be marked for mains, for the battery, or for both. At the
//! service's start the one marked for the supply of that moment is applied
//! ([`super::start_up`]); here is what happens when the supply changes while
//! the service runs.
//!
//! - *When.* The supply has changed once the other one has lasted for
//!   [`SUPPLY_SETTLES_MS`] of the time the machine was awake. A sample that
//!   cannot tell counts for neither.
//! - *What.* The profile marked for the new supply takes the place of all
//!   that is applied, values applied by hand included: these are put back
//!   first, so that the profile is all there is. Where none is marked, a
//!   profile marked for the other supply alone is put back, however it was
//!   applied; anything else stays. So it is where the marked one cannot be
//!   applied.
//! - *How.* Through the one apply, under the boot guard: its record is
//!   written before and settled two minutes after, as for a start-up apply.
//!   A profile whose values were lost while they were watched, without a
//!   sleep or a restart of the adapter in between, is not applied by itself
//!   again in this run of the service, until it is applied by hand.
//! - *It waits* while an operation, a test or a calibration is under way,
//!   while the adapter restarts, and for a GPU that is left alone.

use std::sync::{Mutex, MutexGuard, PoisonError};

use gt_core::{GpuId, IncidentKind, Profile, Supply, TuningSource};

use super::rules;
use super::start_up::{named, CeilingNow, Watched};
use crate::tuning::{describe, Home, Target, Tuning};

/// How long another supply has to last before the profiles follow it, in
/// milliseconds: a plug that is touched is not a machine that goes on
/// battery.
pub(crate) const SUPPLY_SETTLES_MS: u64 = 10_000;

/// Another supply than the one the profiles follow, and since when.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Newer {
    supply: Supply,
    since_ms: u64,
}

/// What is known of the supply, in memory only.
#[derive(Debug, Default)]
struct Mem {
    /// The supply the profiles follow; `None` before the first is known.
    follows: Option<Supply>,
    newer: Option<Newer>,
    /// The GPUs whose profile has not followed yet.
    due: Vec<GpuId>,
    /// The profiles whose values were lost while they were watched.
    lost: Vec<String>,
}

impl Mem {
    /// Takes one reading of the supply, at `now_ms` of the clock that stands
    /// still while the machine sleeps. Whether the profiles have another
    /// supply to follow from now on.
    fn saw(&mut self, supply: Option<Supply>, now_ms: u64) -> bool {
        let Some(supply) = supply else { return false };
        let Some(follows) = self.follows else {
            self.follows = Some(supply);
            return false;
        };
        if supply == follows {
            self.newer = None;
            return false;
        }
        let since_ms = match self.newer {
            Some(newer) if newer.supply == supply => newer.since_ms,
            _ => {
                self.newer = Some(Newer { supply, since_ms: now_ms });
                now_ms
            }
        };
        if now_ms.saturating_sub(since_ms) < SUPPLY_SETTLES_MS {
            return false;
        }
        (self.follows, self.newer) = (Some(supply), None);
        true
    }
}

/// The supply the profiles of one data folder follow, shared by every engine
/// of it.
#[derive(Default)]
pub(crate) struct Switching {
    mem: Mutex<Mem>,
}

impl Switching {
    fn mem(&self) -> MutexGuard<'_, Mem> {
        self.mem.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The start-up apply was made for `supply`: that is what the profiles
    /// follow.
    pub(crate) fn begins_on(&self, supply: Supply) {
        let mut mem = self.mem();
        (mem.follows, mem.newer) = (Some(supply), None);
        mem.due.clear();
    }

    /// The supply the profiles follow; `None` until one is known.
    pub(crate) fn follows(&self) -> Option<Supply> {
        self.mem().follows
    }

    /// Takes one reading of the supply. When it has changed, every one of
    /// `gpus` is due.
    pub(crate) fn saw(&self, supply: Option<Supply>, now_ms: u64, gpus: impl Fn() -> Vec<GpuId>) {
        let mut mem = self.mem();
        if mem.saw(supply, now_ms) {
            mem.due = gpus();
        }
    }

    /// The supply to follow and the GPUs that have not yet; `None` when all
    /// have.
    pub(crate) fn due(&self) -> Option<(Supply, Vec<GpuId>)> {
        let mem = self.mem();
        mem.follows.filter(|_| !mem.due.is_empty()).map(|supply| (supply, mem.due.clone()))
    }

    /// Whether `gpu` has not followed the supply yet.
    pub(crate) fn owes(&self, gpu: &GpuId) -> bool {
        self.mem().due.contains(gpu)
    }

    /// `gpu` has followed `supply`, unless there is another to follow by
    /// now.
    fn followed(&self, gpu: &GpuId, supply: Supply) {
        let mut mem = self.mem();
        if mem.follows == Some(supply) {
            mem.due.retain(|due| due != gpu);
        }
    }

    /// The values of the profile `id` were lost while they were watched.
    pub(crate) fn lost(&self, id: &str) {
        let mut mem = self.mem();
        if !mem.lost.iter().any(|lost| lost == id) {
            mem.lost.push(id.to_owned());
        }
    }

    /// The profile `id` was applied by hand: it may be applied by itself
    /// again.
    pub(crate) fn applied_by_hand(&self, id: &str) {
        self.mem().lost.retain(|lost| lost != id);
    }

    fn was_lost(&self, id: &str) -> bool {
        self.mem().lost.iter().any(|lost| lost == id)
    }
}

/// How the log and an incident name the change.
fn changed(supply: Supply) -> &'static str {
    match supply {
        Supply::Mains => "the machine was plugged in",
        Supply::Battery => "the machine went on battery",
    }
}

impl Tuning {
    /// Has the GPU of `target` follow `supply`, as the module documentation
    /// says. **Writes to hardware.** Returns the lines for the log; `None`
    /// when something is under way that has to end first, and nothing was
    /// done.
    pub(crate) fn follow_supply(
        &self,
        home: &Home<'_>,
        target: Target<'_>,
        supply: Supply,
        session: Option<u64>,
        ceiling_now: CeilingNow<'_>,
    ) -> Option<Vec<String>> {
        let _op = self.try_begin()?;
        if self.validation.under_way() || self.search.under_way() || self.budget.under_way() {
            return None;
        }
        let gpu = target.id.clone();
        let line = self.follow_locked(home, target, supply, session, ceiling_now);
        self.switching.followed(&gpu, supply);
        Some(line.map(|line| format!("profiles for {gpu}: {}, {line}", changed(supply))).into_iter().collect())
    }

    /// [`Tuning::follow_supply`] with the operation held: the end of the
    /// line for the log; `None` when there is nothing to do and to say.
    fn follow_locked(
        &self,
        home: &Home<'_>,
        target: Target<'_>,
        supply: Supply,
        session: Option<u64>,
        ceiling_now: CeilingNow<'_>,
    ) -> Option<String> {
        self.profiles.reload_if_unreadable(home);
        if let Some(unreadable) = self.profiles.unreadable() {
            return Some(format!(
                "and nothing is applied, because the stored profiles cannot be read: {}",
                unreadable.reason
            ));
        }
        let gpu = target.id;
        let list = self.profiles.list();
        let model = target.pci?;
        let state = self.state(gpu);
        let applied = self
            .journal()
            .and_then(|journal| journal.entry(gpu).cloned())
            .filter(|_| state.is_applied());
        // One marked for the other supply alone is not meant to be in force
        // now, whoever applied it.
        let take_away = || {
            let profile = self.profile_of(applied.as_ref()?)?;
            if !profile.automatic.on(supply.other()) || profile.automatic.on(supply) {
                return None;
            }
            Some(match self.revert_locked(home, &target) {
                Ok(_) => format!("{} was put back: it is marked for the other one", named(&profile)),
                Err(error) => format!("{} could not be put back: {error}", named(&profile)),
            })
        };
        let Some(marked) = rules::marked_for(&list, &model, supply) else {
            return take_away().map(|line| format!("and {line}"));
        };
        let whole = |profile: &Profile, applied: &crate::tuning::JournalEntry| {
            profile.id == marked.id && profile.values.controls() == applied.applied.controls()
        };
        if applied.as_ref().is_some_and(|entry| self.profile_of(entry).is_some_and(|p| whole(&p, entry))) {
            return Some(format!("and {} is applied already", named(marked)));
        }
        let refused = |why: &str| {
            let detail = format!("{} was not applied when {}: {why}", named(marked), changed(supply));
            let gone = take_away().map_or_else(String::new, |line| format!("; {line}"));
            self.incident(home, gpu, IncidentKind::SwitchRefused, detail, |_| {});
            Some(format!("and {} is not applied: {why}{gone}", named(marked)))
        };
        if self.switching.was_lost(&marked.id) {
            return refused(
                "its values were lost while they were applied, as after a reset of the graphics \
                 driver; once it is applied by hand it is applied by itself again",
            );
        }
        if state.is_unknown() {
            return refused("what is applied to this GPU is not known");
        }
        let Some(session) = session else {
            return refused("this run of Windows cannot be told from the last one");
        };
        let level = match self.level_for(home, &target, marked, ceiling_now) {
            Ok(level) => level,
            Err(why) => return refused(&why),
        };
        // The profile is to be all there is: an apply on top of other values
        // would leave those it does not name.
        let before = state.applied.as_ref().map(describe);
        if applied.is_some() {
            if let Err(error) = self.revert_locked(home, &target) {
                return Some(format!(
                    "and {} is not applied, because what is applied could not be put back: {error}",
                    named(marked)
                ));
            }
        }
        let source = match supply {
            Supply::Mains => TuningSource::PluggedIn,
            Supply::Battery => TuningSource::OnBattery,
        };
        let watched = Watched {
            source,
            level,
            session,
            refused: IncidentKind::SwitchRefused,
            when: format!("when {}", changed(supply)),
        };
        let line = self.apply_watched(home, target, marked, &watched);
        let replaced = before.map_or_else(String::new, |before| format!(" (applied until then: {before})"));
        Some(format!("and {line}{replaced}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Supply::{Battery, Mains};

    #[test]
    fn the_supply_has_changed_once_the_other_one_has_lasted_ten_seconds() {
        let mut mem = Mem::default();
        // The first that is known is no change.
        assert!(!mem.saw(None, 0) && !mem.saw(Some(Mains), 1_000));
        assert!(!mem.saw(Some(Battery), 2_000) && !mem.saw(Some(Battery), 11_999));
        // A reading that cannot tell counts for neither.
        assert!(!mem.saw(None, 11_999));
        assert!(mem.saw(Some(Battery), 12_000));
        assert_eq!((mem.follows, mem.newer), (Some(Battery), None));
        assert!(!mem.saw(Some(Battery), 90_000));
    }

    #[test]
    fn a_plug_that_is_only_touched_changes_nothing() {
        let mut mem = Mem { follows: Some(Mains), ..Mem::default() };
        for second in 0..60u64 {
            // On battery for five seconds in every six.
            let supply = if second % 6 == 0 { Mains } else { Battery };
            assert!(!mem.saw(Some(supply), second * 1_000), "{second}");
        }
        assert_eq!(mem.follows, Some(Mains));
    }

    #[test]
    fn a_gpu_that_has_followed_one_supply_is_due_again_for_the_next() {
        let switching = Switching::default();
        let gpus = || vec![GpuId::new("g0"), GpuId::new("g1")];
        switching.begins_on(Mains);
        assert_eq!(switching.due(), None);
        switching.saw(Some(Battery), 0, gpus);
        switching.saw(Some(Battery), 10_000, gpus);
        assert_eq!(switching.due(), Some((Battery, gpus())));
        switching.followed(&GpuId::new("g0"), Battery);
        assert_eq!(switching.due(), Some((Battery, vec![GpuId::new("g1")])));
        // Plugged in before the other followed: both follow that.
        switching.saw(Some(Mains), 11_000, gpus);
        switching.saw(Some(Mains), 21_000, gpus);
        switching.followed(&GpuId::new("g1"), Battery);
        assert_eq!(switching.due(), Some((Mains, gpus())));
    }
}
