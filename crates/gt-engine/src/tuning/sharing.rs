//! The power limit the driver lets go of when it shares out the power anew
//! ("What the driver does when the power source changes" in
//! `docs/ARCHITECTURE.md`).
//!
//! Seen on the development laptop (2026-12-22): when it was unplugged or
//! plugged in, and now and again for as long as it ran on battery, the
//! driver let go of the board power policy's own limit. Nothing else an
//! apply can hold was touched: not the V/F curve, the memory clock offset,
//! the temperature limit or the current limits. So a power limit that reads
//! higher than it was applied, and nothing else, is no loss
//!
//! - while the machine runs on battery,
//! - for [`UNSETTLED_MS`] after the supply changed, either way, and
//! - for as long after the GPU was in use again, once it had been left alone
//!   so that Windows could switch it off: its sleep may have taken the limit.
//!
//! The watch then writes it again at its look, and says so once for each
//! change of the supply. On battery one above the factory maximum is left
//! until the machine is on mains again: there the driver's own share of the
//! battery's power is what holds the GPU. One exception keeps the
//! safeguard's rule: a GPU that drew more than that factory maximum right
//! before the machine went on battery may have cut the adapter out, and its
//! limit is set aside like any other that was found gone.
//!
//! In memory only. The time is the clock that stands still while the
//! machine sleeps.

use std::sync::{Mutex, MutexGuard, PoisonError};

use gt_core::{ControlId, ControlReading, GpuId, Partial, Supply, TuningValues};

use super::store::JournalEntry;
use super::target::{plan_for_limit, show, target_now};
use super::watch::{gone, Gone};
use super::write::{current_of, in_place, without, write_with_target, Stopped};
use super::{RaisedValue, Target, Tuning};

/// How long after a change of the supply the driver is given to share the
/// power out anew, in milliseconds. On the development laptop it was done
/// within 17 seconds.
const UNSETTLED_MS: u64 = 30_000;
/// How long after a change of the supply the profiles may still not know
/// that they are to follow it: their ten seconds, and the sampler's pace.
const JUST_CHANGED_MS: u64 = crate::profiles::SUPPLY_SETTLES_MS + 2_000;
/// How long before the machine went on battery a draw still counts as the
/// one under which it did, in milliseconds.
const DREW_MS: u64 = 10_000;
/// How many writes in a row may fail before the limit counts as lost.
const FAILURES: u32 = 3;

/// The highest draw of a GPU within the last [`DREW_MS`] on mains.
#[derive(Debug, Clone)]
struct Drew {
    gpu: GpuId,
    at_ms: u64,
    power_mw: u32,
}

#[derive(Debug, Default)]
struct Mem {
    /// What feeds the machine, as last read; `None` before the first
    /// reading that could tell.
    supply: Option<Supply>,
    /// When that last became another one.
    changed_ms: Option<u64>,
    drew: Vec<Drew>,
    /// What was logged since the last change, for which GPU.
    said: Vec<(GpuId, &'static str)>,
    /// The GPUs whose power limit was left until the machine is on mains.
    left: Vec<GpuId>,
    /// How often in a row the limit of a GPU could not be written.
    failed: Vec<(GpuId, u32)>,
    /// When a GPU that had been left alone was last awake again.
    woke: Vec<(GpuId, u64)>,
}

/// See the module documentation. Shared by every engine of a data folder.
#[derive(Debug, Default)]
pub(crate) struct Sharing {
    mem: Mutex<Mem>,
}

impl Sharing {
    fn mem(&self) -> MutexGuard<'_, Mem> {
        self.mem.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes one reading of the supply; one that cannot tell changes
    /// nothing.
    pub(crate) fn supply(&self, supply: Option<Supply>, now_ms: u64) {
        let Some(supply) = supply else { return };
        let mut mem = self.mem();
        if mem.supply.is_some_and(|before| before != supply) {
            mem.changed_ms = Some(now_ms);
            mem.said.clear();
            mem.failed.clear();
        }
        mem.supply = Some(supply);
    }

