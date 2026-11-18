use std::collections::BTreeMap;

use gt_core::baseline::{BaselineValue, BaselineValueId, ModificationKind, Provenance};
use gt_core::{ExternalModification, PciIds};

use super::*;

const MONDAY: u64 = 134_072_352_000_000_123;

/// A baseline file as a build from before the power-ceiling override wrote
/// it: one baseline per key, and the old app's journal among the
/// modifications of the second.
const WRITTEN_BEFORE: &str = r#"[
  {
    "key": {
      "pci": {
        "vendor_id": 4318,
        "device_id": 4660,
        "subsystem_vendor_id": null,
        "subsystem_device_id": null,
        "revision_id": null
      },
      "vbios_version": "1.0",
      "driver_version": "1"
    },
    "values": {
      "power_limit_current_mw": {
        "value": null,
        "provenance": "unknown"
      },
      "power_limit_default_mw": {
        "value": 2000,
        "provenance": "hardware_default"
      }
    },
    "modifications": [],
    "trusted": true,
    "recorded_at_unix_s": 1762790000
  },
  {
    "key": {
      "pci": {
        "vendor_id": 4318,
        "device_id": 4660,
        "subsystem_vendor_id": 4163,
        "subsystem_device_id": 7123,
        "revision_id": 161
      },
      "vbios_version": "1.0",
      "driver_version": "2"
    },
    "values": {},
    "modifications": [
      {
        "kind": "rom_override_present",
        "description": "Override values are in the key.",
        "evidence": "2 value(s): romOverride00, romOverride01"
      },
      {
        "kind": "other_tool_state",
        "description": "UNVERIFIED hint: the previous app left an override journal on this machine.",
        "evidence": "romoverride-journal.json (1923 bytes, JSON array with 7 entries)"
      }
    ],
    "trusted": false,
    "recorded_at_unix_s": 1762790100
  }
]"#;

fn key(driver: &str) -> BaselineKey {
    BaselineKey {
        pci: Some(PciIds {
            vendor_id: 0x10DE,
            device_id: 0x1234,
            subsystem_vendor_id: None,
            subsystem_device_id: None,
            revision_id: None,
        }),
        vbios_version: Some("1.0".into()),
        driver_version: Some(driver.into()),
    }
}

fn found() -> ExternalModification {
    ExternalModification {
        kind: ModificationKind::RomOverridePresent,
        description: "Override values are in the key.".into(),
        evidence: "2 value(s)".into(),
    }
}

fn clean(driver: &str, at: u64) -> Baseline {
    let mut values = BTreeMap::new();
    let value = BaselineValue { value: Some(2_000), provenance: Provenance::HardwareDefault };
    values.insert(BaselineValueId::new("power_limit_default_mw"), value);
    Baseline::new(key(driver), values, Vec::new(), at)
}

fn untrusted(driver: &str, at: u64) -> Baseline {
    Baseline::new(key(driver), BTreeMap::new(), vec![found()], at)
}

fn seen(driver: &str, boot_session: u64) -> SeenClean {
    SeenClean { key: key(driver), boot_session }
}

fn text(file: &StoredBaselines) -> String {
    String::from_utf8(file.encode().unwrap()).unwrap()
}

#[test]
fn a_file_written_before_reads_as_it_did_and_is_written_back_byte_for_byte() {
    let file = StoredBaselines::decode(WRITTEN_BEFORE.as_bytes()).unwrap();
    assert!(file.seen_clean.is_empty());
    let [first, second] = &file.baselines[..] else { panic!("two baselines: {file:?}") };
    // What it meant then is what it means now.
    assert!(first.is_trusted() && first.notes.is_empty());
    assert_eq!(first.key, key("1"));
    let default = &first.values[&BaselineValueId::new("power_limit_default_mw")];
    assert_eq!((default.value, default.provenance), (Some(2_000), Provenance::HardwareDefault));
    let unread = &first.values[&BaselineValueId::new("power_limit_current_mw")];
    assert_eq!((unread.value, unread.provenance), (None, Provenance::Unknown));
    // The journal was a modification then, and for that baseline it stays
    // one: it is not turned into a note behind anybody's back.
    assert!(!second.is_trusted());
    assert_eq!(second.modifications.len(), 2);
    assert_eq!(second.modifications[1].kind, ModificationKind::OtherToolState);
    assert!(second.notes.is_empty());
    assert_eq!(second.key.pci.unwrap().revision_id, Some(0xA1));
    // Each is the current baseline of its key, as "the first wins" had it.
    assert_eq!(file.current(&first.key), Some(first));
    assert_eq!(file.current(&second.key), Some(second));
    assert_eq!(text(&file), WRITTEN_BEFORE);
    // What the old build would have written for these baselines is what
    // this one writes.
    let old_way = serde_json::to_string_pretty(&file.baselines).unwrap();
    assert_eq!(old_way, WRITTEN_BEFORE);
    let as_list: Vec<Baseline> = serde_json::from_str(&text(&file)).unwrap();
    assert_eq!(as_list, file.baselines);
}

