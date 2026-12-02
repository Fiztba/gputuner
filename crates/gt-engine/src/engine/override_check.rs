//! The check two minutes into the first run of Windows under this app's
//! override values, on the service's watch ([`Engine::override_tick`]), and
//! the record of the proof's outcome. The verdict is worked out in
//! [`crate::ceiling::check`]; a check that is not passed **deletes the
//! values from the registry**, through the same deletion as at start.

use std::path::Path;

use gt_core::{GpuBackend, GpuId, OverrideCheck, ProofRecord};
use gt_platform::secure_dir::Trust;

use super::override_after::{on, OverrideTick};
use super::{unix_now, Engine, EngineGpu};
use crate::ceiling::at_start::{driver_holds, DriverHolds, GpuNow};
use crate::ceiling::check::{judge_check, platform_words, Verdict};
use crate::ceiling::journal::{self, Closing};
use crate::ceiling::proofs;

/// Whether `entry` holds the record of a reload this process of the service
/// made in the run of Windows `now`, whose check passed at once and which is
/// still inside its two minutes (the override is on trial). Pure but for
/// the process token.
fn guard_in_progress(entry: &crate::ceiling::OverrideJournal, now: Option<u64>) -> bool {
    entry.on_trial()
        && entry.reload.as_ref().is_some_and(|record| {
            record.checked_at_unix_s.is_some()
                && !record.from_another_process()
                && now.is_some()
                && record.boot_session == now
        })
}

impl Engine {
    /// What the service's watch calls on every one of its waits. **Deletes
    /// values from the registry** when a check is not passed, or when a
    /// decision at start that waited comes to a deletion. Returns the lines
    /// for the service log; none when there is nothing to do, which costs
    /// one look at memory.
    ///
    /// - A decision at start that waited for discovery to have had a minute
    ///   is made again ([`Engine::override_at_start`]) once
    ///   `discovery_had_a_minute` says it has. Before that, a first run
    ///   whose record could not be saved is recorded as soon as it can be.
    /// - Every first run under an override that this run of the service is
    ///   watching has `waited` added to its time. Once that is
    ///   `check_after`, the check is made, with the GPU still answering:
    ///   a GPU that is not in this engine, or whose backend is degraded, has
    ///   its values deleted (`removed_at_start`), as before a check at start.
    ///   A check that cannot read the power policies is no verdict: it is
    ///   tried again at the next tick, and logged once while it keeps
    ///   failing.
    /// - The check compares a fresh read of the power policies with the
    ///   journal's snapshot ([`crate::ceiling::check::judge_check`]), and is
    ///   recorded in the journal with its sentences, the platform
    ///   controller's values then and now, and the enforced limit now.
    ///   Passed, the override is `on_trial`. Not moved, the values are
    ///   deleted and the journal closed as `ineffective`; anything else, as
    ///   `unexpected`. For the proof the verdict is also recorded in the
    ///   record of proofs, for the GPU model, firmware version and driver.
    /// - The record of a reload whose check passed at once has `waited`
    ///   added as well; once that is `check_after`, with the GPU still
    ///   answering, it is settled (taken out of the journal); with the GPU
    ///   gone or degraded the values are deleted (`removed_at_start`).
    /// - A check after a reload of this app's that could not read the power
    ///   policies is tried again at every tick until it is made or the
    ///   journal moves on ([`Engine::check_after_reload`]).
    /// - Every verdict, and every deletion, that changed the override's
    ///   state on a GPU of this engine sends the `override` event to the
    ///   engine's listeners with the state afterwards.
    pub fn override_tick(&self, tick: OverrideTick) -> Vec<String> {
        // A closed engine's backends answer as degraded, which is no reason
        // to delete anything; its time does not count towards a check.
        if self.is_closed() {
            return Vec::new();
        }
        let watched = &self.tuning.overrides;
        let mut lines = Vec::new();
        if tick.discovery_had_a_minute && watched.decision_waits() {
            lines.extend(self.override_at_start(true));
        } else if !tick.discovery_had_a_minute {
            lines.extend(self.record_first_runs());
        }
        let owed = watched.reload_checks();
        if watched.len() == 0 && watched.guards() == 0 && owed.is_empty() {
            return lines;
        }
        let Ok((dir, trust)) = self.override_home() else { return lines };
        for gpu in owed {
            let _one = journal::lock();
            lines.extend(self.retry_check_after_reload(dir, trust, &gpu));
        }
        for gpu in watched.advance(tick.waited, tick.check_after) {
            let _one = journal::lock();
            lines.extend(self.check_first_run(dir, trust, &gpu));
        }
        for gpu in watched.advance_guards(tick.waited, tick.check_after) {
            let _one = journal::lock();
            lines.extend(self.settle_reload_guard(dir, trust, &gpu));
            watched.end_guard(&gpu);
        }
        lines
    }