    /// Takes one reading of what `gpu` draws. On battery it says nothing
    /// about the adapter and is not kept.
    pub(crate) fn drew(&self, gpu: &GpuId, power_mw: Option<u32>, now_ms: u64) {
        let Some(power_mw) = power_mw else { return };
        let mut mem = self.mem();
        if mem.supply == Some(Supply::Battery) {
            return;
        }
        let new = Drew { gpu: gpu.clone(), at_ms: now_ms, power_mw };
        match mem.drew.iter_mut().find(|drew| &drew.gpu == gpu) {
            None => mem.drew.push(new),
            Some(held) => {
                if power_mw >= held.power_mw || now_ms.saturating_sub(held.at_ms) > DREW_MS {
                    *held = new;
                }
            }
        }
    }

    /// `gpu` had been left alone and is awake again at `now_ms`.
    pub(crate) fn woke(&self, gpu: &GpuId, now_ms: u64) {
        let mut mem = self.mem();
        mem.woke.retain(|(one, _)| one != gpu);
        mem.woke.push((gpu.clone(), now_ms));
    }

    /// Whether the driver may be sharing the power out anew at `now_ms`, or
    /// did while the limit of `gpu` was left.
    pub(crate) fn anew(&self, gpu: &GpuId, now_ms: u64) -> bool {
        let mem = self.mem();
        let just = |at: u64| now_ms.saturating_sub(at) < UNSETTLED_MS;
        mem.supply == Some(Supply::Battery)
            || mem.changed_ms.is_some_and(just)
            || mem.woke.iter().any(|(one, at)| one == gpu && just(*at))
            || mem.left.contains(gpu)
    }

    pub(crate) fn on_battery(&self) -> bool {
        self.mem().supply == Some(Supply::Battery)
    }

    /// Whether the supply changed so short a time before `now_ms` that the
    /// profiles do not follow it yet.
    pub(crate) fn just_changed(&self, now_ms: u64) -> bool {
        let changed = self.mem().changed_ms;
        changed.is_some_and(|at| now_ms.saturating_sub(at) < JUST_CHANGED_MS)
    }

    /// What `gpu` drew at most right before the machine went on battery,
    /// when that was more than `factory_mw`.
    fn cut_out(&self, gpu: &GpuId, factory_mw: i64) -> Option<u32> {
        let mem = self.mem();
        let changed = mem.changed_ms.filter(|_| mem.supply == Some(Supply::Battery))?;
        let drew = mem.drew.iter().find(|drew| &drew.gpu == gpu)?;
        let under_it = changed.saturating_sub(drew.at_ms) <= DREW_MS;
        (under_it && i64::from(drew.power_mw) > factory_mw).then_some(drew.power_mw)
    }

    /// Whether `what` was not said of `gpu` since the supply last changed;
    /// it counts as said from now on.
    pub(crate) fn first(&self, gpu: &GpuId, what: &'static str) -> bool {
        let mut mem = self.mem();
        let new = !mem.said.iter().any(|(one, said)| one == gpu && *said == what);
        if new {
            mem.said.push((gpu.clone(), what));
        }
        new
    }

    fn leave(&self, gpu: &GpuId) {
        let mut mem = self.mem();
        if !mem.left.contains(gpu) {
            mem.left.push(gpu.clone());
        }
    }

    /// The limit of `gpu` was written and read back, or is not looked after
    /// any more.
    pub(super) fn done(&self, gpu: &GpuId) {
        let mut mem = self.mem();
        mem.left.retain(|one| one != gpu);
        mem.failed.retain(|(one, _)| one != gpu);
    }

