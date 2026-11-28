//! The record of proofs: for each GPU model, firmware version and driver
//! branch on which the proof was checked, whether it passed. One file in
//! the data folder, `proofs.json`, kept exactly like the confirmed writes
//! ([`crate::tuning::store`]): through the trust gate, the size capped, a
//! change written to a new protected file that is flushed and moved over
//! the old one, and a file that cannot be read never rewritten.
//!
//! It is keyed the way the confirmed writes are, by the GPU's PCI ids and
//! the driver branch, and also by the firmware version (as the driver
//! reports it), because an override's offsets are right for one image only.
//! A model, version or branch that is not known is never matched.
//!
//! A passed proof is also bound to what it proved: the SHA-256 of the
//! firmware image its value was planned from (two images of one version
//! may hold the table elsewhere). It counts as passed only while the image
//! held has that hash; a record of an earlier build, which names no image,
//! counts as passed for none, and the proof is made again.

use std::path::Path;

use gt_core::{PciIds, ProofRecord};
use gt_platform::secure_dir::Trust;
use serde::{Deserialize, Serialize};

use crate::tuning::store::{self as tuning_store, TuningStoreError, Versioned, TUNING_FILE_VERSION};

/// The file the record of proofs is kept in.
pub const PROOFS_FILE: &str = "proofs.json";

/// What a proof is recorded for: a GPU model, a firmware version and a
/// driver branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofKey {
    /// The GPU model.
    pub pci: PciIds,
    /// The firmware version, as the driver reports it.
    pub firmware_version: String,
    /// The driver branch.
    pub driver_branch: String,
}

impl ProofKey {
    /// The key of a GPU with these ids, firmware version and driver branch;
    /// `None` when one of them is not known, and nothing can then be
    /// matched or recorded. Pure.
    pub fn of(
        pci: Option<&PciIds>,
        firmware_version: Option<&str>,
        driver_branch: Option<&str>,
    ) -> Option<Self> {
        Some(Self {
            pci: *pci?,
            firmware_version: firmware_version?.to_owned(),
            driver_branch: driver_branch?.to_owned(),
        })
    }
}

/// One proof's outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofEntry {
    /// What it is for.
    #[serde(flatten)]
    pub key: ProofKey,
    /// The outcome.
    pub record: ProofRecord,
    /// The SHA-256 of the firmware image whose map the proof's value was
    /// planned from, as lowercase hexadecimal text: what it proved. A
    /// passed proof counts only while the image held has this hash. `None`
    /// in a record of an earlier build, whose passed proof then counts for
    /// no image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_sha256: Option<String>,
}

/// The contents of the proofs file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proofs {
    /// The file version, [`TUNING_FILE_VERSION`].
    pub version: u32,
    /// At most one entry per key: the newest outcome.
    pub proofs: Vec<ProofEntry>,
}

impl Default for Proofs {
    fn default() -> Self {
        Self { version: TUNING_FILE_VERSION, proofs: Vec::new() }
    }
}

impl Versioned for Proofs {
    fn version(&self) -> u32 {
        self.version
    }
}

impl Proofs {
    /// The record for `key` that counts for the firmware image held now,
    /// whose SHA-256 is `image_sha256` (`None`: no image is held). A failed
    /// proof counts for every image of the key (it only stands in the way);
    /// a passed one only for the image it was planned from, so a record of
    /// a passed proof without an image, or with another, is not there for
    /// this image. Pure.
    pub fn get(&self, key: &ProofKey, image_sha256: Option<&str>) -> Option<&ProofRecord> {
        let entry = self.proofs.iter().find(|entry| &entry.key == key)?;
        let same_image = match (entry.image_sha256.as_deref(), image_sha256) {
            (Some(proved), Some(held)) => proved.eq_ignore_ascii_case(held),
            _ => false,
        };
        (!entry.record.passed || same_image).then_some(&entry.record)
    }

    /// Records `record` for `key` and the image with the SHA-256
    /// `image_sha256`, in place of the one it had. Pure.
    pub fn set(&mut self, key: ProofKey, record: ProofRecord, image_sha256: Option<String>) {
        self.proofs.retain(|entry| entry.key != key);
        self.proofs.push(ProofEntry { key, record, image_sha256 });
    }
}

/// Reads the record of proofs in `dir`; empty when the folder or the file
/// is not there. Read-only.
pub fn load(dir: &Path, trust: &Trust) -> Result<Proofs, TuningStoreError> {
    tuning_store::load(dir, PROOFS_FILE, trust)
}