    /// The check after a reload of this app's on `gpu` that could not read
    /// the power policies, tried again on the watch: while the reload's
    /// record is still under way, with the GPU in this engine and well
    /// ([`crate::ceiling::at_start::not_well`]), it is made as at the
    /// adapter's return ([`Engine::check_after_reload`]); a GPU that is
    /// missing or not well leaves it owed, and the wait after Windows'
    /// answer decides. A journal that has moved on owes nothing. Called
    /// with the journal's lock held.
    fn retry_check_after_reload(&self, dir: &Path, trust: &Trust, gpu: &GpuId) -> Vec<String> {
        let watched = &self.tuning.overrides;
        let entry = match journal::load(dir, trust, gpu) {
            Ok(Some(entry))
                if entry.is_written()
                    && entry.reload_under_way().is_some_and(|record| !record.from_another_process()) =>
            {
                entry
            }
            Ok(_) => {
                watched.reload_check_done(gpu);
                return Vec::new();
            }
            Err(error) => {
                watched.reload_check_done(gpu);
                return vec![format!(
                    "{}: the check after the reload of the graphics driver is not tried again, \
                     because the override journal cannot be used: {error}",
                    on(gpu)
                )];
            }
        };
        let Some(found) = self.gpus.iter().find(|found| &found.identity.id == gpu) else {
            return Vec::new();
        };
        if crate::ceiling::at_start::not_well(&self.gpu_now(found)).is_some() {
            return Vec::new();
        }
        let before = self.override_view(found).state;
        let lines = self.check_after_reload(dir, trust, found, entry);
        self.override_after(found, &before);
        lines
    }

    /// What an orderly shutdown of Windows does about a first run under an
    /// override that is still in
    /// progress (recorded in this run of Windows, its check not yet made):
    /// the record of that first run is taken out of the journal, so that
    /// the next start begins the first run again (and makes its check two
    /// minutes into it) instead of taking it for one that did not end in an
    /// orderly way and deleting the values ("At start" in the contract).
    /// So is the record of a reload of this process whose check passed and
    /// that is still inside its two minutes, the same guard's record when
    /// the values were loaded by a reload ([`Engine::begin_reload`]).
    /// The start-up apply's record is settled at the same moments, as
    /// "stopped". Writes the override journal and nothing else: no driver,
    /// no key, no hardware. Also on a closed engine.
    ///
    /// The service calls it only at a shutdown of Windows: never at a stop
    /// of the service alone (the values stay with the driver and the run of
    /// Windows goes on; the service's next start in it finds the record and
    /// carries on), and never when it winds down because something failed.
    /// A crash, a kill or a loss of power never gets here, so their
    /// record stays "in progress". A first run of an earlier run of Windows
    /// still in progress is left as it is: that one did not end in an
    /// orderly way. Returns the lines for the service log.
    pub fn settle_override_first_runs_at_stop(&self) -> Vec<String> {
        let Ok((dir, trust)) = self.override_home() else { return Vec::new() };
        let now = (self.boot_session)();
        let mut lines = Vec::new();
        for found in &self.gpus {
            let gpu = &found.identity.id;
            let _one = journal::lock();
            let mut entry = match journal::load(dir, trust, gpu) {
                Ok(Some(entry)) if entry.first_run_in_progress() || guard_in_progress(&entry, now) => {
                    entry
                }
                Ok(_) => continue,
                Err(error) => {
                    lines.push(format!(
                        "{}: the record of a first run under the values is not looked at as the \
                         service stops, because the override journal cannot be used: {error}",
                        on(gpu)
                    ));
                    continue;
                }
            };
            if guard_in_progress(&entry, now) && entry.is_kept() {
                lines.push(self.settle_kept_guard_at_shutdown(dir, trust, gpu, entry));
                continue;
            }
            if guard_in_progress(&entry, now) {
                lines.push(self.settle_guard_at_shutdown(dir, trust, gpu, entry));
                continue;
            }
            let this_run = entry.first_run.is_some_and(|first| Some(first.boot_session) == now);
            if !this_run {
                continue;
            }
            entry.first_run = None;
            self.tuning.overrides.forget(gpu);
            lines.push(match journal::save(dir, trust, &entry) {
                Ok(()) => format!(
                    "{}: Windows is shutting down inside the first run under the \
                     values GPUTuner wrote, before its check; the record of that first run is \
                     settled, so the next start begins the first run again instead of deleting \
                     the values",
                    on(gpu)
                ),
                Err(error) => format!(
                    "{}: Windows is shutting down inside the first run under the \
                     values GPUTuner wrote, and its record could not be settled, so the next \
                     start takes it for a run that did not end in an orderly way: {error}",
                    on(gpu)
                ),
            });
        }
        lines
    }