    /// The limit of `gpu` could not be written: how often in a row by now.
    fn not_written(&self, gpu: &GpuId) -> u32 {
        let mut mem = self.mem();
        if let Some((_, count)) = mem.failed.iter_mut().find(|(one, _)| one == gpu) {
            *count += 1;
            return *count;
        }
        mem.failed.push((gpu.clone(), 1));
        1
    }
}

/// Whether `found` is a power limit that reads higher in `read` than
/// `applied` holds, and nothing else. A driver that holds no limit of its
/// own reads as the highest there is; a lower one was set by somebody. Pure.
pub(super) fn limit_let_go(
    found: &Gone,
    read: &Partial<Vec<ControlReading>>,
    applied: &TuningValues,
) -> bool {
    let wanted = applied.power_limit_mw.map(i64::from);
    found.only(ControlId::PowerLimit)
        && wanted.is_some_and(|wanted| {
            current_of(read, ControlId::PowerLimit).is_ok_and(|now| now > wanted)
        })
}

impl Tuning {
    /// The clock of this module.
    pub(crate) fn awake_ms(&self) -> u64 {
        self.validation.now().awake_ms
    }

    /// The raised power limit applied to `gpu`, if there is one.
    fn raised_limit(&self, gpu: &GpuId) -> Option<RaisedValue> {
        self.raised_now(gpu).into_iter().find(|raised| raised.control == ControlId::PowerLimit)
    }

    /// Why a power limit above the factory maximum on `gpu` that the driver
    /// let go of is set aside all the same, as the end of a sentence: the
    /// GPU drew more than that maximum when the machine went on battery.
    pub(super) fn cut_out(&self, gpu: &GpuId) -> Option<String> {
        let raised = self.raised_limit(gpu)?;
        let drew = self.sharing.cut_out(gpu, raised.factory_max)?;
        Some(format!(
            "; the machine went on battery while the GPU drew {}, more than the power limit's \
             factory maximum of {}, as it does when the adapter cuts out under the load",
            show(drew),
            ControlId::PowerLimit.unit().format(raised.factory_max)
        ))
    }

    /// Writes the power limit of `entry` again, which the driver let go of
    /// ([`limit_let_go`]). **Writes to hardware**, through the same write
    /// and read-back as an apply: for one above the factory maximum the
    /// platform controller's GPU target first. The journal holds the value
    /// already and is not changed. One above the factory maximum is left
    /// while the machine runs on battery, and nothing is written.
    ///
    /// Returns the lines for the log, or `None` when it could not be written
    /// [`FAILURES`] times in a row: it is then lost like any other value.
    /// The caller holds the operation.
    pub(super) fn limit_again(&self, target: &Target<'_>, entry: &JournalEntry) -> Option<Vec<String>> {
        let gpu = target.id;
        let limit = entry.applied.power_limit_mw?;
        let what = format!("the power limit of {} on GPU {gpu}", show(limit));
        let raised = self.raised_limit(gpu);
        if raised.is_some() && self.sharing.on_battery() {
            self.sharing.leave(gpu);
            let line = format!(
                "tuning: the driver let go of {what}, which is above the factory maximum; on \
                 battery it shares out the power itself, and the limit is written again on mains"
            );
            return Some(self.sharing.first(gpu, "left").then_some(line).into_iter().collect());
        }
        let first = raised.and_then(|raised| {
            let factory = u32::try_from(raised.factory_max).ok()?;
            let now = target_now(target.backend, gpu).ok();
            plan_for_limit(limit, factory, entry.platform_target_before_mw, now).write
        });
        match write_with_target(target, &entry.applied.only(ControlId::PowerLimit), first) {
            Ok(_) => {
                self.sharing.done(gpu);
                let line = format!(
                    "tuning: the driver let go of {what}, as it does when the power source changes, \
                     on battery and when the GPU sleeps, and it was written again"
                );
                Some(self.sharing.first(gpu, "again").then_some(line).into_iter().collect())
            }
            Err(Stopped { failure, .. }) => {
                let count = self.sharing.not_written(gpu);
                let line = format!(
                    "tuning: the driver let go of {what}, and it could not be written again: \
                     {failure} (failure {count} of {FAILURES} in a row)"
                );
                (count < FAILURES).then(|| vec![line])
            }
        }
    }