#[test]
fn the_current_baseline_of_a_key_is_the_first_trusted_one_otherwise_the_first() {
    let (first, second) = (untrusted("1", 1), untrusted("1", 2));
    let (trusted, later, other) = (clean("1", 3), clean("1", 4), clean("2", 5));
    let all = [first.clone(), other.clone(), second.clone(), trusted.clone(), later.clone()];
    assert_eq!(current_at(&all, &key("1")), Some(3));
    assert_eq!(current_at(&all, &key("2")), Some(1));
    assert_eq!(current_at(&all, &key("3")), None);
    assert_eq!(current_at(&all[..3], &key("1")), Some(0), "none is trusted: the first");
    assert_eq!(current_at(&[trusted.clone(), first.clone()], &key("1")), Some(0));
    assert_eq!(current_at(&[] as &[Baseline], &key("1")), None);
    // A baseline whose flag says "trusted" over a list of modifications is
    // not trusted, and does not get in front of anything.
    let mut forged = untrusted("1", 0);
    forged.trusted = true;
    assert_eq!(current_at(&[first.clone(), forged, trusted.clone()], &key("1")), Some(2));
    let file = StoredBaselines { baselines: all.to_vec(), seen_clean: Vec::new() };
    assert_eq!(file.current(&key("1")), Some(&trusted));
    assert_eq!(file.current(&key("3")), None);
}

#[test]
fn a_retaken_baseline_and_a_sighting_survive_the_file() {
    let (old, new) = (untrusted("1", 10), clean("1", 20));
    let waiting = untrusted("2", 30);
    let file = StoredBaselines {
        baselines: vec![old.clone(), waiting.clone(), new.clone()],
        seen_clean: vec![seen("2", MONDAY)],
    };
    let written = text(&file);
    assert_eq!(StoredBaselines::decode(written.as_bytes()).unwrap(), file);
    // The sighting is one more member of the baseline it belongs with, and
    // no other baseline carries it.
    let json: serde_json::Value = serde_json::from_str(&written).unwrap();
    assert_eq!(json[1]["seen_clean_in_boot_session"], MONDAY);
    assert_eq!(json[1]["trusted"], false);
    assert!(json[0].get("seen_clean_in_boot_session").is_none());
    assert!(json[2].get("seen_clean_in_boot_session").is_none());
    // A build that knows neither still reads every baseline, in order.
    let as_list: Vec<Baseline> = serde_json::from_str(&written).unwrap();
    assert_eq!(as_list, file.baselines);
    assert_eq!(file.seen_clean_in(&key("2")), Some(MONDAY));
    assert_eq!(file.seen_clean_in(&key("1")), None);
}

#[test]
fn a_sighting_belongs_with_the_untrusted_current_baseline_and_nowhere_else() {
    let (old, new, other) = (untrusted("1", 10), clean("1", 20), clean("2", 5));
    // Not written: the key's current baseline is trusted (it was taken
    // again, or always was), or the key has no baseline at all.
    let file = StoredBaselines {
        baselines: vec![old.clone(), new.clone(), other.clone()],
        seen_clean: vec![seen("1", MONDAY), seen("2", MONDAY), seen("3", MONDAY)],
    };
    assert!(!text(&file).contains("seen_clean_in_boot_session"));
    // Not read: on a baseline that is trusted, and on one that is kept
    // behind another.
    let mut json = serde_json::to_value(vec![&old, &untrusted("1", 11), &other]).unwrap();
    for at in 0..3 {
        json[at]["seen_clean_in_boot_session"] = serde_json::json!(MONDAY + at as u64);
    }
    let read = StoredBaselines::decode(json.to_string().as_bytes()).unwrap();
    assert_eq!(read.seen_clean, [seen("1", MONDAY)]);
    assert_eq!(read.baselines.len(), 3);
    // A member that says nothing reads as none.
    json[0]["seen_clean_in_boot_session"] = serde_json::Value::Null;
    assert!(StoredBaselines::decode(json.to_string().as_bytes()).unwrap().seen_clean.is_empty());

    // Setting replaces, and forgetting removes.
    let mut file = StoredBaselines { baselines: vec![old], seen_clean: Vec::new() };
    file.set_seen_clean(&key("1"), Some(MONDAY));
    file.set_seen_clean(&key("1"), Some(MONDAY + 1));
    assert_eq!(file.seen_clean, [seen("1", MONDAY + 1)]);
    assert!(text(&file).contains("seen_clean_in_boot_session"));
    file.set_seen_clean(&key("1"), None);
    assert!(file.seen_clean.is_empty());
}

#[test]
fn what_is_not_a_list_of_baselines_is_refused_and_notes_are_kept() {
    for garbage in ["not json", "{}", r#"[{"key": 1}]"#, r#"{"baselines": []}"#] {
        assert!(StoredBaselines::decode(garbage.as_bytes()).is_err(), "{garbage}");
    }
    assert_eq!(StoredBaselines::decode(b"[]").unwrap(), StoredBaselines::default());
    assert_eq!(text(&StoredBaselines::default()), "[]");
    // A baseline's notes go to the file and come back, between the
    // modifications and the trust flag, where a baseline alone has them.
    let mut noted = clean("1", 10);
    noted.add_note(ExternalModification {
        kind: ModificationKind::OtherToolState,
        description: "The previous app left an override journal on this machine.".into(),
        evidence: "romoverride-journal.json".into(),
    });
    let file = StoredBaselines { baselines: vec![noted.clone()], seen_clean: Vec::new() };
    let written = text(&file);
    assert_eq!(written, serde_json::to_string_pretty(&vec![&noted]).unwrap());
    let read = StoredBaselines::decode(written.as_bytes()).unwrap();
    assert_eq!(read.baselines[0].notes, noted.notes);
    assert!(read.baselines[0].is_trusted());
}
