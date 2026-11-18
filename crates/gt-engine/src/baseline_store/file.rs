//! What the baseline file holds, and its form on disk.
//!
//! `baselines.json` is a JSON list of baselines, oldest first. Two things
//! were added to it with the power-ceiling override, and a file written
//! before them still reads as it did and is written back byte for byte:
//!
//! - *More than one baseline per key.* An untrusted baseline can be taken
//!   again once the machine is shown to be back at factory (see "Baseline"
//!   in `docs/ARCHITECTURE.md`); the new one is written after it and the
//!   untrusted one is kept. For a key, the *current* baseline is the first
//!   trusted one when there is one, otherwise the first ([`current_at`]).
//!   The others are kept behind it and written back as they are. A file
//!   from before holds one baseline per key, which is the current one under
//!   the old rule ("the first wins") and under this one alike.
//! - *When a key was first seen clean.* An untrusted baseline that is the
//!   current one of its key may carry one more member,
//!   `seen_clean_in_boot_session`: the run of Windows in which a discovery
//!   first read everything and found no modification for that key. A later
//!   run that finds none either takes the baseline again. Anywhere else the
//!   member means nothing and is dropped.

use gt_core::{Baseline, BaselineKey};
use serde::{Deserialize, Serialize};

/// A discovery found no modification for `key` while the baseline held for
/// it is untrusted. Whether that ends the distrust is decided in a later
/// run of Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeenClean {
    /// The key that was seen clean.
    pub key: BaselineKey,
    /// The run of Windows that first saw it clean: the creation time of the
    /// Windows System process (`gt_platform::process::boot_session_marker`).
    pub boot_session: u64,
}

/// Where the current baseline of `key` is among `baselines`: the first
/// trusted one when there is one, otherwise the first. `None` when there is
/// none for that key. Pure.
pub fn current_at<'a>(
    baselines: impl IntoIterator<Item = &'a Baseline>,
    key: &BaselineKey,
) -> Option<usize> {
    let mut first = None;
    for (at, baseline) in baselines.into_iter().enumerate() {
        if &baseline.key != key {
            continue;
        }
        if baseline.is_trusted() {
            return Some(at);
        }
        first.get_or_insert(at);
    }
    first
}

/// One baseline as it is written: the baseline's own members, and the run
/// of Windows that first saw its key clean, when it waits for the next.
#[derive(Serialize)]
struct Written<'a> {
    #[serde(flatten)]
    baseline: &'a Baseline,
    #[serde(skip_serializing_if = "Option::is_none")]
    seen_clean_in_boot_session: Option<u64>,
}

/// One baseline as it is read.
#[derive(Deserialize)]
struct Read {
    #[serde(flatten)]
    baseline: Baseline,
    #[serde(default)]
    seen_clean_in_boot_session: Option<u64>,
}

/// The contents of the baseline file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoredBaselines {
    /// Every stored baseline, oldest first, the ones kept behind another
    /// included.
    pub baselines: Vec<Baseline>,
    /// The keys that were seen clean and wait for a later run of Windows,
    /// at most one entry per key.
    pub seen_clean: Vec<SeenClean>,
}

impl StoredBaselines {
    /// The current baseline of `key`: the first trusted one when there is
    /// one, otherwise the first.
    pub fn current(&self, key: &BaselineKey) -> Option<&Baseline> {
        current_at(&self.baselines, key).map(|at| &self.baselines[at])
    }

    /// The run of Windows that first saw `key` clean, when it waits.
    pub fn seen_clean_in(&self, key: &BaselineKey) -> Option<u64> {
        self.seen_clean.iter().find(|seen| &seen.key == key).map(|seen| seen.boot_session)
    }

    /// Records that `key` was first seen clean in `boot_session`, or with
    /// `None` forgets that it was.
    pub(crate) fn set_seen_clean(&mut self, key: &BaselineKey, boot_session: Option<u64>) {
        self.seen_clean.retain(|seen| &seen.key != key);
        if let Some(boot_session) = boot_session {
            self.seen_clean.push(SeenClean { key: key.clone(), boot_session });
        }
    }

    /// True for the baseline at `at` when it is the one a sighting of its
    /// key belongs with: the current baseline of the key, and untrusted.
    fn waits(baselines: &[Baseline], at: usize) -> bool {
        let baseline = &baselines[at];
        !baseline.is_trusted() && current_at(baselines, &baseline.key) == Some(at)
    }

    /// Reads the contents of a baseline file. A file written before a key
    /// could have more than one baseline, or a sighting, reads to the same
    /// baselines it always did.
    pub fn decode(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        let read: Vec<Read> = serde_json::from_slice(bytes)?;
        let (baselines, sightings): (Vec<Baseline>, Vec<Option<u64>>) =
            read.into_iter().map(|one| (one.baseline, one.seen_clean_in_boot_session)).unzip();
        let mut seen_clean = Vec::new();
        for (at, sighting) in sightings.into_iter().enumerate() {
            let Some(boot_session) = sighting else { continue };
            if Self::waits(&baselines, at) {
                seen_clean.push(SeenClean { key: baselines[at].key.clone(), boot_session });
            }
        }
        Ok(Self { baselines, seen_clean })
    }

    /// The contents as they are written to the file: the list of baselines,
    /// each sighting on the current baseline of its key. A sighting whose
    /// key has no untrusted current baseline in the list is not written.
    pub fn encode(&self) -> Result<Vec<u8>, serde_json::Error> {
        let written: Vec<Written<'_>> = self
            .baselines
            .iter()
            .enumerate()
            .map(|(at, baseline)| {
                let waits = Self::waits(&self.baselines, at);
                let seen = self.seen_clean_in(&baseline.key).filter(|_| waits);
                Written { baseline, seen_clean_in_boot_session: seen }
            })
            .collect();
        serde_json::to_vec_pretty(&written)
    }
}

#[cfg(test)]
#[path = "file_tests.rs"]
mod tests;