    /// Whether `values`, applied to the GPU of `target`, are in place but
    /// for a power limit that the driver let go of and the watch writes
    /// again. Reads only.
    pub(crate) fn only_let_go(&self, target: &Target<'_>, values: &TuningValues) -> bool {
        let commanded = self.commanded_for(target.id, values);
        let read = target.backend.read_controls(target.id);
        let found = gone(target, &read, values, commanded);
        limit_let_go(&found, &read, values)
            && self.sharing.anew(target.id, self.awake_ms())
            && in_place(target, &without(values, &[ControlId::PowerLimit]), commanded).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Supply::{Battery, Mains};

    #[test]
    fn the_driver_may_share_out_anew_on_battery_and_for_half_a_minute_after_a_change() {
        let (sharing, gpu) = (Sharing::default(), GpuId::new("g0"));
        // The first reading is no change, and one that cannot tell is none.
        sharing.supply(Some(Mains), 0);
        sharing.supply(None, 500);
        assert!(!sharing.anew(&gpu, 1_000));
        sharing.supply(Some(Battery), 2_000);
        assert!(sharing.anew(&gpu, 900_000), "as long as it runs on battery");
        sharing.supply(Some(Mains), 1_000_000);
        assert!(sharing.anew(&gpu, 1_029_999));
        assert!(!sharing.anew(&gpu, 1_030_000));
        // A limit that was left is owed, however long ago the change was.
        sharing.leave(&gpu);
        assert!(sharing.anew(&gpu, 9_000_000) && !sharing.anew(&GpuId::new("g1"), 9_000_000));
        sharing.done(&gpu);
        assert!(!sharing.anew(&gpu, 9_000_000));
        // Nor is one a loss that a sleep of its GPU may have taken.
        sharing.woke(&gpu, 9_500_000);
        assert!(sharing.anew(&gpu, 9_529_999) && !sharing.anew(&gpu, 9_530_000));
        assert!(!sharing.anew(&GpuId::new("g1"), 9_500_000));
    }

    #[test]
    fn a_draw_above_the_factory_maximum_counts_only_right_before_the_battery() {
        let gpu = GpuId::new("g0");
        let went = |drew: &[(u64, u32)], at: u64| {
            let sharing = Sharing::default();
            sharing.supply(Some(Mains), 0);
            for &(ms, mw) in drew {
                sharing.drew(&gpu, Some(mw), ms);
            }
            sharing.supply(Some(Battery), at);
            // What it draws on battery says nothing.
            sharing.drew(&gpu, Some(300_000), at + 1_000);
            sharing.cut_out(&gpu, 175_000)
        };
        assert_eq!(went(&[(1_000, 190_000), (2_000, 40_000)], 3_000), Some(190_000));
        assert_eq!(went(&[(1_000, 175_000)], 2_000), None, "not above it");
        assert_eq!(went(&[(1_000, 190_000)], 12_000), None, "too long ago");
        assert_eq!(went(&[(1_000, 190_000), (12_000, 60_000)], 13_000), None, "replaced by then");
        // On mains there is nothing that cut out.
        let sharing = Sharing::default();
        sharing.supply(Some(Mains), 0);
        sharing.drew(&gpu, Some(190_000), 1_000);
        assert_eq!(sharing.cut_out(&gpu, 175_000), None);
    }

    #[test]
    fn a_thing_is_said_once_for_each_change_of_the_supply() {
        let (sharing, gpu) = (Sharing::default(), GpuId::new("g0"));
        sharing.supply(Some(Mains), 0);
        assert!(sharing.first(&gpu, "again") && sharing.first(&gpu, "left"));
        assert!(!sharing.first(&gpu, "again") && sharing.first(&GpuId::new("g1"), "again"));
        sharing.supply(Some(Battery), 1_000);
        assert!(sharing.first(&gpu, "again"));
    }
}