    /// The other half of [`Engine::settle_override_first_runs_at_stop`]: a
    /// reload of this process whose check passed at once and whose record
    /// is still inside its two minutes. That record is the boot guard's
    /// record of the first run under the values, and is settled by the same
    /// rule: the reload's record, the first run it began and the check are
    /// taken out, so that the next start begins the first run under the
    /// values again (the override reads `written` until its check two
    /// minutes into that run passes) instead of taking the record for a
    /// reload that did not end in an orderly way and deleting the values.
    /// Writes the override journal only. Returns the log line.
    fn settle_guard_at_shutdown(
        &self,
        dir: &Path,
        trust: &Trust,
        gpu: &GpuId,
        mut entry: crate::ceiling::OverrideJournal,
    ) -> String {
        entry.reload = None;
        entry.first_run = None;
        entry.check = None;
        self.tuning.overrides.forget(gpu);
        match journal::save(dir, trust, &entry) {
            Ok(()) => format!(
                "{}: Windows is shutting down inside the two minutes after the reload of the \
                 graphics driver that loaded the values GPUTuner wrote; the record of that first \
                 run is settled, so the next start begins the first run again, with its check, \
                 instead of deleting the values",
                on(gpu)
            ),
            Err(error) => format!(
                "{}: Windows is shutting down inside the two minutes after the reload of the \
                 graphics driver, and the record could not be settled, so the next start takes it \
                 for a reload that did not end in an orderly way: {error}",
                on(gpu)
            ),
        }
    }

    /// [`Engine::settle_override_first_runs_at_stop`] for a reload's record
    /// inside its two minutes whose override the user has kept meanwhile:
    /// the override is not settled back to `written`. Its check, its first
    /// run and who kept it stay; only the reload's record is taken out, as
    /// at the end of its two minutes, because the next start, in another
    /// process of the service, would otherwise take it for a reload that
    /// did not end in an orderly way and delete the values. Writes the
    /// override journal only. Returns the log line. Like the kept branch of
    /// [`Engine::settle_reload_guard`], no journal this build writes gets
    /// here, since Keep is refused inside the two minutes; it stays for one
    /// of an earlier build.
    fn settle_kept_guard_at_shutdown(
        &self,
        dir: &Path,
        trust: &Trust,
        gpu: &GpuId,
        mut entry: crate::ceiling::OverrideJournal,
    ) -> String {
        entry.reload = None;
        self.tuning.overrides.forget(gpu);
        match journal::save(dir, trust, &entry) {
            Ok(()) => format!(
                "{}: Windows is shutting down inside the two minutes after the reload of the \
                 graphics driver, and the override was kept meanwhile; it stays kept, with its \
                 check, and only the reload's record is settled",
                on(gpu)
            ),
            Err(error) => format!(
                "{}: Windows is shutting down inside the two minutes after the reload of the \
                 graphics driver, and the record of the reload could not be settled, so the next \
                 start takes it for a reload that did not end in an orderly way: {error}",
                on(gpu)
            ),
        }
    }

