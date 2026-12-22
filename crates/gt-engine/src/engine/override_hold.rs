//! The hold, carried out: [`Engine::hold_ceilings`]. **Writes to
//! hardware**: the `power_limit` control, through the GPU's backend, at the
//! factory maximum of the board power and never above it; and, before it,
//! **the platform controller's GPU target** when it reads above that
//! maximum, written back down to it and never raised. The decision is
//! [`crate::ceiling::hold`]'s; this module reads what it needs, writes,
//! reads back, counts the failures and logs.
//!
//! The hold is not an apply: nothing is journalled in the tuning journal,
//! what is applied stays as it is, a revert does not undo it, and the
//! control is not recorded as confirmed or made read-only because of it.

use std::path::Path;

use gt_core::{ControlId, GpuBackend, PowerMap, TuningValues};
use gt_platform::secure_dir::Trust;

use super::override_after::on;
use super::{Engine, EngineGpu};
use crate::ceiling::state;
use gt_core::{OverrideStatus, PowerPolicyRole};
use crate::ceiling::hold::{before_map, ceiling_in_force, decide_hold, Hold, HoldInputs};
use crate::ceiling::journal::{self, Closing};
use crate::ceiling::{Held, HOLD_FAILURES, NO_IMAGE};
use crate::tuning::target::{show, target_now, write_target};

/// A power value as text, in the unit people use: `175.0 W`.
fn watts(mw: i64) -> String {
    ControlId::PowerLimit.unit().format(mw)
}

/// What the `power_limit` control of `found` reads now, in milliwatts, or
/// why it could not be read. Reads only.
fn power_limit_now(found: &EngineGpu) -> Result<i64, String> {
    let read = found.backend.read_controls(&found.identity.id);
    let reading = read.value.iter().find(|reading| reading.id == ControlId::PowerLimit);
    match reading.and_then(|reading| reading.current) {
        Some(mw) => Ok(mw),
        None => {
            let error = read.error_for(ControlId::PowerLimit.as_str());
            let error = error.or_else(|| read.errors.first().map(|item| &item.error));
            Err(error.map_or_else(
                || "could not be read (the driver returned no value)".to_owned(),
                |error| format!("could not be read ({error})"),
            ))
        }
    }
}

/// The `total_board_power` maximum the driver of `found` reports now, in
/// milliwatts; `None` when it cannot be read. Reads only.
fn board_max_now(found: &EngineGpu) -> Option<u32> {
    let power = found.backend.read_power(&found.identity.id);
    let board = power.value.policies.iter().find(|p| p.role == PowerPolicyRole::TotalBoardPower);
    board.and_then(|board| board.max_raw)
}

impl Engine {
    /// The map of the firmware image held for `found`, built now, or why
    /// there is none. Read-only: it reads the image and asks the backend.
    fn hold_map(&self, found: &EngineGpu) -> Result<PowerMap, String> {
        let backend: &dyn GpuBackend = found.backend.as_ref();
        match self.images.held(self.store.as_ref(), found.identity.pci.as_ref()) {
            Held::None => Err(NO_IMAGE.to_owned()),
            Held::NotUsed(why) => Err(why),
            Held::Image { bytes, .. } => {
                backend.build_power_map(&found.identity.id, &bytes).map_err(|error| {
                    let why = error.to_string();
                    if why.trim().is_empty() {
                        "the GPU's backend built no map and gave no reason".to_owned()
                    } else {
                        why
                    }
                })
            }
        }
    }

    /// The hold: for every GPU of this engine with a ceiling of this app's
    /// in force, keeps the power limit at the factory maximum of the board
    /// power ([`crate::ceiling::hold`] decides). **Writes to hardware**: the
    /// `power_limit` control, at that maximum and never above it, and reads
    /// it back; first, where the platform controller's GPU target reads
    /// above that maximum, the target, written back to it and read back
    /// (that write clears the policy's own limit, which is then written in
    /// the same look). Returns the lines for the service log; none when
    /// nothing needed writing and nothing failed.
    ///
    /// To be called by the service at its start, once the GPU's backend has
    /// answered and the decisions at start are made, and at every tick of
    /// the watch. Runs while no apply, revert or other change of tuning is
    /// in progress, and while no apply, removal or keep of an override is.
    ///
    /// - A write that reads back resets the count of failures, and so does
    ///   a power limit that reads at or below the factory maximum.
    /// - A write that fails or does not read back, a hold that cannot run
    ///   (no map; what is applied is not known): logged, and tried again at
    ///   the next call. The [`HOLD_FAILURES`]th in a row has the override
    ///   removed: its values are deleted journal-first, as every deletion
    ///   at start is, and the journal is closed as `unexpected`, with the
    ///   failure as the reason; the `override` event then goes to the
    ///   engine's listeners with the state afterwards.
    /// - Nothing is journalled in the tuning journal, and what is applied
    ///   stays as it is: the factory maximum is what an apply then finds
    ///   there and records as "before".
    ///
    /// Nothing is done by an engine that may not write its folder.
    pub fn hold_ceilings(&self) -> Vec<String> {
        // A closed engine holds nothing: a hold that cannot be written
        // while the adapter restarts is no failure.
        if self.is_closed() {
            return Vec::new();
        }
        let Ok((dir, trust)) = self.override_home() else { return Vec::new() };
        let mut lines = Vec::new();
        for found in &self.gpus {
            // One that is left alone is held when it is awake again.
            if !self.gpu_state(&found.identity.id).may_be_asked() {
                continue;
            }
            let _op = self.tuning.begin();
            let _one = journal::lock();
            lines.extend(self.hold_on(dir, trust, found));
        }
        lines
    }

