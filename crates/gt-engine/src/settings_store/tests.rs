use std::fs;

use super::*;

/// The machine rule plus the account running the tests, which owns what it
/// creates in the temporary folder.
fn trust() -> Trust {
    Trust::with_current_user().unwrap()
}

fn temp_dir(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("gt-engine-settings-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn rated(rating_mw: u32) -> MachineSettings {
    MachineSettings { adapter_rating_mw: Some(rating_mw), ..MachineSettings::default() }
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn round_trips_and_replaces_without_leaving_a_temp_file() {
    let (dir, trust) = (temp_dir("round-trip"), trust());
    let empty = load(&dir, &trust);
    assert_eq!(empty.settings, MachineSettings::default());
    assert!(empty.read_from.is_none() && empty.failures.is_empty());
    assert!(!dir.exists(), "loading must not create the directory");

    let written_to = save(&dir, &trust, &rated(330_000)).unwrap();
    assert_eq!(written_to, dir.join(SETTINGS_FILE));
    // The directory save made is protected: it passes the check it was
    // created for, and Users hold no write right in it.
    secure_dir::check_dir(&dir, &trust).unwrap();
    let dacl = secure_dir::dir_security(&dir).unwrap().dacl.unwrap();
    let users = dacl.iter().find(|entry| entry.sid == "S-1-5-32-545").unwrap();
    assert_eq!(users.mask & secure_dir::WRITE_RIGHTS, 0);
    let loaded = load(&dir, &trust);
    assert_eq!(loaded.settings, rated(330_000));
    assert_eq!(loaded.read_from, Some(dir.join(SETTINGS_FILE)));

    // Replacing and clearing both go over the existing file.
    save(&dir, &trust, &rated(280_000)).unwrap();
    assert_eq!(read(&dir, &trust).unwrap(), Some(rated(280_000)));
    save(&dir, &trust, &MachineSettings::default()).unwrap();
    assert_eq!(read(&dir, &trust).unwrap(), Some(MachineSettings::default()));
    let text = fs::read_to_string(dir.join(SETTINGS_FILE)).unwrap();
    assert!(text.contains(r#""adapter_rating_mw": null"#), "{text}");
    assert_eq!(names(&dir), [SETTINGS_FILE]);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_corrupt_file_is_empty_settings_and_is_kept_aside() {
    let (dir, trust) = (temp_dir("corrupt"), trust());
    secure_dir::create_protected_dir(&dir, &trust, Kind::Data).unwrap();
    for bad in [&b"not json"[..], br#"{"adapter_rating_mw":4000000}"#] {
        fs::write(dir.join(SETTINGS_FILE), bad).unwrap();
        let loaded = load(&dir, &trust);
        assert_eq!(loaded.settings, MachineSettings::default());
        assert!(loaded.read_from.is_none());
        assert!(matches!(loaded.failures[..], [SettingsStoreError::Corrupt { .. }]));
        assert_eq!(loaded.set_aside, Some(dir.join(CORRUPT_FILE)));
        assert!(!dir.join(SETTINGS_FILE).exists());
        assert_eq!(fs::read(dir.join(CORRUPT_FILE)).unwrap(), bad);
    }
    // Saving afterwards starts a fresh file and leaves the bad one alone.
    save(&dir, &trust, &rated(90_000)).unwrap();
    assert_eq!(load(&dir, &trust).settings, rated(90_000));
    assert!(dir.join(CORRUPT_FILE).exists());
    // A bad file that turns up between load and save is not overwritten.
    fs::write(dir.join(SETTINGS_FILE), b"{oops").unwrap();
    save(&dir, &trust, &rated(65_000)).unwrap();
    assert_eq!(fs::read(dir.join(CORRUPT_FILE)).unwrap(), b"{oops");
    assert_eq!(read(&dir, &trust).unwrap(), Some(rated(65_000)));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_file_over_the_cap_is_corrupt_without_being_read() {
    let (dir, trust) = (temp_dir("huge"), trust());
    secure_dir::create_protected_dir(&dir, &trust, Kind::Data).unwrap();
    let path = dir.join(SETTINGS_FILE);
    // Valid JSON padded past the cap: only its size can condemn it.
    let mut padded = br#"{"adapter_rating_mw":330000}"#.to_vec();
    padded.resize(MAX_SETTINGS_BYTES as usize + 1, b' ');
    fs::write(&path, &padded).unwrap();
    let refused = read(&dir, &trust).unwrap_err();
    assert!(matches!(&refused, SettingsStoreError::Corrupt { reason, .. } if reason.contains("larger than")), "{refused}");
    // Exactly at the cap it is still read.
    padded.truncate(MAX_SETTINGS_BYTES as usize);
    fs::write(&path, &padded).unwrap();
    assert_eq!(read(&dir, &trust).unwrap(), Some(rated(330_000)));
    // A sparse 1 GiB file is judged from its length and set aside at once.
    let big = fs::File::create(&path).unwrap();
    big.set_len(1 << 30).unwrap();
    drop(big);
    let started = std::time::Instant::now();
    let loaded = load(&dir, &trust);
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    assert_eq!(loaded.settings, MachineSettings::default());
    assert!(matches!(loaded.failures[..], [SettingsStoreError::Corrupt { .. }]));
    assert_eq!(loaded.set_aside, Some(dir.join(CORRUPT_FILE)));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_leftover_or_planted_temp_file_is_never_written_through() {
    let (dir, trust) = (temp_dir("temp-file"), trust());
    secure_dir::create_protected_dir(&dir, &trust, Kind::Data).unwrap();
    // A hard link stands in for whatever a planted temp file might lead to:
    // truncating and writing the temp name in place would change `victim`.
    let victim = dir.join("victim.txt");
    fs::write(&victim, b"do not touch").unwrap();
    fs::hard_link(&victim, dir.join(TEMP_FILE)).unwrap();
    save(&dir, &trust, &rated(150_000)).unwrap();
    assert_eq!(fs::read(&victim).unwrap(), b"do not touch");
    assert_eq!(read(&dir, &trust).unwrap(), Some(rated(150_000)));
    assert_eq!(names(&dir), [SETTINGS_FILE, "victim.txt"]);
    // A name that cannot be removed (a directory) fails the save; the stored
    // settings stay as they were.
    fs::create_dir(dir.join(TEMP_FILE)).unwrap();
    let failed = save(&dir, &trust, &rated(65_000)).unwrap_err();
    assert!(matches!(failed, SettingsStoreError::Io { .. }), "{failed}");
    assert_eq!(read(&dir, &trust).unwrap(), Some(rated(150_000)));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_untrusted_directory_is_neither_read_nor_written() {
    // An ordinary folder, as a user could make under %ProgramData% before
    // the service first runs, holding a rating that user chose. Judged by
    // the machine rule, which does not trust the account running the tests
    // to write (and, unelevated, to own) it.
    let dir = temp_dir("untrusted");
    fs::create_dir_all(&dir).unwrap();
    let planted = br#"{"adapter_rating_mw":999000}"#;
    fs::write(dir.join(SETTINGS_FILE), planted).unwrap();
    fs::write(dir.join(TEMP_FILE), b"planted temp").unwrap();
    let machine = Trust::machine();

    let loaded = load(&dir, &machine);
    assert_eq!(loaded.settings, MachineSettings::default(), "the planted rating is not adopted");
    assert!(loaded.read_from.is_none() && loaded.set_aside.is_none());
    assert!(matches!(loaded.failures[..], [SettingsStoreError::Untrusted { .. }]));
    assert!(matches!(read(&dir, &machine), Err(SettingsStoreError::Untrusted { .. })));
    let refused = save(&dir, &machine, &rated(330_000)).unwrap_err();
    assert!(matches!(refused, SettingsStoreError::Untrusted { .. }), "{refused}");
    let text = refused.to_string();
    assert!(text.contains("is not trusted and is not used"), "{text}");
    // What to do about it: remove it or let install set it aside. Resetting
    // its permissions would bless whatever another account put in it.
    assert!(
        text.ends_with(
            "An administrator has to remove it, or run `gputuner service install`, which sets it aside"
        ),
        "{text}"
    );
    assert!(!text.to_lowercase().contains("repair"), "{text}");
    // Nothing was moved, truncated, replaced or added.
    assert_eq!(fs::read(dir.join(SETTINGS_FILE)).unwrap(), planted);
    assert_eq!(fs::read(dir.join(TEMP_FILE)).unwrap(), b"planted temp");
    assert_eq!(names(&dir), [SETTINGS_FILE, TEMP_FILE]);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_foreign_settings_file_is_never_replaced() {
    // The window keeps its own `settings.json` in the per-user folder. It
    // parses as empty machine settings, so only the trust check stands
    // between it and being overwritten.
    let dir = temp_dir("foreign");
    fs::create_dir_all(&dir).unwrap();
    let window = br#"{"warning_acknowledged_for":"abc","window":{"width":900}}"#;
    fs::write(dir.join(SETTINGS_FILE), window).unwrap();
    assert!(save(&dir, &Trust::machine(), &rated(330_000)).is_err());
    assert!(save(&dir, &Trust::machine(), &MachineSettings::default()).is_err());
    assert_eq!(fs::read(dir.join(SETTINGS_FILE)).unwrap(), window);
    assert_eq!(names(&dir), [SETTINGS_FILE]);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_junction_is_refused_and_nothing_is_moved_or_written_through_it() {
    let trust = trust();
    let root = temp_dir("junction");
    fs::create_dir_all(&root).unwrap();
    // The target would pass on its own; it holds a corrupt file that a
    // trusting loader would rename, and a save would write next to.
    let target = root.join("target");
    secure_dir::create_protected_dir(&target, &trust, Kind::Data).unwrap();
    fs::write(target.join(SETTINGS_FILE), b"{broken").unwrap();
    let link = root.join("link");
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(&target)
        .output()
        .unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));

    let loaded = load(&link, &trust);
    assert_eq!(loaded.settings, MachineSettings::default());
    assert!(loaded.set_aside.is_none());
    assert!(matches!(loaded.failures[..], [SettingsStoreError::Untrusted { .. }]));
    let refused = save(&link, &trust, &rated(330_000)).unwrap_err();
    assert!(refused.to_string().contains("junction or link"), "{refused}");
    assert_eq!(names(&target), [SETTINGS_FILE]);
    assert_eq!(fs::read(target.join(SETTINGS_FILE)).unwrap(), b"{broken");
    fs::remove_dir(&link).unwrap();
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_planted_file_in_a_trusted_directory_is_refused_as_that_file() {
    let dir = temp_dir("planted-file");
    // The folder passes the machine rule plus the test account. The file in
    // it has a second name, so it could be changed from outside the folder.
    let trust = trust();
    secure_dir::create_protected_dir(&dir, &trust, Kind::Data).unwrap();
    let outside = temp_dir("planted-file-outside");
    fs::create_dir_all(&outside).unwrap();
    let planted = br#"{"adapter_rating_mw":999000}"#;
    fs::write(outside.join("elsewhere.json"), planted).unwrap();
    fs::hard_link(outside.join("elsewhere.json"), dir.join(SETTINGS_FILE)).unwrap();

    let loaded = load(&dir, &trust);
    assert_eq!(loaded.settings, MachineSettings::default(), "the planted rating is not adopted");
    assert!(loaded.set_aside.is_none());
    let [SettingsStoreError::UntrustedFile { path, source }] = &loaded.failures[..] else {
        panic!("expected an untrusted file, got {:?}", loaded.failures)
    };
    assert_eq!(path, &dir.join(SETTINGS_FILE));
    assert!(matches!(source, SecureDirError::HardLinks { count: 2 }), "{source}");
    // A save does not replace it either, and says the same.
    let refused = save(&dir, &trust, &rated(330_000)).unwrap_err();
    assert!(matches!(refused, SettingsStoreError::UntrustedFile { .. }), "{refused}");
    assert!(!refused.to_string().contains("service install"), "{refused}");
    assert_eq!(fs::read(outside.join("elsewhere.json")).unwrap(), planted);
    assert_eq!(names(&dir), [SETTINGS_FILE]);
    fs::remove_dir_all(&dir).unwrap();
    fs::remove_dir_all(&outside).unwrap();
}

#[test]
fn a_file_where_the_directory_should_be_fails_the_save() {
    let root = temp_dir("blocked");
    fs::create_dir_all(&root).unwrap();
    let blocked = root.join("blocked");
    fs::write(&blocked, b"x").unwrap();
    let failed = save(&blocked, &trust(), &rated(240_000)).unwrap_err();
    assert!(matches!(failed, SettingsStoreError::Untrusted { .. }), "{failed}");
    assert_eq!(fs::read(&blocked).unwrap(), b"x");
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn the_previous_apps_folders_are_never_written() {
    let root = temp_dir("legacy");
    for name in ["GPUTuner", "nvvoltapp"] {
        let dir = root.join(name);
        let failed = save(&dir, &trust(), &rated(100_000)).unwrap_err();
        assert!(matches!(failed, SettingsStoreError::LegacyDirectory { .. }));
        assert!(!dir.exists());
    }
    assert!(!trusted::is_legacy_dir(&root.join(gt_platform::DATA_DIR_NAME)));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn only_a_refusal_by_windows_asks_for_administrator_rights() {
    let path = PathBuf::from(r"C:\ProgramData\GPUTuner2");
    let denied = || std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    let not_created = SecureDirError::Api { call: "CreateDirectoryW", code: 0x8007_051b };
    assert!(SettingsStoreError::NotCreated { path: path.clone(), source: not_created }
        .needs_administrator_rights());
    let not_written = SecureDirError::Io { action: "written", source: denied() };
    assert!(SettingsStoreError::Io { path: path.clone(), source: not_written }
        .needs_administrator_rights());
    // An untrusted folder stays untrusted for an elevated service too.
    let writable = SecureDirError::Writable { sid: "S-1-5-32-545".into(), mask: 2 };
    assert!(!SettingsStoreError::Untrusted { path: path.clone(), source: writable }
        .needs_administrator_rights());
    let no_folder = SettingsStoreError::NoDirectory { reason: "x".into() };
    assert!(!no_folder.needs_administrator_rights());
    assert!(!SettingsStoreError::LegacyDirectory { path }.needs_administrator_rights());
}
