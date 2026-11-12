//! What an engine says about its own start: whether discovery should be
//! repeated, and the lines the service writes to its log.

use gt_core::{BaselineKey, GpuIdentity, ItemError};

use super::{Engine, EngineGpu, Live};
use crate::baseline_store::{Kept, BASELINE_FILE};

/// Why a discovery that found `gpus` and met `discovery_errors` should be
/// repeated, or `None` when it is as good as it gets: no GPU was found, a
/// GPU runs on the generic backend because its vendor backend did not start,
/// a backend lacks one of its vendor libraries, or a candidate was dropped
/// on the way. Pure.
pub(super) fn degraded_reason(
    gpus: &[EngineGpu],
    discovery_errors: &[ItemError],
) -> Option<String> {
    let mut reasons: Vec<String> = Vec::new();
    if gpus.is_empty() {
        reasons.push("no GPU was found".to_string());
    }
    for gpu in gpus {
        if let Some(reason) = &gpu.fallback_reason {
            let id = &gpu.identity.id;
            reasons.push(format!(
                "{id} runs on the generic backend because its vendor backend did not start \
                 ({reason})"
            ));
        }
        if let Some(reason) = gpu.health.degraded_reason() {
            // The GPUs of one vendor share their libraries: say it once.
            if !reasons.iter().any(|known| known == reason) {
                reasons.push(reason.to_string());
            }
        }
    }
    for error in discovery_errors {
        reasons.push(format!("discovery was incomplete ({error})"));
    }
    (!reasons.is_empty()).then(|| reasons.join("; "))
}

/// The log line for one GPU: id, backend, why it fell back, what its backend
/// lacks, and every error met while reading its identity and building its
/// baseline. Pure.
fn gpu_line(gpu: &EngineGpu, build_errors: &[ItemError]) -> String {
    let mut line = format!("GPU {}: backend {}", gpu.identity.id, gpu.backend_name);
    if let Some(reason) = &gpu.fallback_reason {
        line.push_str(&format!("; fell back from its vendor backend ({reason})"));
    }
    if let Some(reason) = gpu.health.degraded_reason() {
        line.push_str(&format!("; {reason}"));
    }
    let errors: Vec<String> = gpu
        .identity_errors
        .iter()
        .map(|e| format!("identity {e}"))
        .chain(build_errors.iter().map(|e| format!("baseline {e}")))
        .collect();
    if errors.is_empty() {
        line.push_str("; no errors");
    } else {
        line.push_str(&format!("; errors: {}", errors.join(", ")));
    }
    line
}

impl Engine {
    /// Why discovery should be repeated: `Some(reason)` when no GPU was
    /// found, when a GPU runs on the generic backend because its vendor
    /// backend did not start, when a backend's [`gt_core::BackendHealth`]
    /// is degraded (a vendor library did not load or start), or when
    /// discovery dropped a candidate. `None` when nothing would be gained by
    /// trying again. Worked out once, when the engine started: a backend
    /// loads its libraries when it is opened and never again.
    pub fn degraded(&self) -> Option<String> {
        self.degraded.clone()
    }

    /// Why the baseline for `identity` is in memory and not in the file.
    fn why_in_memory(&self, live: &Live) -> String {
        if let Some(newest) = live.refresh_failures.last() {
            return newest.clone();
        }
        if let Some(at_start) = self.store_failures.last() {
            return at_start.to_string();
        }
        if self.store.is_none() || !self.writes {
            return self.memory_reason.to_string();
        }
        "it has not been stored yet".to_string()
    }

    /// The log line for the baseline of one GPU: where it stands.
    fn baseline_line(&self, identity: &GpuIdentity, live: &Live) -> String {
        let key = BaselineKey::from_identity(identity);
        let id = &identity.id;
        let Some(baseline) = live.book.get(&key) else {
            return format!("baseline for {id}: none was recorded");
        };
        let trust = match baseline.modifications.len() {
            0 if baseline.is_trusted() => "trusted".to_string(),
            0 => "not trusted".to_string(),
            1 => "not trusted (1 finding)".to_string(),
            count => format!("not trusted ({count} findings)"),
        };
        match live.book.kept(&key) {
            Some(Kept::Stored) => match &self.store {
                Some((dir, _)) => {
                    let file = dir.join(BASELINE_FILE);
                    format!("baseline for {id}: stored in {}, {trust}", file.display())
                }
                None => format!("baseline for {id}: stored, {trust}"),
            },
            Some(Kept::HeldBack(reason)) => format!(
                "baseline for {id}: kept in memory and not stored, because {reason}; it will be \
                 built again; {trust}"
            ),
            Some(Kept::Memory) | None => format!(
                "baseline for {id}: kept in memory and not stored: {}; {trust}",
                self.why_in_memory(live)
            ),
        }
    }

    /// Plain lines for the service log, describing what discovery came to:
    /// one per GPU (id, backend, fallback reason, errors), one per problem
    /// that affected discovery as a whole, one per GPU saying where its
    /// baseline stands (stored in which file, or kept in memory and why),
    /// every failure to load or store baselines, and what looking for the
    /// old app's journal came to (the hint, or why a folder was not opened).
    /// Reads no hardware and no file; it reports the state as it is now, so
    /// it can be logged again after a baseline was stored later.
    pub fn discovery_lines(&self) -> Vec<String> {
        let live = self.live();
        let mut lines = Vec::new();
        if self.gpus.is_empty() {
            lines.push("no GPU was found".to_string());
        }
        for (gpu, build_errors) in self.gpus.iter().zip(&live.build_errors) {
            lines.push(gpu_line(gpu, build_errors));
        }
        lines.extend(self.discovery_errors.iter().map(|error| format!("discovery: {error}")));
        for identity in &live.identities {
            lines.push(self.baseline_line(identity, &live));
        }
        // A failure a line above has already told in full is not told again:
        // with one cause (no rights to create the data folder, say) the
        // baseline line, the store failure and the newest attempt are the
        // same sentence.
        for failure in &self.store_failures {
            let text = failure.to_string();
            if !lines.iter().any(|line| line.contains(&text)) {
                lines.push(format!("baselines: {text}"));
            }
        }
        for failure in &live.refresh_failures {
            let text = failure.to_string();
            if !lines.iter().any(|line| line.contains(&text)) {
                lines.push(format!("baselines, newest attempt: {text}"));
            }
        }
        match &self.journal.hint {
            Some(hint) => lines.push(format!(
                "the previous app's journal: {}; baselines built from now on are marked as \
                 modified",
                hint.evidence
            )),
            None if self.journal.notes.is_empty() => {
                lines.push("the previous app's journal: none found".to_string());
            }
            None => {}
        }
        for note in &self.journal.notes {
            lines.push(format!("the previous app's journal: {note}"));
        }
        lines
    }
}
