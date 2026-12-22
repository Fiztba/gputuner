use std::fs;
use std::path::PathBuf;

use gt_core::identity::PciIds;
use gt_core::{profile_id_from, ProfileState, TuningValues};
use gt_platform::secure_dir::{self, Kind};

use super::*;
use crate::tuning::store::ensure_dir;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gt-engine-profiles-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

/// The machine rule plus the account running the tests.
fn trust() -> Trust {
    Trust::with_current_user().unwrap()
}

fn profile(number: u64, name: &str) -> Profile {
    Profile {
        id: profile_id_from(number),
        name: name.into(),
        gpu_model: PciIds {
            vendor_id: 0x10de,
            device_id: 0x2860,
            subsystem_vendor_id: Some(0x1043),
            subsystem_device_id: None,
            revision_id: Some(0xa1),
        },
        values: TuningValues { gpu_temp_limit_mc: Some(80_000), ..TuningValues::default() },
        automatic: gt_core::Automatic::BOTH,
        can_apply_automatically: true,
        state: ProfileState::Kept,
        state_detail: None,
        created_at_unix_s: 10,
        updated_at_unix_s: 20,
        last_applied_at_unix_s: Some(15),
        tests: gt_core::validation::ProfileTests::default(),
    }
}

fn names(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> =
        fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

/// Puts `bytes` where the profiles file is, the way the store writes.
fn plant(dir: &std::path::Path, name: &str, bytes: &[u8]) {
    secure_dir::write_file(dir, name, &trust(), Kind::Data, bytes).unwrap();
}

#[test]
fn profiles_go_to_disk_and_come_back_the_same() {
    let dir = temp_dir("round-trip");
    // Nothing there: no profiles, and nothing is created by reading.
    assert!(load_profiles(&dir, &trust()).unwrap().is_empty());
    assert!(!dir.exists());
    ensure_dir(&dir, &trust()).unwrap();
    let mut failed = profile(2, "Cooler");
    failed.state = ProfileState::Failed;
    failed.state_detail = Some("it was dropped".into());
    failed.automatic = gt_core::Automatic::NONE;
    let list = vec![profile(1, "Quiet"), failed];
    save_profiles(&dir, &trust(), &list).unwrap();
    assert_eq!(names(&dir), [PROFILES_FILE], "the temporary file is gone");
    assert_eq!(load_profiles(&dir, &trust()).unwrap(), list);
    // Plain JSON with a version, in the wire's own shape.
    let json: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join(PROFILES_FILE)).unwrap()).unwrap();
    assert_eq!(json["version"], 1);
    assert_eq!(json["profiles"][0], serde_json::to_value(&list[0]).unwrap());
    assert_eq!(json["profiles"][1]["state"], "failed");
    // An empty list is written as one, and the file stays.
    save_profiles(&dir, &trust(), &[]).unwrap();
    assert!(load_profiles(&dir, &trust()).unwrap().is_empty());
    assert_eq!(names(&dir), [PROFILES_FILE]);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn what_may_be_applied_at_start_is_worked_out_and_never_taken_from_the_file() {
    let dir = temp_dir("computed");
    ensure_dir(&dir, &trust()).unwrap();
    // A file that claims a profile of no values is safe at start, and marks
    // it; and one that says a safe profile is not.
    let mut unsafe_marked = profile(1, "Nothing");
    unsafe_marked.values = TuningValues::default();
    let mut understated = profile(2, "Quiet");
    understated.can_apply_automatically = false;
    understated.automatic = gt_core::Automatic::NONE;
    save_profiles(&dir, &trust(), &[unsafe_marked, understated]).unwrap();
    let loaded = load_profiles(&dir, &trust()).unwrap();
    assert!(!loaded[0].can_apply_automatically && !loaded[0].automatic.any());
    assert!(loaded[1].can_apply_automatically && !loaded[1].automatic.any());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_profiles_file_that_cannot_be_used_is_refused_and_left_untouched() {
    let dir = temp_dir("unusable");
    ensure_dir(&dir, &trust()).unwrap();
    let stored = |profiles: Vec<Profile>| {
        serde_json::to_vec(&StoredProfiles { version: 1, profiles, override_marks: Vec::new() }).unwrap()
    };
    let mut no_id = profile(1, "Quiet");
    no_id.id = "quiet".into();
    let too_many: Vec<Profile> =
        (0..=gt_core::MAX_PROFILES as u64).map(|n| profile(n, &format!("p{n}"))).collect();
    let cases: [(Vec<u8>, &str); 6] = [
        (b"{broken".to_vec(), "it is not valid"),
        (br#"{"version":2,"profiles":[]}"#.to_vec(), "version 2"),
        (b"[]".to_vec(), "it is not valid"),
        (stored(vec![no_id]), "profile 1 has no usable id"),
        (stored(vec![profile(7, "A"), profile(7, "B")]), "the id p-0000000000000007 is there twice"),
        (stored(too_many), "it holds 65 profiles, more than the 64 kept"),
    ];
    for (bytes, reason) in cases {
        plant(&dir, PROFILES_FILE, &bytes);
        let error = load_profiles(&dir, &trust()).unwrap_err();
        assert!(matches!(error, TuningStoreError::Unusable { .. }), "{error}");
        let text = error.to_string();
        assert!(text.contains(PROFILES_FILE) && text.contains("left untouched"), "{text}");
        assert!(text.contains(reason), "`{reason}` is missing from: {text}");
        assert!(!text.to_lowercase().contains("repair"), "{text}");
        assert!(!error.needs_administrator_rights());
        assert_eq!(fs::read(dir.join(PROFILES_FILE)).unwrap(), bytes);
    }
    // The record of start-up applies is judged on its own.
    assert_eq!(load_start_records(&dir, &trust()).unwrap(), StartRecords::default());

    // Neither file is read past 1 MiB: the size is judged before a byte is.
    let cap = crate::tuning::store::MAX_TUNING_FILE_BYTES;
    assert_eq!(cap, 1024 * 1024);
    let oversized = vec![b' '; usize::try_from(cap).unwrap() + 1];
    for name in [PROFILES_FILE, START_APPLY_FILE] {
        plant(&dir, name, &oversized);
    }
    let too_large = |error: TuningStoreError| {
        let over_cap = matches!(
            &error,
            TuningStoreError::Io { source: secure_dir::SecureDirError::TooLarge { max, .. }, .. }
                if *max == cap
        );
        assert!(over_cap, "{error}");
    };
    too_large(load_profiles(&dir, &trust()).unwrap_err());
    too_large(load_start_records(&dir, &trust()).unwrap_err());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_folder_that_is_not_trusted_is_neither_read_nor_written() {
    // An ordinary folder, as any user could make under ProgramData, judged
    // by the rule the service uses.
    let dir = temp_dir("planted");
    fs::create_dir_all(&dir).unwrap();
    let planted = serde_json::to_vec(&StoredProfiles { version: 1, profiles: vec![profile(1, "Hot")], override_marks: Vec::new() });
    fs::write(dir.join(PROFILES_FILE), planted.as_ref().unwrap()).unwrap();
    let machine = Trust::machine();
    let error = load_profiles(&dir, &machine).unwrap_err();
    assert!(matches!(&error, TuningStoreError::Untrusted { path, .. } if path == &dir), "{error}");
    assert!(!error.needs_administrator_rights(), "rights do not cure an untrusted folder");
    for refused in [
        save_profiles(&dir, &machine, &[]).unwrap_err(),
        load_start_records(&dir, &machine).unwrap_err(),
        save_start_records(&dir, &machine, &StartRecords::default()).unwrap_err(),
    ] {
        assert!(matches!(refused, TuningStoreError::Untrusted { .. }), "{refused}");
    }
    assert_eq!(names(&dir), [PROFILES_FILE], "nothing was replaced or added");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_marks_made_with_override_are_kept_only_for_marked_profiles() {
    let dir = temp_dir("override-marks");
    ensure_dir(&dir, &trust()).unwrap();
    let (marked, mut unmarked) = (profile(1, "Raised"), profile(2, "Quiet"));
    unmarked.automatic = gt_core::Automatic::NONE;
    let gone = profile_id_from(3);
    let marks = [marked.id.clone(), unmarked.id.clone(), gone, marked.id.clone()];
    save_stored(&dir, &trust(), &[marked.clone(), unmarked.clone()], &marks).unwrap();
    let stored = load_stored(&dir, &trust()).unwrap();
    assert_eq!(stored.override_marks, [marked.id.clone()]);
    assert_eq!(stored.profiles, [marked.clone(), unmarked.clone()]);
    // Without any, the file has no such field, as a build that knows none
    // writes it; and the plain save writes none.
    save_profiles(&dir, &trust(), &[marked.clone()]).unwrap();
    let raw = fs::read_to_string(dir.join(PROFILES_FILE)).unwrap();
    assert!(!raw.contains("override_marks"), "{raw}");
    assert!(load_stored(&dir, &trust()).unwrap().override_marks.is_empty());
    // A record of a raised start-up apply says so; any other does not.
    let plain = serde_json::to_string(&record("g0", StartPhase::InProgress)).unwrap();
    assert!(!plain.contains("raised"), "{plain}");
    let raised = StartRecord { raised: true, ..record("g0", StartPhase::InProgress) };
    let json = serde_json::to_string(&raised).unwrap();
    assert!(json.contains("\"raised\":true"), "{json}");
    assert_eq!(serde_json::from_str::<StartRecord>(&json).unwrap(), raised);
    fs::remove_dir_all(&dir).unwrap();
}

fn record(gpu: &str, phase: StartPhase) -> StartRecord {
    StartRecord {
        gpu: GpuId::new(gpu),
        profile: profile_id_from(1),
        // A FILETIME value, as the boot-session marker is: past 2^53.
        boot_session: 134_072_352_000_000_123,
        phase,
        at_unix_s: 1_762_790_401,
        raised: false,
    }
}

#[test]
fn the_start_record_holds_one_entry_per_gpu_and_round_trips() {
    let (g0, g1) = (GpuId::new("g0"), GpuId::new("g1"));
    let mut records = StartRecords::default();
    assert!(records.record(&g0).is_none() && !records.clear(&g0));
    records.set(record("g0", StartPhase::InProgress));
    records.set(record("g1", StartPhase::Stopped));
    // A newer record of the same GPU replaces the older one.
    records.set(record("g0", StartPhase::Survived));
    assert_eq!(records.records.len(), 2);
    assert_eq!(records.record(&g0).unwrap().phase, StartPhase::Survived);
    assert_eq!(records.record(&g1).unwrap().phase, StartPhase::Stopped);

    let dir = temp_dir("start-records");
    assert_eq!(load_start_records(&dir, &trust()).unwrap(), StartRecords::default());
    ensure_dir(&dir, &trust()).unwrap();
    save_start_records(&dir, &trust(), &records).unwrap();
    assert_eq!(names(&dir), [START_APPLY_FILE]);
    assert_eq!(load_start_records(&dir, &trust()).unwrap(), records, "the marker comes back exactly");
    let json: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join(START_APPLY_FILE)).unwrap()).unwrap();
    assert_eq!(json["version"], 1);
    let phases: Vec<&str> =
        json["records"].as_array().unwrap().iter().map(|r| r["phase"].as_str().unwrap()).collect();
    assert_eq!(phases, ["stopped", "survived"]);
    assert_eq!(serde_json::to_value(StartPhase::InProgress).unwrap(), "in_progress");
    assert!(records.clear(&g0) && records.record(&g0).is_none());

    // A record this build cannot read is refused, and left as it is.
    plant(&dir, START_APPLY_FILE, br#"{"version":9,"records":[]}"#);
    let error = load_start_records(&dir, &trust()).unwrap_err();
    assert!(matches!(error, TuningStoreError::Unusable { .. }), "{error}");
    assert_eq!(fs::read(dir.join(START_APPLY_FILE)).unwrap(), br#"{"version":9,"records":[]}"#);
    fs::remove_dir_all(&dir).unwrap();
}
