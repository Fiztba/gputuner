use std::fs;
use std::path::PathBuf;

use gt_core::{IncidentKind, TuningIncident, TuningSource, TuningValues};

use super::*;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gt-engine-tuning-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

/// The machine rule plus the account running the tests.
fn trust() -> Trust {
    Trust::with_current_user().unwrap()
}

fn pci(device_id: u16) -> PciIds {
    PciIds {
        vendor_id: 0x10de,
        device_id,
        subsystem_vendor_id: None,
        subsystem_device_id: None,
        revision_id: None,
    }
}

fn entry(gpu: &str, applied_mc: i32) -> JournalEntry {
    JournalEntry {
        gpu: GpuId::new(gpu),
        pci: Some(pci(0x2757)),
        phase: Phase::Pending,
        applied: TuningValues { gpu_temp_limit_mc: Some(applied_mc), ..TuningValues::default() },
        before: TuningValues { gpu_temp_limit_mc: Some(87_000), ..TuningValues::default() },
        applied_at_unix_s: 1_762_790_401,
        source: TuningSource::Manual,
        profile: None,
        boot_session: Some(BootSession { started_unix_s: 1_762_700_000 }),
        platform_target_before_mw: None,
        vf_shape_asked: None,
    }
}

#[test]
fn the_target_from_before_is_written_only_when_there_is_one_and_read_back_as_it_was() {
    let plain = entry("g0", 80_000);
    let json = serde_json::to_string(&plain).unwrap();
    assert!(!json.contains("platform_target_before_mw"), "{json}");
    assert_eq!(serde_json::from_str::<JournalEntry>(&json).unwrap(), plain);
    let raised = JournalEntry { platform_target_before_mw: Some(175_000), ..plain };
    let json = serde_json::to_string(&raised).unwrap();
    assert!(json.contains("\"platform_target_before_mw\":175000"), "{json}");
    assert_eq!(serde_json::from_str::<JournalEntry>(&json).unwrap(), raised);
}

#[test]
fn a_raised_value_counts_while_the_entry_holds_it_and_goes_with_the_entry() {
    let g0 = GpuId::new("g0");
    let power = |mw: u32| TuningValues { power_limit_mw: Some(mw), ..TuningValues::default() };
    let raised = |mw: i64| RaisedValue {
        gpu: g0.clone(),
        control: ControlId::PowerLimit,
        value: mw,
        factory_max: 175_000,
    };
    let mut journal = Journal::default();
    // None recorded: none in the file either, so that it reads the same to
    // a build that knows no raised values.
    journal.set_entry(JournalEntry { applied: power(190_000), ..entry("g0", 80_000) });
    assert!(journal.raised_of(&g0).is_empty());
    assert!(!serde_json::to_string(&journal).unwrap().contains("raised"));
    journal.set_raised(&g0, &[ControlId::PowerLimit], vec![raised(190_000)]);
    assert_eq!(journal.raised_of(&g0), [raised(190_000)]);
    // Through a change of the entry's phase, and through an apply of another
    // control on top of it.
    let mut applied = journal.entry(&g0).unwrap().clone();
    applied.phase = Phase::Applied;
    applied.applied.gpu_temp_limit_mc = Some(80_000);
    journal.set_entry(applied.clone());
    journal.set_raised(&g0, &[ControlId::GpuTempLimit], Vec::new());
    assert_eq!(journal.raised_of(&g0), [raised(190_000)]);
    let json = serde_json::to_string(&journal).unwrap();
    assert_eq!(serde_json::from_str::<Journal>(&json).unwrap(), journal);
    // Not once the entry holds another value for the control: put back in
    // part, or applied again at or below the factory maximum.
    journal.set_entry(JournalEntry { applied: power(170_000), ..applied.clone() });
    assert!(journal.raised_of(&g0).is_empty());
    journal.set_entry(applied);
    journal.set_raised(&g0, &[ControlId::PowerLimit], Vec::new());
    assert!(journal.raised_of(&g0).is_empty(), "an apply of the control at or below replaces it");
    // Closing the entry takes what is recorded with it.
    journal.set_raised(&g0, &[ControlId::PowerLimit], vec![raised(190_000)]);
    assert!(journal.close_entry(&g0));
    assert!(journal.raised.is_empty() && journal.raised_of(&g0).is_empty());
}

