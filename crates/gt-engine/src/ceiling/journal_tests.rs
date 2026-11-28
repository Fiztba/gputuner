//! The override journal's file: its name, its form, and that it is read
//! back as it was written. Only fresh folders under the system temp
//! directory are touched.

use std::fs;
use std::path::PathBuf;

use gt_core::{
    GpuId, MapFieldKind, OverrideRequest, PlannedValue, PowerPolicyRole, PowerPolicyUnit,
    TouchedField,
};

use super::*;
use crate::testing::{fake_key_value, fake_policies};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gt-engine-override-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn trust() -> Trust {
    Trust::with_current_user().unwrap()
}

/// A journal of the proof on `gpu`, made up in memory.
pub(crate) fn proof_journal(gpu: &str) -> OverrideJournal {
    let touches = TouchedField {
        policy: 0,
        role: PowerPolicyRole::TotalBoardPower,
        unit: PowerPolicyUnit::Milliwatt,
        field: MapFieldKind::Maximum,
        factory: 175_000,
    };
    let written = PlannedValue {
        name: "romOverride00".into(),
        data_hex: "01000000000a10000004b0a70200".into(),
        touches,
        value: 174_000,
    };
    OverrideJournal {
        gpu: GpuId::new(gpu),
        identity: JournalIdentity {
            pci: None,
            firmware_version: "1.0".into(),
            vbios_version: Some("1.0".into()),
            driver_version: Some("1.0".into()),
        },
        proof: true,
        request: OverrideRequest::proof(),
        written: vec![written],
        key_before: Vec::new(),
        factory: vec![touches],
        policies: fake_policies().policies,
        platform: None,
        boot_session: Some(7),
        written_at_unix_s: 1_763_467_200,
        who: "MACHINE\\owner".into(),
        status: JournalStatus::Written,
        first_run: None,
        check: None,
        owed: None,
        deleted_after_load: None,
        kept: None,
        reload: None,
        image_sha256: None,
    }
}

/// A journal of a power ceiling of 200 W on `gpu` (the board power maximum
/// from 175 W), written in the run of Windows 7, made up in memory.
pub(crate) fn ceiling_journal(gpu: &str) -> OverrideJournal {
    let mut journal = proof_journal(gpu);
    journal.proof = false;
    journal.request = OverrideRequest { power_ceiling_mw: Some(200_000), ..OverrideRequest::default() };
    journal.written[0].value = 200_000;
    journal.written[0].data_hex = "01000000000a10000004400d0300".into();
    journal
}

#[test]
fn the_file_name_keeps_letters_digits_and_hyphens_and_spells_out_the_rest() {
    assert_eq!(journal_file_name(&GpuId::new("pci-10de-2860-0100")), "override-pci-10de-2860-0100.json");
    assert_eq!(journal_file_name(&GpuId::new("nvidia:2860:0")), "override-nvidia_3a2860_3a0.json");
    // An underscore is spelled out too, so that two ids never share a file.
    assert_eq!(journal_file_name(&GpuId::new("a_3a")), "override-a_5f3a.json");
    assert_ne!(journal_file_name(&GpuId::new("a:")), journal_file_name(&GpuId::new("a_3a")));
    assert_eq!(journal_file_name(&GpuId::new(r"..\x")), "override-_2e_2e_5cx.json");
}