    /// The hold on `found`, with both locks held.
    fn hold_on(&self, dir: &Path, trust: &Trust, found: &EngineGpu) -> Vec<String> {
        let gpu = &found.identity.id;
        let watched = &self.tuning.overrides;
        // A journal that cannot be read: nothing is written until that is
        // sorted out.
        let Ok(entry) = journal::load(dir, trust, gpu) else { return Vec::new() };
        let backend: &dyn GpuBackend = found.backend.as_ref();
        // Only a journal of ceilings that raised the board power maximum
        // can be held; the rest is read only for it.
        let raises = entry.as_ref().is_some_and(|e| !e.proof && e.board_max_written().is_some());
        let mut key_unread = false;
        let (status, driver_max_mw) = match &entry {
            Some(open) if raises => {
                // A journal closed as removed externally is judged against
                // the real key too: a value of it still there as written is
                // loaded by the driver at every start.
                let key = match open.is_written() || open.closed_removed_externally() {
                    true => backend.read_override_values(gpu).map_err(|error| error.to_string()),
                    false => Ok(Vec::new()),
                };
                let judged = state::judge(&Ok(Some(open.clone())), &key, (self.boot_session)());
                // A key that cannot be read shows neither that this app's
                // values are there nor that they are gone (the status is
                // then `unknown`, or `none` for a journal closed as
                // removed externally). The hold is tied to what the driver
                // reports: it then goes by that alone, as in
                // `removed_externally`, where only the maximum this app
                // wrote counts. Until 2026-12-02 nothing was held for as
                // long as the key could not be read.
                let unseen = matches!(judged.status, OverrideStatus::Unknown | OverrideStatus::None);
                key_unread = key.is_err() && unseen;
                let status = match key_unread {
                    true => OverrideStatus::RemovedExternally,
                    false => judged.status,
                };
                (status, board_max_now(found))
            }
            _ => (OverrideStatus::None, None),
        };
        if ceiling_in_force(entry.as_ref(), status, driver_max_mw).is_err() {
            watched.hold_cleared(gpu);
            return Vec::new();
        }
        let applied = self.tuning.state(gpu);
        let mut inputs = HoldInputs {
            journal: entry.as_ref(),
            status,
            driver_max_mw,
            applied: &applied,
            reading_mw: power_limit_now(found),
            target_mw: None,
        };
        let hold = match before_map(&inputs) {
            Some(decided) => decided,
            None => {
                // Only now: nothing is applied, and the GPU answers.
                inputs.target_mw = target_now(backend, gpu).ok();
                decide_hold(&inputs, self.hold_map(found).as_ref().map_err(Clone::clone))
            }
        };
        let mut lines = Vec::new();
        let Some((failure, why)) = self.carry_out(found, hold, &mut lines) else {
            return lines;
        };
        let count = watched.hold_failed(gpu);
        if count < HOLD_FAILURES {
            lines.push(format!(
                "{failure}; it is tried again at the next tick (failure {count} of {HOLD_FAILURES} \
                 in a row)"
            ));
            return lines;
        }
        watched.hold_cleared(gpu);
        lines.push(format!("{failure} (failure {count} of {HOLD_FAILURES} in a row)"));
        let Some(entry) = entry else { return lines };
        if key_unread {
            // Nothing can be deleted from a key that cannot be read, and
            // what it holds is not known.
            lines.push(format!(
                "{}: the driver key cannot be read, so it is not known whether the values \
                 GPUTuner wrote are still in it, and the driver holds the raise; nothing is \
                 deleted while that is so, and the hold is tried again at every tick",
                on(gpu)
            ));
            return lines;
        }
        if status == OverrideStatus::RemovedExternally && !entry.is_written() {
            // Closed as removed externally, with values of it still in the
            // key: the service does not delete them by itself (the owner's
            // rule for that state); the user's Remove does.
            lines.push(format!(
                "{}: what is left of the values GPUTuner wrote is still in the driver key, and the \
                 driver holds the raise; the service does not delete them by itself in this \
                 state: Remove the override, then restart Windows or reload the driver",
                on(gpu)
            ));
            return lines;
        }
        if !entry.is_written() {
            // Removed already: the driver holds the raise until it next
            // loads, and there is nothing left in the key to delete.
            lines.push(format!(
                "{}: GPUTuner's values are already deleted, and the driver still holds the raise \
                 until it next loads; a restart of Windows or a reload of the driver takes it \
                 away",
                on(gpu)
            ));
            return lines;
        }
        let reason = format!(
            "the power limit could not be held at the factory maximum {HOLD_FAILURES} times in a \
             row (the last time: {why}), and a ceiling GPUTuner cannot hold down is not left in \
             force"
        );
        let before = self.override_view(found).state;
        lines.extend(self.delete_and_close(dir, trust, Some(found), entry, Closing::Unexpected, &reason));
        self.override_after(found, &before);
        lines
    }

