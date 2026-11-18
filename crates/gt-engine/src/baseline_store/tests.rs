use std::fs;

use super::*;
use crate::testing::{identity, Fake};

/// The machine rule plus the account running the tests, which owns what it
/// creates in the temporary folder.
fn trust() -> Trust {
    Trust::with_current_user().unwrap()
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gt-engine-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn built(driver: &str, fake: &Fake, note: Option<&ExternalModification>) -> Built {
    build_baseline(fake, &identity("g0", 0x10de, driver), None, note, 42)
}

/// A backend that finds override values in the GPU's driver key.
fn modified() -> Fake {
    let found = ExternalModification {
        kind: ModificationKind::RomOverridePresent,
        description: "Another tool has stored power-ceiling override values in this GPU's \
                      driver key."
            .into(),
        evidence: "2 value(s): romOverride00, romOverride01".into(),
    };
    Fake { modifications: vec![found], ..Fake::default() }
}

fn baseline(driver: &str) -> Baseline {
    built(driver, &Fake::default(), None).baseline
}

/// A baseline file as another account could plant it: it claims to be the
/// trusted factory record for the GPU's key, with values of its choosing.
fn forged(driver: &str) -> Vec<u8> {
    let mut forged = baseline(driver);
    let id = BaselineValueId::new("power_limit_default_mw");
    forged.values.insert(id, BaselineValue { value: Some(999_000), provenance: Provenance::HardwareDefault });
    assert!(forged.trusted);
    serde_json::to_vec(&vec![forged]).unwrap()
}

#[test]
fn clean_machine_gives_a_trusted_complete_baseline_with_provenance() {
    let built = built("1", &Fake::default(), None);
    assert!(built.is_complete() && built.errors.is_empty());
    let b = built.baseline;
    assert!(b.trusted);
    assert_eq!(b.recorded_at_unix_s, 42);
    let get = |id: &str| b.values[&BaselineValueId::new(id)];
    assert_eq!(get("power_limit_default_mw").value, Some(2_000));
    assert_eq!(get("power_limit_default_mw").provenance, Provenance::HardwareDefault);
    assert_eq!(get("power_limit_current_mw").provenance, Provenance::ObservedCurrent);
    assert!(!b.values.contains_key(&BaselineValueId::new("temp_limit_default_mc")));
}

#[test]
fn the_old_apps_journal_is_a_note_and_the_baseline_stays_trusted() {
    let note = summarise_legacy_journal(Path::new("old.json"), br#"{"a":1,"b":[2]}"#);
    let with_note = built("1", &Fake::default(), Some(&note));
    // It is listed, and it proves nothing about the machine as it is now.
    assert_eq!(with_note.baseline.notes, [note.clone()]);
    assert!(with_note.baseline.modifications.is_empty());
    assert!(with_note.baseline.trusted && with_note.baseline.is_trusted());
    assert!(with_note.is_complete() && !with_note.modification_found);
    // So the factory values of such a machine can be used for a reset.
    let default = BaselineValueId::new("power_limit_default_mw");
    assert_eq!(with_note.baseline.reset_value(&default).value(), Some(2_000));
    // Without a journal there is no note, and nothing else differs.
    let plain = built("1", &Fake::default(), None);
    assert!(plain.baseline.notes.is_empty());
    assert_eq!(plain.baseline.values, with_note.baseline.values);
    // A journal that could not be read is a note just the same.
    let unread = ExternalModification {
        kind: ModificationKind::OtherToolState,
        description: "The journal is present but could not be read.".into(),
        evidence: "old.json (present, not readable: it is too large)".into(),
    };
    let unreadable = built("1", &Fake::default(), Some(&unread));
    assert_eq!(unreadable.baseline.notes, [unread]);
    assert!(unreadable.baseline.is_trusted());
}

#[test]
fn values_in_the_key_and_a_failed_check_still_make_a_baseline_untrusted() {
    // Override values that are in the key now are what the backend finds,
    // journal or no journal.
    let note = summarise_legacy_journal(Path::new("old.json"), b"[1]");
    for journal in [None, Some(&note)] {
        let found = built("1", &modified(), journal);
        assert!(!found.baseline.trusted && !found.baseline.is_trusted());
        let [entry] = &found.baseline.modifications[..] else {
            panic!("one modification: {:?}", found.baseline.modifications)
        };
        assert_eq!(entry.kind, ModificationKind::RomOverridePresent);
        assert!(found.modification_found);
        assert_eq!(found.baseline.notes.len(), usize::from(journal.is_some()));
        // Untrusted, but everything could be read: it may be stored.
        assert!(found.is_complete());
        let default = BaselineValueId::new("power_limit_default_mw");
        assert_eq!(found.baseline.reset_value(&default).value(), None);
    }

    let failing = Fake { modification_error: Some(GpuError::other("denied")), ..Fake::default() };
    let unchecked = built("1", &failing, None);
    assert!(!unchecked.baseline.trusted);
    assert_eq!(unchecked.baseline.modifications[0].kind, ModificationKind::Other);
    assert_eq!(unchecked.errors.len(), 1);
    // The check did not complete: that is not a modification that was found.
    assert!(!unchecked.modification_found);
    let reason = unchecked.held_back.expect("a failed check holds the baseline back");
    assert!(reason.contains("modifications could not be read (denied)"), "{reason}");
}

#[test]
fn a_fallback_gpus_baseline_is_untrusted_and_held_back() {
    let reason = GpuError::LibraryUnavailable { library: "nvml.dll".into() };
    // The generic backend reads without error and finds no modification,
    // because it cannot look for any.
    let generic = Fake::default();
    let id = identity("g0", 0x10de, "1");
    let built = build_baseline(&generic, &id, Some(&reason), None, 42);
    assert!(built.errors.is_empty());
    assert!(!built.baseline.trusted, "the check for modifications did not run");
    let [entry] = &built.baseline.modifications[..] else {
        panic!("one entry expected: {:?}", built.baseline.modifications)
    };
    assert_eq!(entry.kind, ModificationKind::Other);
    assert!(entry.description.contains("did not run"), "{}", entry.description);
    assert!(entry.description.contains("vendor backend was not available"), "{}", entry.description);
    assert!(entry.evidence.contains("nvml.dll"), "{}", entry.evidence);
    let held = built.held_back.expect("built while a vendor library was unavailable");
    assert!(held.contains("vendor backend was not available"), "{held}");
    // The check did not run: that is not a modification that was found.
    assert!(!built.modification_found);
    // The same GPU on its own backend, with nothing wrong, is trusted.
    assert!(build_baseline(&generic, &id, None, None, 42).baseline.trusted);
    // The fallback entry comes on top of whatever else was found, and the
    // journal stays a note beside them.
    let note = summarise_legacy_journal(Path::new("old.json"), b"{}");
    let both = build_baseline(&modified(), &id, Some(&reason), Some(&note), 42);
    assert_eq!(both.baseline.modifications.len(), 2);
    assert_eq!(both.baseline.notes, [note]);
    assert!(both.modification_found && !both.is_complete());
}

#[test]
fn only_a_read_that_may_succeed_later_holds_a_baseline_back() {
    assert!(!blocks_storing(&GpuError::not_supported("NVML query")));
    for transient in [
        GpuError::LibraryUnavailable { library: "nvml.dll".into() },
        GpuError::DeviceNotFound,
        GpuError::AccessDenied { what: "x".into() },
        GpuError::vendor_call("NVML", 999),
        GpuError::Timeout { what: "x".into() },
        GpuError::other("backend panicked in limits: boom"),
    ] {
        assert!(blocks_storing(&transient), "{transient}");
    }
    // "Not on this hardware" is an answer: the value is absent for good.
    let absent = Fake { limits_error: Some(GpuError::not_supported("NVML query")), ..Fake::default() };
    let built_absent = built("1", &absent, None);
    assert_eq!(built_absent.errors.len(), 1);
    assert!(built_absent.is_complete());
    // A library that was not up yet is not.
    let racing = Fake {
        limits_error: Some(GpuError::LibraryUnavailable { library: "nvml.dll".into() }),
        ..Fake::default()
    };
    let held = built("1", &racing, None).held_back.expect("held back");
    assert!(held.contains("limits could not be read"), "{held}");
    // The first failure that counts is the one named, not the harmless one.
    let mixed = Fake {
        limits_error: Some(GpuError::not_supported("NVML query")),
        modification_error: Some(GpuError::DeviceNotFound),
        ..Fake::default()
    };
    let held = built("1", &mixed, None).held_back.expect("held back");
    assert!(held.starts_with("modifications could not be read"), "{held}");
}

#[test]
fn an_existing_baseline_for_the_same_key_is_never_overwritten() {
    let (dir, trust) = (temp_dir("keep"), trust());
    assert!(load_stored(&dir, &trust).unwrap().is_empty());
    assert!(!dir.exists(), "loading must not create the folder");
    // Nothing to store: still no folder.
    assert!(persist(&dir, &trust, Vec::new()).unwrap().written_to.is_none());
    assert!(!dir.exists());

    let first = baseline("1");
    let stored = persist(&dir, &trust, vec![first.clone()]).unwrap();
    assert_eq!(stored.written_to, Some(dir.join(BASELINE_FILE)));
    assert_eq!(stored.stored.baselines, [first.clone()]);
    assert!(stored.stored.seen_clean.is_empty());
    // The folder persist made is protected: it passes the check it was
    // created for, and Users hold no write right in it.
    secure_dir::check_dir(&dir, &trust).unwrap();
    let dacl = secure_dir::dir_security(&dir).unwrap().dacl.unwrap();
    let users = dacl.iter().find(|entry| entry.sid == secure_dir::USERS_GROUP_SID).unwrap();
    assert_eq!(users.mask & secure_dir::WRITE_RIGHTS, 0);

    // Same key later, now looking modified: the stored one stays.
    let again = persist(&dir, &trust, vec![built("1", &modified(), None).baseline]);
    let again = again.unwrap();
    assert!(again.written_to.is_none());
    assert_eq!(again.stored.baselines, [first.clone()]);
    // A new driver is a new key: added, old one kept.
    let newer = baseline("2");
    let both = persist(&dir, &trust, vec![newer.clone()]).unwrap();
    assert_eq!(both.stored.baselines, [first.clone(), newer.clone()]);
    assert_eq!(load_stored(&dir, &trust).unwrap(), [first, newer]);
    // No temporary file is left behind.
    assert_eq!(names(&dir), [BASELINE_FILE]);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_planted_baseline_file_in_an_untrusted_folder_is_not_read() {
    // An ordinary folder, as a user could make under ProgramData before the
    // service first runs, holding a forged factory record for the GPU's
    // key. Judged by the machine rule, as the service judges it.
    let dir = temp_dir("planted");
    fs::create_dir_all(&dir).unwrap();
    let planted = forged("1");
    fs::write(dir.join(BASELINE_FILE), &planted).unwrap();
    fs::write(dir.join("baselines.json.tmp"), b"planted temp").unwrap();
    let machine = Trust::machine();

    let refused = load_stored(&dir, &machine).unwrap_err();
    let StoreError::Untrusted { path, .. } = &refused else { panic!("{refused}") };
    assert_eq!(path, &dir);
    let text = refused.to_string();
    assert!(text.contains("is not trusted and is not used"), "{text}");
    assert!(text.contains("`gputuner service install`, which sets it aside"), "{text}");
    assert!(!text.to_lowercase().contains("repair"), "{text}");
    // Storing is refused the same way: the real baseline is not merged into
    // the forged file, and the forged one is not adopted.
    let refused = persist(&dir, &machine, vec![baseline("1")]).unwrap_err();
    assert!(matches!(refused, StoreError::Untrusted { .. }), "{refused}");
    // Nothing was read into use, moved, truncated, replaced or added.
    assert_eq!(fs::read(dir.join(BASELINE_FILE)).unwrap(), planted);
    assert_eq!(fs::read(dir.join("baselines.json.tmp")).unwrap(), b"planted temp");
    assert_eq!(names(&dir), [BASELINE_FILE, "baselines.json.tmp"]);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_junction_is_refused_and_nothing_is_read_or_written_through_it() {
    let trust = trust();
    let root = temp_dir("junction");
    fs::create_dir_all(&root).unwrap();
    // The target would pass on its own and holds a baseline file.
    let target = root.join("target");
    secure_dir::create_protected_dir(&target, &trust, Kind::Data).unwrap();
    let planted = forged("1");
    fs::write(target.join(BASELINE_FILE), &planted).unwrap();
    let link = root.join("link");
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(&target)
        .output()
        .unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));

    let refused = load_stored(&link, &trust).unwrap_err();
    assert!(matches!(&refused, StoreError::Untrusted { path, .. } if path == &link), "{refused}");
    assert!(refused.to_string().contains("junction or link"), "{refused}");
    let refused = persist(&link, &trust, vec![baseline("2")]).unwrap_err();
    assert!(refused.to_string().contains("junction or link"), "{refused}");
    assert_eq!(names(&target), [BASELINE_FILE]);
    assert_eq!(fs::read(target.join(BASELINE_FILE)).unwrap(), planted);
    fs::remove_dir(&link).unwrap();
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_planted_file_in_a_trusted_folder_is_refused_as_that_file() {
    let (dir, trust) = (temp_dir("planted-file"), trust());
    secure_dir::create_protected_dir(&dir, &trust, Kind::Data).unwrap();
    // A second name outside the folder: whoever holds it can rewrite the
    // "factory record" at will.
    let outside = temp_dir("planted-file-outside");
    fs::create_dir_all(&outside).unwrap();
    let planted = forged("1");
    fs::write(outside.join("elsewhere.json"), &planted).unwrap();
    fs::hard_link(outside.join("elsewhere.json"), dir.join(BASELINE_FILE)).unwrap();
    let refused = load_stored(&dir, &trust).unwrap_err();
    let StoreError::UntrustedFile { path, source } = &refused else { panic!("{refused}") };
    assert_eq!(path, &dir.join(BASELINE_FILE));
    assert!(matches!(source, SecureDirError::HardLinks { count: 2 }), "{source}");
    assert!(persist(&dir, &trust, vec![baseline("2")]).is_err());
    assert_eq!(fs::read(outside.join("elsewhere.json")).unwrap(), planted);
    assert_eq!(names(&dir), [BASELINE_FILE]);
    fs::remove_dir_all(&dir).unwrap();
    fs::remove_dir_all(&outside).unwrap();
}

#[test]
fn a_corrupt_or_oversized_file_is_left_alone_and_never_rewritten() {
    let (dir, trust) = (temp_dir("corrupt"), trust());
    secure_dir::create_protected_dir(&dir, &trust, Kind::Data).unwrap();
    let path = dir.join(BASELINE_FILE);
    fs::write(&path, b"not json").unwrap();
    assert!(matches!(load_stored(&dir, &trust), Err(StoreError::Corrupt { .. })));
    let refused = persist(&dir, &trust, vec![baseline("1")]).unwrap_err();
    assert!(matches!(refused, StoreError::Corrupt { .. }), "{refused}");
    assert!(refused.to_string().contains("left untouched"), "{refused}");
    assert_eq!(fs::read(&path).unwrap(), b"not json");

    // A sparse file far over the cap costs nothing to plant; it is judged
    // from its length and not read.
    let big = fs::File::create(&path).unwrap();
    big.set_len(1 << 30).unwrap();
    drop(big);
    let started = std::time::Instant::now();
    let refused = load_stored(&dir, &trust).unwrap_err();
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    let StoreError::Io { source: SecureDirError::TooLarge { size, max }, .. } = &refused else {
        panic!("{refused}")
    };
    assert_eq!((*size, *max), (1 << 30, MAX_BASELINE_BYTES));
    assert!(persist(&dir, &trust, vec![baseline("1")]).is_err());
    assert_eq!(fs::metadata(&path).unwrap().len(), 1 << 30);
    assert_eq!(names(&dir), [BASELINE_FILE]);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_file_where_the_folder_should_be_and_the_old_apps_folders_are_refused() {
    let root = temp_dir("blocked");
    fs::create_dir_all(&root).unwrap();
    let blocked = root.join("blocked");
    fs::write(&blocked, b"x").unwrap();
    assert!(matches!(load_stored(&blocked, &trust()), Err(StoreError::Untrusted { .. })));
    let refused = persist(&blocked, &trust(), vec![baseline("1")]).unwrap_err();
    assert!(matches!(refused, StoreError::Untrusted { .. }), "{refused}");
    assert_eq!(fs::read(&blocked).unwrap(), b"x");
    for name in ["GPUTuner", "nvvoltapp"] {
        let dir = root.join(name);
        let refused = persist(&dir, &trust(), vec![baseline("1")]).unwrap_err();
        assert!(matches!(refused, StoreError::LegacyDirectory { .. }), "{refused}");
        assert!(!dir.exists());
    }
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_store_names_its_folder_or_none() {
    let dir = temp_dir("location");
    let chosen = BaselineStore::Dir { dir: dir.clone(), trust: trust() };
    assert_eq!(chosen.location().unwrap(), Some((dir.clone(), trust())));
    assert!(!dir.exists(), "naming the folder must not create it");
    assert!(BaselineStore::Memory.location().unwrap().is_none());
    // The machine's folder: the one path gt-platform gives, under the
    // machine rule. Where Windows will not give it, that is an error and
    // never some other folder.
    match BaselineStore::Machine.location() {
        Ok(Some((dir, trust))) => {
            assert_eq!(dir, gt_platform::dirs::machine_data_dir().unwrap());
            assert!(dir.ends_with(gt_platform::DATA_DIR_NAME));
            assert_eq!(trust, Trust::machine());
        }
        Ok(None) => panic!("the machine store has a folder"),
        Err(error) => assert!(matches!(error, StoreError::Unresolved(_)), "{error}"),
    }
}

#[test]
fn only_a_refusal_by_windows_asks_for_administrator_rights() {
    let path = PathBuf::from(r"C:\ProgramData\GPUTuner2");
    let denied = || std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    // What an unelevated process gets: the folder cannot be created with
    // Administrators as its owner, and nothing inside it can be opened.
    let not_created = SecureDirError::Api { call: "CreateDirectoryW", code: 0x8007_051b };
    assert!(StoreError::NotCreated { path: path.clone(), source: not_created }
        .needs_administrator_rights());
    let not_opened = SecureDirError::Open(denied());
    assert!(StoreError::Io { path: path.clone(), source: not_opened }.needs_administrator_rights());
    // Rights do not cure an untrusted folder or file, or an unusable file.
    let owner = || SecureDirError::Owner { sid: "S-1-5-21-1".into() };
    assert!(!StoreError::Untrusted { path: path.clone(), source: owner() }
        .needs_administrator_rights());
    assert!(!StoreError::UntrustedFile { path: path.clone(), source: owner() }
        .needs_administrator_rights());
    let too_large = SecureDirError::TooLarge { size: 2, max: 1 };
    assert!(!StoreError::Io { path: path.clone(), source: too_large }.needs_administrator_rights());
    assert!(!StoreError::LegacyDirectory { path }.needs_administrator_rights());
}

#[test]
fn storing_a_new_key_writes_back_what_the_file_holds_besides() {
    let (dir, trust) = (temp_dir("written-back"), trust());
    // A file as an engine leaves it: an untrusted baseline that was taken
    // again, and another key that was seen clean and waits.
    let old = built("1", &modified(), None).baseline;
    let mut new = baseline("1");
    new.recorded_at_unix_s = 50;
    let waiting = built("2", &modified(), None).baseline;
    let sighting = SeenClean { key: waiting.key.clone(), boot_session: 134_072_352_000_000_123 };
    let before = StoredBaselines {
        baselines: vec![old.clone(), waiting.clone(), new.clone()],
        seen_clean: vec![sighting.clone()],
    };
    secure_dir::create_protected_dir(&dir, &trust, Kind::Data).unwrap();
    fs::write(dir.join(BASELINE_FILE), before.encode().unwrap()).unwrap();
    assert_eq!(load_file(&dir, &trust).unwrap(), before);
    assert_eq!(load_stored(&dir, &trust).unwrap(), before.baselines);

    // A candidate for a key the file has is not added, trusted or not: only
    // an engine decides that a baseline is taken again.
    let unchanged = persist(&dir, &trust, vec![baseline("1"), baseline("2")]).unwrap();
    assert!(unchanged.written_to.is_none());
    assert_eq!(unchanged.stored, before);
    // A new key is added, and the rest is written back as it was: the
    // untrusted baseline behind the trusted one, and the sighting.
    let third = baseline("3");
    let added = persist(&dir, &trust, vec![third.clone()]).unwrap();
    assert!(added.written_to.is_some());
    let after = load_file(&dir, &trust).unwrap();
    assert_eq!(after.baselines, [old.clone(), waiting, new.clone(), third]);
    assert_eq!(after.seen_clean, [sighting]);
    assert_eq!(after.current(&old.key), Some(&new));
    assert_eq!(names(&dir), [BASELINE_FILE]);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_file_written_before_loads_unchanged_and_stays_as_it_was() {
    let (dir, trust) = (temp_dir("written-before"), trust());
    secure_dir::create_protected_dir(&dir, &trust, Kind::Data).unwrap();
    // What a build from before wrote: a plain list, one baseline per key,
    // the journal among the modifications of the second.
    let journal = ExternalModification {
        kind: ModificationKind::OtherToolState,
        description: "UNVERIFIED hint: the previous app left an override journal.".into(),
        evidence: "old.json (2 bytes, JSON object with 0 top-level keys [])".into(),
    };
    let mut second = baseline("2");
    second.add_modification(journal.clone());
    let list = vec![baseline("1"), second.clone()];
    let bytes = serde_json::to_vec_pretty(&list).unwrap();
    fs::write(dir.join(BASELINE_FILE), &bytes).unwrap();

    let file = load_file(&dir, &trust).unwrap();
    assert_eq!(file.baselines, list);
    assert!(file.seen_clean.is_empty());
    // It means what it meant: the second is untrusted, for the journal.
    assert!(file.baselines[0].is_trusted());
    assert!(!file.baselines[1].is_trusted());
    assert_eq!(file.baselines[1].modifications, [journal]);
    assert!(file.baselines[1].notes.is_empty());
    // Nothing to add: the file is not rewritten.
    assert!(persist(&dir, &trust, list.clone()).unwrap().written_to.is_none());
    assert_eq!(fs::read(dir.join(BASELINE_FILE)).unwrap(), bytes);
    // Something to add: what was there is written back byte for byte.
    persist(&dir, &trust, vec![baseline("3")]).unwrap();
    let mut expected = list;
    expected.push(baseline("3"));
    assert_eq!(
        fs::read(dir.join(BASELINE_FILE)).unwrap(),
        serde_json::to_vec_pretty(&expected).unwrap()
    );
    fs::remove_dir_all(&dir).unwrap();
}