/// Writes the record of proofs into `dir` and flushes it. The folder is
/// created protected when it is missing.
pub fn save(dir: &Path, trust: &Trust, proofs: &Proofs) -> Result<(), TuningStoreError> {
    tuning_store::ensure_dir(dir, trust)?;
    tuning_store::save(dir, PROOFS_FILE, trust, proofs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(passed: bool) -> ProofRecord {
        ProofRecord { passed, at_unix_s: 5, text: "t".into() }
    }

    fn pci() -> PciIds {
        PciIds {
            vendor_id: 0x10de,
            device_id: 0x2860,
            subsystem_vendor_id: None,
            subsystem_device_id: None,
            revision_id: None,
        }
    }

    #[test]
    fn a_key_needs_all_three_parts_and_matches_only_itself() {
        assert_eq!(ProofKey::of(None, Some("1.0"), Some("r1")), None);
        assert_eq!(ProofKey::of(Some(&pci()), None, Some("r1")), None);
        assert_eq!(ProofKey::of(Some(&pci()), Some("1.0"), None), None);
        let key = ProofKey::of(Some(&pci()), Some("1.0"), Some("r1")).unwrap();
        let mut proofs = Proofs::default();
        proofs.set(key.clone(), record(true), Some(IMAGE_A.into()));
        assert_eq!(proofs.get(&key, Some(IMAGE_A)), Some(&record(true)));
        let other_version = ProofKey { firmware_version: "2.0".into(), ..key.clone() };
        let other_branch = ProofKey { driver_branch: "r2".into(), ..key.clone() };
        assert_eq!(proofs.get(&other_version, Some(IMAGE_A)), None);
        assert_eq!(proofs.get(&other_branch, Some(IMAGE_A)), None);
        // The newest outcome takes the place of the old one.
        proofs.set(key.clone(), record(false), Some(IMAGE_A.into()));
        assert_eq!(proofs.proofs.len(), 1);
        assert_eq!(proofs.get(&key, Some(IMAGE_A)), Some(&record(false)));
    }

    const IMAGE_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const IMAGE_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    #[test]
    fn a_passed_proof_counts_only_for_the_image_it_proved_and_a_failed_one_for_every_image() {
        let key = ProofKey::of(Some(&pci()), Some("1.0"), Some("r1")).unwrap();
        let mut proofs = Proofs::default();
        proofs.set(key.clone(), record(true), Some(IMAGE_A.into()));
        assert_eq!(proofs.get(&key, Some(IMAGE_A)), Some(&record(true)));
        assert_eq!(proofs.get(&key, Some(&IMAGE_A.to_uppercase())), Some(&record(true)), "the same hash in capitals");
        // Another image of the same version, or none held: not proved.
        assert_eq!(proofs.get(&key, Some(IMAGE_B)), None);
        assert_eq!(proofs.get(&key, None), None);
        // A failed proof stands in the way whatever image is held.
        proofs.set(key.clone(), record(false), Some(IMAGE_A.into()));
        assert_eq!(proofs.get(&key, Some(IMAGE_B)), Some(&record(false)));
        assert_eq!(proofs.get(&key, None), Some(&record(false)));
    }

    #[test]
    fn a_record_of_an_earlier_build_counts_as_passed_for_no_image() {
        // As an earlier build wrote it: no image named.
        let text = r#"{"version":1,"proofs":[{"pci":{"vendor_id":4318,"device_id":10336,"subsystem_vendor_id":null,"subsystem_device_id":null,"revision_id":null},"firmware_version":"1.0","driver_branch":"r1","record":{"passed":true,"at_unix_s":5,"text":"t"}}]}"#;
        let mut proofs: Proofs = serde_json::from_str(text).unwrap();
        let key = ProofKey::of(Some(&pci()), Some("1.0"), Some("r1")).unwrap();
        assert_eq!(proofs.proofs[0].image_sha256, None);
        assert_eq!(proofs.get(&key, Some(IMAGE_A)), None);
        assert_eq!(proofs.get(&key, None), None);
        // A failed one of an earlier build still stands in the way.
        proofs.proofs[0].record.passed = false;
        assert_eq!(proofs.get(&key, Some(IMAGE_A)), Some(&record(false)));
        // What this build writes names the image.
        proofs.set(key, record(true), Some(IMAGE_A.into()));
        let written = serde_json::to_string(&proofs).unwrap();
        assert!(written.contains(&format!("\"image_sha256\":\"{IMAGE_A}\"")), "{written}");
    }

    #[test]
    fn the_record_is_read_back_as_it_was_written() {
        let dir = std::env::temp_dir().join(format!("gt-engine-proofs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let trust = Trust::with_current_user().unwrap();
        assert_eq!(load(&dir, &trust).unwrap(), Proofs::default(), "no folder: no record");
        let mut proofs = Proofs::default();
        proofs.set(ProofKey::of(Some(&pci()), Some("1.0"), Some("r1")).unwrap(), record(true), Some(IMAGE_A.into()));
        save(&dir, &trust, &proofs).unwrap();
        assert_eq!(load(&dir, &trust).unwrap(), proofs);
        let text = std::fs::read_to_string(dir.join(PROOFS_FILE)).unwrap();
        assert!(text.contains("\"firmware_version\": \"1.0\""), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