    /// How many first runs under an override wait for their check in this
    /// run of the service. From memory.
    pub fn override_checks_pending(&self) -> usize {
        self.tuning.overrides.len()
    }

    /// How many records of a reload whose check passed are in progress in
    /// this run of the service, each until it has lasted two minutes. From
    /// memory.
    pub fn reload_records_in_progress(&self) -> usize {
        self.tuning.overrides.guards()
    }

    /// Makes the check on `gpu`, whose first run has lasted its two
    /// minutes, and carries out its verdict. Called with the journal's lock
    /// held.
    fn check_first_run(&self, dir: &Path, trust: &Trust, gpu: &GpuId) -> Vec<String> {
        let watched = &self.tuning.overrides;
        let found = self.gpus.iter().find(|found| &found.identity.id == gpu);
        let read = journal::load(dir, trust, gpu);
        let entry = match read {
            Ok(Some(entry)) if entry.first_run_in_progress() => entry,
            Ok(_) => {
                // Removed, closed or checked meanwhile: nothing is owed.
                watched.forget(gpu);
                return Vec::new();
            }
            Err(error) => {
                watched.forget(gpu);
                return vec![format!(
                    "{}: the check after the driver loaded is not made, because the override \
                     journal cannot be used: {error}",
                    on(gpu)
                )];
            }
        };
        // Every outcome but a read that failed ends the watch in this run:
        // a deletion that could not be made is owed to a later start.
        let Some(found) = found else {
            watched.forget(gpu);
            let reason = "before the check after the driver loaded was made, the GPU was not \
                          there any more";
            return self.delete_and_close(dir, trust, None, entry, Closing::RemovedAtStart, reason);
        };
        let now = self.gpu_now_for_check(found);
        if let Some(why) = now.degraded {
            watched.forget(gpu);
            let reason = format!(
                "before the check after the driver loaded was made, its backend was degraded \
                 ({why})"
            );
            let how = Closing::RemovedAtStart;
            let before = self.override_view(found).state;
            let lines = self.delete_and_close(dir, trust, Some(found), entry, how, &reason);
            self.override_after(found, &before);
            return lines;
        }
        let backend: &dyn GpuBackend = found.backend.as_ref();
        let power = backend.read_power(gpu);
        if power.value.policies.is_empty() {
            if !watched.unread_first(gpu) {
                return Vec::new();
            }
            let errors: Vec<String> = power.errors.iter().map(ToString::to_string).collect();
            let why = match errors.is_empty() {
                true => "the driver reported none".to_owned(),
                false => errors.join("; "),
            };
            return vec![format!(
                "{}: the check after the driver loaded could not read the power policies ({why}); \
                 it is no verdict, and it is tried again at the next tick",
                on(gpu)
            )];
        }
        watched.forget(gpu);
        // A verdict is made: what the clients were shown before it.
        let before = self.override_view(found).state;
        let lines = self.carry_out_check(dir, trust, found, entry, &power.value);
        self.override_after(found, &before);
        lines
    }