#[test]
fn a_journal_is_read_back_as_it_was_written_and_a_missing_one_is_none() {
    let dir = temp_dir("round-trip");
    let gpu = GpuId::new("g0");
    assert_eq!(load(&dir, &trust(), &gpu).unwrap(), None, "no folder: no journal");
    let mut journal = proof_journal("g0");
    journal.key_before = vec![fake_key_value("romOverride05", 0x7000, 1)];
    save(&dir, &trust(), &journal).unwrap();
    assert_eq!(load(&dir, &trust(), &gpu).unwrap(), Some(journal.clone()));
    // Every status is kept as it is.
    let statuses = [
        JournalStatus::RemovalPending { removed_at_unix_s: 9, removed_in_session: None, removed_by: "w".into() },
        JournalStatus::Closed { closed_at_unix_s: 10, how: Closing::Removed, detail: "d".into() },
        JournalStatus::Closed { closed_at_unix_s: 11, how: Closing::NotWritten, detail: "e".into() },
        JournalStatus::Closed {
            closed_at_unix_s: 12,
            how: Closing::RemovedExternally,
            detail: "f".into(),
        },
    ];
    for status in statuses {
        journal.status = status;
        save(&dir, &trust(), &journal).unwrap();
        assert_eq!(load(&dir, &trust(), &gpu).unwrap(), Some(journal.clone()));
    }
    // Another GPU has a file of its own.
    assert_eq!(load(&dir, &trust(), &GpuId::new("g1")).unwrap(), None);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_file_says_its_version_the_status_and_every_part_of_the_journal() {
    let dir = temp_dir("form");
    let journal = proof_journal("g0");
    save(&dir, &trust(), &journal).unwrap();
    let text = fs::read_to_string(dir.join("override-g0.json")).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["version"], 1);
    let entry = &json["journal"];
    assert_eq!(entry["status"], "written");
    for field in [
        "gpu", "identity", "proof", "request", "written", "key_before", "factory", "policies",
        "platform", "boot_session", "written_at_unix_s", "who",
    ] {
        assert!(entry.get(field).is_some(), "{field} is in the file: {text}");
    }
    assert_eq!(entry["written"][0]["data_hex"], "01000000000a10000004b0a70200");
    assert_eq!(entry["identity"]["firmware_version"], "1.0");
    assert_eq!(entry["policies"][0]["max_raw"], 175_000);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_journal_that_cannot_be_used_is_an_error_and_is_left_as_it_is() {
    let dir = temp_dir("unusable");
    save(&dir, &trust(), &proof_journal("g0")).unwrap();
    let path = dir.join("override-g0.json");
    fs::write(&path, b"{ not json").unwrap();
    let error = load(&dir, &trust(), &GpuId::new("g0")).unwrap_err();
    assert!(matches!(error, TuningStoreError::Unusable { .. }), "{error}");
    assert_eq!(fs::read(&path).unwrap(), b"{ not json", "never rewritten by a read");
    // Another version is not read either.
    fs::write(&path, br#"{ "version": 2, "journal": null }"#).unwrap();
    assert!(load(&dir, &trust(), &GpuId::new("g0")).is_err());
    // Nor is the journal of another GPU in this GPU's file.
    let mut other = proof_journal("g1");
    other.gpu = GpuId::new("g1");
    let file = OverrideFile { version: 1, journal: Some(other) };
    fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();
    let error = load(&dir, &trust(), &GpuId::new("g0")).unwrap_err();
    assert!(error.to_string().contains("it is the journal of the GPU `g1`"), "{error}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_entry_of_a_foreign_removal_is_kept_and_an_older_file_reads_as_it_did() {
    let dir = temp_dir("foreign-entry");
    let gpu = GpuId::new("g0");
    // A file an older build wrote: closed as removed externally, with its
    // written list, and none of the closings of this build.
    let mut older = proof_journal("g0");
    older.status = JournalStatus::Closed { closed_at_unix_s: 12, how: Closing::RemovedExternally, detail: "f".into() };
    save(&dir, &trust(), &older).unwrap();
    let text = fs::read_to_string(dir.join("override-g0.json")).unwrap();
    assert!(text.contains(r#""how": "removed_externally""#) || text.contains(r#""how":"removed_externally""#), "{text}");
    let read = load(&dir, &trust(), &gpu).unwrap().unwrap();
    assert!(read.closed_removed_externally() && !read.is_foreign_removal());
    let ours = OverrideValue { name: "romOverride00".into(), data_hex: "01000000000a10000004b0a70200".into(), record: None };
    assert!(read.own_left_in(&[fake_key_value("x", 1, 1), ours]));
    assert!(!read.own_left_in(&[fake_key_value("romOverride00", 0x100A, 1)]), "other bytes are not its own");
    // The entry of a removal of values this app did not write.
    let mut entry = proof_journal("g0");
    entry.written.clear();
    entry.key_before = vec![fake_key_value("romOverride00", 0x100A, 210_000)];
    entry.status = JournalStatus::Closed { closed_at_unix_s: 13, how: Closing::ForeignRemoved, detail: "g".into() };
    entry.deleted_after_load = Some(DeletedAfterLoad { in_session: Some(7) });
    save(&dir, &trust(), &entry).unwrap();
    let text = fs::read_to_string(dir.join("override-g0.json")).unwrap();
    assert!(text.contains("foreign_removed"), "{text}");
    let read = load(&dir, &trust(), &gpu).unwrap().unwrap();
    assert_eq!(read, entry);
    assert!(read.is_foreign_removal() && !read.own_left_in(&entry.key_before));
    assert_eq!(Closing::ForeignRemoved.shown_status(), None);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_journal_knows_which_values_it_wrote_byte_for_byte() {
    let journal = proof_journal("g0");
    assert!(journal.wrote("romOverride00", "01000000000a10000004b0a70200"));
    assert!(journal.wrote("romOverride00", "01000000000A10000004B0A70200"), "hex in any case");
    assert!(!journal.wrote("romOverride00", "01000000000a10000004b0a70201"));
    assert!(!journal.wrote("romOverride01", "01000000000a10000004b0a70200"));
    assert!(journal.is_written());
}