fn incident(detail: &str) -> TuningIncident {
    TuningIncident { at_unix_s: 5, kind: IncidentKind::Dropped, detail: detail.into() }
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> =
        fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

#[test]
fn a_journal_holds_one_entry_and_one_incident_per_gpu() {
    let (g0, g1) = (GpuId::new("g0"), GpuId::new("g1"));
    let mut journal = Journal::default();
    assert_eq!(journal.version, TUNING_FILE_VERSION);
    assert!(journal.entry(&g0).is_none() && journal.incident(&g0).is_none());
    journal.set_entry(entry("g0", 80_000));
    journal.set_entry(entry("g1", 79_000));
    // A newer entry of the same GPU replaces the older one.
    journal.set_entry(entry("g0", 78_000));
    assert_eq!(journal.entries.len(), 2);
    assert_eq!(journal.entry(&g0).unwrap().applied.gpu_temp_limit_mc, Some(78_000));
    assert_eq!(journal.entry(&g1).unwrap().applied.gpu_temp_limit_mc, Some(79_000));
    journal.set_incident(&g0, incident("first"));
    journal.set_incident(&g0, incident("second"));
    journal.set_incident(&g1, incident("other"));
    assert_eq!(journal.incidents.len(), 2);
    assert_eq!(journal.incident(&g0).unwrap().detail, "second");
    // Closing an entry keeps the incident, and says whether there was one.
    assert!(journal.close_entry(&g0));
    assert!(!journal.close_entry(&g0));
    assert!(journal.entry(&g0).is_none() && journal.entry(&g1).is_some());
    assert_eq!(journal.incident(&g0).unwrap().detail, "second");
}

#[test]
fn the_journal_goes_to_disk_and_comes_back_the_same() {
    let dir = temp_dir("journal");
    // Nothing there: an empty journal, and nothing is created by reading.
    assert_eq!(load_journal(&dir, &trust()).unwrap(), Journal::default());
    assert!(!dir.exists());
    ensure_dir(&dir, &trust()).unwrap();
    assert_eq!(load_journal(&dir, &trust()).unwrap(), Journal::default());
    assert!(names(&dir).is_empty());

    let mut journal = Journal::default();
    journal.set_entry(entry("g0", 80_000));
    journal.set_incident(&GpuId::new("g0"), incident("it was gone"));
    save_journal(&dir, &trust(), &journal).unwrap();
    assert_eq!(names(&dir), [JOURNAL_FILE], "the temporary file is gone");
    assert_eq!(load_journal(&dir, &trust()).unwrap(), journal);
    // What is on disk is plain JSON with the fields the contract names.
    let json: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join(JOURNAL_FILE)).unwrap()).unwrap();
    let stored = &json["entries"][0];
    assert_eq!(json["version"], 1);
    assert_eq!(stored["phase"], "pending");
    assert_eq!(stored["applied"], serde_json::json!({"gpu_temp_limit_mc": 80000}));
    assert_eq!(stored["before"], serde_json::json!({"gpu_temp_limit_mc": 87000}));
    assert_eq!(stored["boot_session"]["started_unix_s"], 1_762_700_000_u64);
    assert_eq!(stored["source"], "manual");
    assert_eq!(json["incidents"][0]["incident"]["kind"], "dropped");

    // Clearing the journal writes an empty one; the file stays.
    journal.close_entry(&GpuId::new("g0"));
    save_journal(&dir, &trust(), &journal).unwrap();
    assert!(load_journal(&dir, &trust()).unwrap().entries.is_empty());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_entry_names_its_profile_and_a_journal_without_profiles_still_reads() {
    let dir = temp_dir("journal-profile");
    ensure_dir(&dir, &trust()).unwrap();
    // A journal as the build before profiles wrote it: no `profile` field.
    let older = br#"{"version":1,"incidents":[],"entries":[{
        "gpu":"g0","pci":null,"phase":"applied","applied":{"gpu_temp_limit_mc":80000},
        "before":{"gpu_temp_limit_mc":87000},"applied_at_unix_s":1,"source":"manual",
        "boot_session":null}]}"#;
    gt_platform::secure_dir::write_file(&dir, JOURNAL_FILE, &trust(), Kind::Data, older).unwrap();
    let mut journal = load_journal(&dir, &trust()).unwrap();
    let g0 = GpuId::new("g0");
    assert_eq!(journal.entry(&g0).unwrap().profile, None);
    // Written back, an entry applied by hand still has no such field, so
    // that the older build reads it as before.
    save_journal(&dir, &trust(), &journal).unwrap();
    let text = fs::read_to_string(dir.join(JOURNAL_FILE)).unwrap();
    assert!(!text.contains("profile"), "{text}");

    // An entry applied from a profile, or at start, says so.
    let mut from_profile = entry("g0", 80_000);
    from_profile.source = TuningSource::StartUp;
    from_profile.profile = Some("p-3f9a1c0e5b7d2a41".into());
    journal.set_entry(from_profile.clone());
    save_journal(&dir, &trust(), &journal).unwrap();
    assert_eq!(load_journal(&dir, &trust()).unwrap().entry(&g0), Some(&from_profile));
    let json: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join(JOURNAL_FILE)).unwrap()).unwrap();
    assert_eq!(json["entries"][0]["source"], "start_up");
    assert_eq!(json["entries"][0]["profile"], "p-3f9a1c0e5b7d2a41");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_file_that_cannot_be_understood_is_refused_and_left_untouched() {
    let dir = temp_dir("unusable");
    ensure_dir(&dir, &trust()).unwrap();
    save_journal(&dir, &trust(), &Journal::default()).unwrap();
    let file = dir.join(JOURNAL_FILE);
    let a_newer_build = br#"{"version":2,"entries":[],"incidents":[]}"#;
    let a_control_this_build_does_not_know = br#"{"version":1,"incidents":[],"entries":[{
        "gpu":"g0","pci":null,"phase":"applied","applied":{"core_voltage_uv":900000},
        "before":{},"applied_at_unix_s":1,"source":"manual","boot_session":null}]}"#;
    let cases: [&[u8]; 4] =
        [b"{broken", a_newer_build, a_control_this_build_does_not_know, b"[]"];
    for bytes in cases {
        // Written the way the store writes, so that only the content is odd.
        gt_platform::secure_dir::write_file(&dir, JOURNAL_FILE, &trust(), Kind::Data, bytes).unwrap();
        let error = load_journal(&dir, &trust()).unwrap_err();
        assert!(matches!(error, TuningStoreError::Unusable { .. }), "{error}");
        let text = error.to_string();
        assert!(text.contains(JOURNAL_FILE) && text.contains("left untouched"), "{text}");
        assert!(!text.to_lowercase().contains("repair"), "{text}");
        assert!(!error.needs_administrator_rights());
        assert_eq!(fs::read(&file).unwrap(), bytes);
    }
    let error = load_journal(&dir, &trust()).unwrap_err().to_string();
    assert!(error.contains("not valid"), "{error}");
    gt_platform::secure_dir::write_file(&dir, JOURNAL_FILE, &trust(), Kind::Data, a_newer_build)
        .unwrap();
    let error = load_journal(&dir, &trust()).unwrap_err().to_string();
    assert!(error.contains("version 2") && error.contains("reads version 1"), "{error}");
    // The other file is judged on its own.
    assert_eq!(load_confirmed(&dir, &trust()).unwrap(), Confirmed::default());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_folder_that_is_not_trusted_is_neither_read_nor_written() {
    // An ordinary folder, as any user could make under ProgramData before
    // the service first runs, judged by the rule the service uses.
    let dir = temp_dir("planted");
    fs::create_dir_all(&dir).unwrap();
    let mut planted = Journal::default();
    planted.set_entry(entry("g0", 80_000));
    let bytes = serde_json::to_vec(&planted).unwrap();
    fs::write(dir.join(JOURNAL_FILE), &bytes).unwrap();
    let machine = Trust::machine();

    let error = load_journal(&dir, &machine).unwrap_err();
    assert!(matches!(&error, TuningStoreError::Untrusted { path, .. } if path == &dir), "{error}");
    assert!(!error.needs_administrator_rights(), "rights do not cure an untrusted folder");
    let text = error.to_string();
    assert!(text.contains("is not trusted and is not used"), "{text}");
    assert!(!text.to_lowercase().contains("repair"), "{text}");
    assert!(matches!(ensure_dir(&dir, &machine), Err(TuningStoreError::Untrusted { .. })));
    let refused = save_journal(&dir, &machine, &Journal::default()).unwrap_err();
    assert!(matches!(refused, TuningStoreError::Untrusted { .. }), "{refused}");
    assert!(matches!(load_confirmed(&dir, &machine), Err(TuningStoreError::Untrusted { .. })));
    let refused = save_confirmed(&dir, &machine, &Confirmed::default()).unwrap_err();
    assert!(matches!(refused, TuningStoreError::Untrusted { .. }), "{refused}");
    // Nothing was read into use, replaced or added.
    assert_eq!(fs::read(dir.join(JOURNAL_FILE)).unwrap(), bytes);
    assert_eq!(names(&dir), [JOURNAL_FILE]);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_old_apps_folders_are_never_written() {
    let root = temp_dir("legacy");
    for name in gt_platform::dirs::LEGACY_DIR_NAMES {
        let dir = root.join(name);
        let refused = |error: TuningStoreError| {
            assert!(matches!(&error, TuningStoreError::LegacyDirectory { .. }), "{error}");
            assert!(error.to_string().contains("belongs to the previous app"), "{error}");
        };
        refused(ensure_dir(&dir, &trust()).unwrap_err());
        refused(save_journal(&dir, &trust(), &Journal::default()).unwrap_err());
        refused(save_confirmed(&dir, &trust(), &Confirmed::default()).unwrap_err());
    }
    assert!(!root.exists(), "nothing was created on the way");
}

#[test]
fn a_write_is_confirmed_for_one_model_branch_and_control() {
    let mut confirmed = Confirmed::default();
    let (model, other_model) = (pci(0x2757), pci(0x2860));
    let limit = ControlId::GpuTempLimit;
    assert!(!confirmed.holds(Some(&model), Some("r621_02"), limit));
    assert!(confirmed.add(Some(&model), Some("r621_02"), limit, 10));
    assert!(confirmed.holds(Some(&model), Some("r621_02"), limit));
    // Another model, another branch and another control are not confirmed.
    assert!(!confirmed.holds(Some(&other_model), Some("r621_02"), limit));
    assert!(!confirmed.holds(Some(&model), Some("r630_01"), limit));
    assert!(!confirmed.holds(Some(&model), Some("r621_02"), ControlId::PowerLimit));
    // Recording it again adds nothing and keeps the first date.
    assert!(confirmed.add(Some(&model), Some("r621_02"), limit, 99));
    assert_eq!(confirmed.writes.len(), 1);
    assert_eq!(confirmed.writes[0].confirmed_at_unix_s, 10);
    // A model or a branch that is not known is never confirmed.
    assert!(!confirmed.add(None, Some("r621_02"), limit, 10));
    assert!(!confirmed.add(Some(&model), None, limit, 10));
    assert!(!confirmed.holds(None, Some("r621_02"), limit));
    assert!(!confirmed.holds(Some(&model), None, limit));
    assert!(!confirmed.holds(None, None, limit));
    assert_eq!(confirmed.writes.len(), 1);
}

#[test]
fn confirmed_writes_go_to_disk_and_come_back_the_same() {
    let dir = temp_dir("confirmed");
    assert_eq!(load_confirmed(&dir, &trust()).unwrap(), Confirmed::default());
    ensure_dir(&dir, &trust()).unwrap();
    let mut confirmed = Confirmed::default();
    confirmed.add(Some(&pci(0x2757)), Some("r621_02"), ControlId::GpuTempLimit, 10);
    save_confirmed(&dir, &trust(), &confirmed).unwrap();
    assert_eq!(load_confirmed(&dir, &trust()).unwrap(), confirmed);
    assert_eq!(names(&dir), [CONFIRMED_FILE]);
    let json: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join(CONFIRMED_FILE)).unwrap()).unwrap();
    assert_eq!(json["writes"][0]["control"], "gpu_temp_limit");
    assert_eq!(json["writes"][0]["driver_branch"], "r621_02");
    assert_eq!(json["writes"][0]["pci"]["device_id"], 0x2757);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn only_a_refusal_by_windows_is_cured_by_administrator_rights() {
    let denied = || std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    let path = PathBuf::from("x");
    let cured = [
        TuningStoreError::NotCreated {
            path: path.clone(),
            source: SecureDirError::Api { call: "CreateDirectoryW", code: 0x8007_0005 },
        },
        TuningStoreError::Io { path: path.clone(), source: SecureDirError::Open(denied()) },
    ];
    assert!(cured.iter().all(TuningStoreError::needs_administrator_rights));
    let not_cured = [
        TuningStoreError::Untrusted { path: path.clone(), source: SecureDirError::NoDacl },
        TuningStoreError::UntrustedFile { path: path.clone(), source: SecureDirError::NoDacl },
        TuningStoreError::Unusable { path: path.clone(), reason: "x".into() },
        TuningStoreError::LegacyDirectory { path: path.clone() },
        TuningStoreError::Io { path, source: SecureDirError::TooLarge { size: 2, max: 1 } },
    ];
    assert!(!not_cured.iter().any(TuningStoreError::needs_administrator_rights));
}