    /// Makes the check after the driver loaded on `found` from `power`, the
    /// power side as read now, records it in `entry` (and, for the proof,
    /// in the record of proofs) and carries out its verdict: passed, the
    /// override is on trial; not moved, the values are deleted (closed as
    /// `ineffective`); anything else, deleted (closed as `unexpected`).
    /// With a reload of this app's under way, a check that passes leaves
    /// the reload's record in progress for its two minutes, and one that
    /// finds something unplanned has the adapter restarted once more.
    /// **Deletes values from the registry** when the check is not passed.
    /// Called with the journal's lock held. Returns the log lines.
    pub(super) fn carry_out_check(
        &self,
        dir: &Path,
        trust: &Trust,
        found: &EngineGpu,
        entry: crate::ceiling::OverrideJournal,
        power: &gt_core::PowerReading,
    ) -> Vec<String> {
        let gpu = &found.identity.id;
        let reloaded = entry.reload_under_way().cloned();
        let holds = driver_holds(&entry, Ok(&power.policies));
        let finding = judge_check(&entry.policies, &entry.written, &power.policies);
        let platform =
            platform_words(entry.platform.as_ref(), power.platform.as_ref(), power.enforced_limit_mw);
        let check = OverrideCheck {
            at_unix_s: unix_now(),
            passed: finding.verdict == Verdict::Passed,
            text: format!("{} {platform}", finding.text),
            platform_before: entry.platform,
            platform_after: power.platform,
            enforced_limit_mw: power.enforced_limit_mw,
        };
        let mut lines = vec![format!("{}: {}", on(gpu), check.text)];
        let mut entry = entry;
        entry.check = Some(check.clone());
        if entry.proof {
            lines.push(self.record_proof(dir, trust, found, &check, entry.image_sha256.clone()));
        }
        match finding.verdict {
            Verdict::Passed => {
                if let Some(record) = entry.reload.as_mut().filter(|_| reloaded.is_some()) {
                    record.checked_at_unix_s = Some(unix_now());
                }
                match journal::save(dir, trust, &entry) {
                    Ok(()) if reloaded.is_some() => {
                        self.tuning.overrides.guard(gpu);
                        lines.push(format!(
                            "{}: the check passed at once after the reload of the graphics \
                             driver, and the override is on trial; the reload's record stays in \
                             progress until it has lasted two minutes with the GPU answering",
                            on(gpu)
                        ));
                    }
                    Ok(()) => lines.push(format!(
                        "{}: the check passed, and the override is on trial",
                        on(gpu)
                    )),
                    Err(error) => lines.push(format!(
                        "{}: the check passed, and the override journal could not record it, so \
                         it is made again at the next start of the service: {error}",
                        on(gpu)
                    )),
                }
            }
            Verdict::NotMoved => {
                let reason = "the check after the driver loaded found that a maximum written did \
                              not move: the override does not work on this machine";
                let how = Closing::Ineffective;
                // Every touched maximum at factory: the driver holds nothing
                // of them, and no second restart is made. Some moved: it
                // holds those.
                let partial = holds != DriverHolds::Factory;
                lines.extend(self.delete_and_close(dir, trust, Some(found), entry, how, reason));
                if let Some(record) = reloaded.as_ref().filter(|r| partial && r.attempt < 2) {
                    lines.extend(self.reload_once_more(dir, trust, gpu, Some(&record.who)));
                }
            }
            Verdict::Unexpected => {
                let reason =
                    "the check after the driver loaded found a change that was not planned";
                let how = Closing::Unexpected;
                lines.extend(self.delete_and_close(dir, trust, Some(found), entry, how, reason));
                if let Some(record) = reloaded.filter(|record| record.attempt < 2) {
                    lines.extend(self.reload_once_more(dir, trust, gpu, Some(&record.who)));
                }
            }
        }
        lines
    }

    /// The check after a reload of this app's loaded the planned values,
    /// made at once ([`crate::ceiling::at_start::Decision::CheckNow`]): the
    /// first run under the values is recorded with this run of Windows, and
    /// the check made from a fresh read. Called with the journal's lock
    /// held. **Deletes values from the registry** when it is not passed.
    pub(super) fn check_after_reload(
        &self,
        dir: &Path,
        trust: &Trust,
        found: &EngineGpu,
        mut entry: crate::ceiling::OverrideJournal,
    ) -> Vec<String> {
        let gpu = &found.identity.id;
        let backend: &dyn GpuBackend = found.backend.as_ref();
        let power = backend.read_power(gpu);
        let watched = &self.tuning.overrides;
        if power.value.policies.is_empty() {
            // After a reload of this app's the check is owed: it is tried
            // again at the next tick, and until it is made the wait after
            // Windows' answer does not end ([`Engine::well_for_reload`]),
            // so that it decides when the check cannot be made at all.
            if entry.reload_under_way().is_some() {
                if !watched.reload_check_owed(gpu) {
                    return Vec::new();
                }
                return vec![format!(
                    "{}: the check after the reload of the graphics driver could not read the \
                     power policies; it is no verdict, and it is tried again at the next tick",
                    on(gpu)
                )];
            }
            return vec![format!(
                "{}: the check after the reload of the graphics driver could not read the power \
                 policies; it is made when the service starts next or the adapter comes back",
                on(gpu)
            )];
        }
        watched.reload_check_done(gpu);
        // A reload not known to have happened, and a driver that reports
        // every touched maximum at factory: the driver may never have
        // reloaded, so nothing can be said of the values (brief P46-F,
        // finding 1). No verdict, no proof; the record is taken back.
        let unseen = entry.reload_under_way().is_some_and(|record| record.restarted.is_none());
        if unseen && driver_holds(&entry, Ok(&power.value.policies)) == DriverHolds::Factory {
            return self.reload_not_made(dir, trust, entry);
        }
        if let Some(session) = (self.boot_session)() {
            let began_at_unix_s = unix_now();
            entry.first_run.get_or_insert(crate::ceiling::FirstRun { boot_session: session, began_at_unix_s });
        }
        let head = match entry.reload_under_way() {
            Some(_) => "the driver loaded again after the reload of the graphics driver that \
                        GPUTuner began, so the check after the driver loaded is made at once",
            None => "the driver reports something that was not planned for the values GPUTuner \
                     wrote, so the check after the driver loaded is made at once",
        };
        let mut lines = vec![format!("{}: {head}", on(gpu))];
        lines.extend(self.carry_out_check(dir, trust, found, entry, &power.value));
        lines
    }

