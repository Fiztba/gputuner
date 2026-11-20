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
use crate::ceiling::at_start::GpuNow;
use crate::ceiling::check::{judge_check, platform_words, Verdict};
use crate::ceiling::journal::{self, Closing};
use crate::ceiling::proofs;

impl Engine {
    /// What the service's watch calls on every one of its waits. **Deletes
    /// values from the registry** when a check is not passed, or when a
    /// decision at start that waited comes to a deletion. Returns the lines
    /// for the service log; none when there is nothing to do, which costs
    /// one look at memory.
    ///
    /// - A decision at start that waited for discovery to have had a minute
    ///   is made again ([`Engine::override_at_start`]) once
    ///   `discovery_had_a_minute` says it has.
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
        }
        if watched.len() == 0 {
            return lines;
        }
        let Ok((dir, trust)) = self.override_home() else { return lines };
        for gpu in watched.advance(tick.waited, tick.check_after) {
            let _one = journal::lock();
            lines.extend(self.check_first_run(dir, trust, &gpu));
        }
        lines
    }

    /// How many first runs under an override wait for their check in this
    /// run of the service. From memory.
    pub fn override_checks_pending(&self) -> usize {
        self.tuning.overrides.len()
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
        let finding = judge_check(&entry.policies, &entry.written, &power.value.policies);
        let platform = platform_words(
            entry.platform.as_ref(),
            power.value.platform.as_ref(),
            power.value.enforced_limit_mw,
        );
        let check = OverrideCheck {
            at_unix_s: unix_now(),
            passed: finding.verdict == Verdict::Passed,
            text: format!("{} {platform}", finding.text),
            platform_before: entry.platform,
            platform_after: power.value.platform,
            enforced_limit_mw: power.value.enforced_limit_mw,
        };
        let mut lines = vec![format!("{}: {}", on(gpu), check.text)];
        let mut entry = entry;
        entry.check = Some(check.clone());
        if entry.proof {
            lines.push(self.record_proof(dir, trust, found, &check));
        }
        match finding.verdict {
            Verdict::Passed => {
                match journal::save(dir, trust, &entry) {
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
                lines.extend(self.delete_and_close(dir, trust, Some(found), entry, how, reason));
            }
            Verdict::Unexpected => {
                let reason =
                    "the check after the driver loaded found a change that was not planned";
                let how = Closing::Unexpected;
                lines.extend(self.delete_and_close(dir, trust, Some(found), entry, how, reason));
            }
        }
        self.override_after(found, &before);
        lines
    }

    /// What is known of `found` at the check: only whether its backend is
    /// degraded matters there.
    fn gpu_now_for_check(&self, found: &EngineGpu) -> GpuNow {
        let degraded = found
            .fallback_reason
            .as_ref()
            .map(|reason| format!("it runs on the generic backend ({reason})"))
            .or_else(|| found.health.degraded_reason().map(str::to_owned));
        GpuNow { degraded, pci: None, firmware_version: None }
    }

    /// Records the proof's outcome, from `check`, for the model, firmware
    /// version and driver branch of `found` now, in the record of proofs.
    /// Writes that file and nothing else. Returns the log line.
    fn record_proof(
        &self,
        dir: &Path,
        trust: &Trust,
        found: &EngineGpu,
        check: &OverrideCheck,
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
        let saved = proofs::load(dir, trust).and_then(|mut all| {
            all.set(key.clone(), record);
            proofs::save(dir, trust, &all)
        });
        let what = format!(
            "firmware version {}, driver branch {}",
            key.firmware_version, key.driver_branch
        );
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