    /// Carries out `hold` on `found`. **Writes to hardware** (and to the
    /// platform controller) as `hold` says. Adds the lines of what was
    /// written and read back to `lines`. Returns what failed, as the
    /// sentence for the log and the bare reason, or `None` when nothing
    /// failed; the count of failures is cleared then, except while the hold
    /// waits.
    fn carry_out(
        &self,
        found: &EngineGpu,
        hold: Hold,
        lines: &mut Vec<String>,
    ) -> Option<(String, String)> {
        let gpu = &found.identity.id;
        let watched = &self.tuning.overrides;
        match hold {
            Hold::NoCeiling(_) | Hold::Held { .. } => {
                watched.hold_cleared(gpu);
                None
            }
            Hold::Waits(_) => None,
            Hold::Cannot(why) => Some((
                format!("{}: the power limit cannot be held at the factory maximum: {why}", on(gpu)),
                why,
            )),
            Hold::Target { target_mw, factory_mw } => {
                let (read, factory) = (show(target_mw), show(factory_mw));
                let backend: &dyn GpuBackend = found.backend.as_ref();
                if let Err(fault) = write_target(backend, gpu, factory_mw) {
                    let why = fault.to_string();
                    return Some((
                        format!(
                            "{}: the platform controller's GPU target read {read}, above the \
                             factory maximum of {factory}, and could not be written back to it: \
                             {why}",
                            on(gpu)
                        ),
                        why,
                    ));
                }
                lines.push(format!(
                    "{}: the platform controller's GPU target read {read}, above the factory \
                     maximum of {factory}, while a power ceiling of GPUTuner's is in force and no \
                     power limit is applied; it was written at {factory} and reads back so",
                    on(gpu)
                ));
                // The target's write clears the policy's own limit: the
                // power limit is held in the same look, from a fresh read.
                let after = match power_limit_now(found) {
                    Ok(reading_mw) if reading_mw <= i64::from(factory_mw) => {
                        Hold::Held { reading_mw, factory_mw }
                    }
                    Ok(reading_mw) => Hold::Write { reading_mw, factory_mw },
                    Err(why) => {
                        let why = format!("after the GPU target was written, its power limit {why}");
                        Hold::Cannot(why)
                    }
                };
                self.carry_out(found, after, lines)
            }
            Hold::Write { reading_mw, factory_mw } => {
                let (read, factory) = (watts(reading_mw), watts(i64::from(factory_mw)));
                match self.hold_write(found, factory_mw) {
                    Ok(()) => {
                        watched.hold_cleared(gpu);
                        // On battery, and after a change of the supply, the
                        // driver lets go of it again and again: said once.
                        let sharing = &self.tuning.sharing;
                        if sharing.anew(gpu, self.tuning.awake_ms()) && !sharing.first(gpu, "hold") {
                            return None;
                        }
                        lines.push(format!(
                            "{}: the power limit read {read}, above the factory maximum of \
                             {factory}, while a power ceiling of GPUTuner's is in force and no \
                             power limit is applied; it was written at {factory} and reads back so",
                            on(gpu)
                        ));
                        None
                    }
                    Err(why) => Some((
                        format!(
                            "{}: the power limit read {read}, above the factory maximum of \
                             {factory}, and could not be held there: {why}",
                            on(gpu)
                        ),
                        why,
                    )),
                }
            }
        }
    }

    /// Writes the power limit of `found` at `factory_mw` and reads it back.
    /// **Writes to hardware.** `Err` says what went wrong.
    fn hold_write(&self, found: &EngineGpu, factory_mw: u32) -> Result<(), String> {
        let gpu = &found.identity.id;
        let values = TuningValues { power_limit_mw: Some(factory_mw), ..TuningValues::default() };
        found
            .backend
            .write_control(gpu, &values)
            .map_err(|error| format!("the driver did not accept the write ({error})"))?;
        match power_limit_now(found) {
            Ok(now) if now == i64::from(factory_mw) => Ok(()),
            Ok(now) => Err(format!("it reads {} after the write", watts(now))),
            Err(why) => Err(format!("after the write it {why}")),
        }
    }
}