    /// The check after a reload that is not known to have happened found
    /// every touched maximum at its factory value: no verdict is made and no
    /// proof recorded, and the record of the reload is taken back, so that
    /// the override stays `written` and a later reload is not refused as
    /// one under way. Writes the override journal and nothing else. Called
    /// with the journal's lock held. Returns the log lines.
    fn reload_not_made(
        &self,
        dir: &Path,
        trust: &Trust,
        mut entry: crate::ceiling::OverrideJournal,
    ) -> Vec<String> {
        let gpu = entry.gpu.clone();
        let head = format!(
            "{}: the driver reports every maximum the values touched at its factory value, and the \
             restart of the display adapter GPUTuner asked for is not known to have happened \
             (Windows did not answer that it restarted it, and the watch did not see it stop or \
             arrive): the reload was not made, so nothing can be said of the values; the override \
             stays written, and a restart of Windows or another reload loads it",
            on(&gpu)
        );
        entry.reload = None;
        let tail = match journal::save(dir, trust, &entry) {
            Ok(()) => format!(
                "{}: the record that a reload of the graphics driver began is taken back; no \
                 verdict was made and no proof was recorded",
                on(&gpu)
            ),
            Err(error) => format!(
                "{}: no verdict was made and no proof was recorded, and the record that a reload \
                 began could not be taken back: {error}",
                on(&gpu)
            ),
        };
        vec![head, tail]
    }

    /// Settles the record of a reload on `gpu` whose check passed, once it
    /// has lasted its two minutes: with the GPU answering it is closed;
    /// with the GPU gone or its backend degraded the values are deleted
    /// (`removed_at_start`), as at the end of a first run, **unless the
    /// override has been kept meanwhile**: a kept override is never
    /// deleted for a GPU that is missing or degraded ("At start" in the
    /// contract), so its record is settled and its values stay. Settled
    /// with the GPU answering, the `override` event goes out: the state no
    /// longer names the seconds until Keep, which is possible from now.
    /// Called with the journal's lock held.
    ///
    /// The kept branch is a last line of defence and no more: Keep is
    /// refused while this record is in progress ([`Engine::keep_override`],
    /// owner, 2026-11-27), and a reload is begun only from `written` or
    /// `removal_pending`, so no journal this build writes is kept with the
    /// record still there; one of an earlier build could be.
    fn settle_reload_guard(&self, dir: &Path, trust: &Trust, gpu: &GpuId) -> Vec<String> {
        let mut entry = match journal::load(dir, trust, gpu) {
            Ok(Some(entry)) if entry.reload.as_ref().is_some_and(|r| r.checked_at_unix_s.is_some()) => entry,
            Ok(_) => return Vec::new(),
            Err(error) => {
                return vec![format!(
                    "{}: the record of the reload of the graphics driver is not settled, because \
                     the override journal cannot be used: {error}",
                    on(gpu)
                )]
            }
        };
        let found = self.gpus.iter().find(|found| &found.identity.id == gpu);
        let degraded = found.and_then(|found| self.gpu_now_for_check(found).degraded);
        if found.is_none() || degraded.is_some() {
            let why = degraded.map_or_else(
                || "the GPU was not there any more".to_owned(),
                |why| format!("its backend was degraded ({why})"),
            );
            if entry.is_kept() {
                entry.reload = None;
                let saved = journal::save(dir, trust, &entry);
                let ending = match saved {
                    Ok(()) => "its record is settled".to_owned(),
                    Err(error) => format!("its record could not be settled: {error}"),
                };
                return vec![format!(
                    "{}: before the record of the reload of the graphics driver had lasted two \
                     minutes, {why}; the override is kept, so its values stay, and {ending}",
                    on(gpu)
                )];
            }
            let reason = format!(
                "before the record of the reload of the graphics driver had lasted two minutes, \
                 {why}"
            );
            let before = found.map(|found| self.override_view(found).state);
            let lines =
                self.delete_and_close(dir, trust, found, entry, Closing::RemovedAtStart, &reason);
            if let (Some(found), Some(before)) = (found, before) {
                self.override_after(found, &before);
            }
            return lines;
        }
        let before = found.map(|found| self.override_view(found).state);
        entry.reload = None;
        match journal::save(dir, trust, &entry) {
            Ok(()) => {
                if let (Some(found), Some(before)) = (found, before) {
                    self.override_after(found, &before);
                }
                vec![format!(
                    "{}: the record of the reload of the graphics driver has lasted two minutes \
                     with the GPU answering, and is settled",
                    on(gpu)
                )]
            }
            Err(error) => vec![format!(
                "{}: the record of the reload of the graphics driver has lasted two minutes, and \
                 could not be settled: {error}",
                on(gpu)
            )],
        }
    }

    /// What is known of `found` at the check: only whether its backend is
    /// degraded matters there.
    pub(super) fn gpu_now_for_check(&self, found: &EngineGpu) -> GpuNow {
        let degraded = found
            .fallback_reason
            .as_ref()
            .map(|reason| format!("it runs on the generic backend ({reason})"))
            .or_else(|| found.health.degraded_reason().map(str::to_owned));
        GpuNow { degraded, pci: None, firmware_version: None, device_problem: None }
    }

    /// Records the proof's outcome, from `check`, for the model, firmware
    /// version and driver branch of `found` now, in the record of proofs.
    /// It is bound to `image_sha256`, the firmware image the proof's value
    /// was planned from as its journal recorded it: a passed proof counts
    /// for that image alone, and for none when the journal (of an earlier
    /// build) names none. Writes that file and nothing else. Returns the
    /// log line.
    fn record_proof(
        &self,
        dir: &Path,
        trust: &Trust,
        found: &EngineGpu,
        check: &OverrideCheck,
        image_sha256: Option<String>,
    ) -> String {
        let gpu = &found.identity.id;
        let outcome = if check.passed { "passed" } else { "failed" };
        let Some(key) = self.proof_key(found) else {
            return format!(
                "{}: the proof {outcome}, and its outcome is not recorded: the GPU's model, \
                 firmware version or driver branch is not known",
                on(gpu)
            );
        };
        let (passed, at_unix_s, text) = (check.passed, check.at_unix_s, check.text.clone());
        let record = ProofRecord { passed, at_unix_s, text };
        let what = match &image_sha256 {
            Some(sha) => format!(
                "firmware version {}, driver branch {}, firmware image {sha}",
                key.firmware_version, key.driver_branch
            ),
            None => format!(
                "firmware version {}, driver branch {} (the override journal names no firmware \
                 image, so a pass counts for none)",
                key.firmware_version, key.driver_branch
            ),
        };
        let saved = proofs::load(dir, trust).and_then(|mut all| {
            all.set(key.clone(), record, image_sha256);
            proofs::save(dir, trust, &all)
        });
        match saved {
            Ok(()) if check.passed => format!(
                "{}: the proof passed, and that is recorded for this GPU model, {what}",
                on(gpu)
            ),
            Ok(()) => format!(
                "{}: the proof failed, and that is recorded for this GPU model, {what}: GPUTuner \
                 writes no override there from now on",
                on(gpu)
            ),
            Err(error) => format!(
                "{}: the proof {outcome}, and its outcome could not be recorded: {error}",
                on(gpu)
            ),
        }
    }
}

#[cfg(test)]
#[path = "tests_override_shutdown.rs"]
mod tests_shutdown;
