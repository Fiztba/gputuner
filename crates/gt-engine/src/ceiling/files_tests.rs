use std::fs;
use std::path::PathBuf;

use super::*;

/// The machine rule plus the account running the tests, which owns what it
/// creates in the temporary folder.
fn trust() -> Trust {
    Trust::with_current_user().unwrap()
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gt-engine-image-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn model(device_id: u16) -> PciIds {
    PciIds {
        vendor_id: 0x10DE,
        device_id,
        subsystem_vendor_id: Some(0x1043),
        subsystem_device_id: Some(0x1BD3),
        revision_id: Some(0xA1),
    }
}

/// Bytes that are no firmware image at all: nothing here looks inside one.
fn image(seed: u8, len: usize) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
}

fn sha(bytes: &[u8]) -> String {
    hash::sha256_hex(bytes).unwrap()
}

fn keep(dir: &Path, model: &PciIds, bytes: &[u8], at: u64) -> FirmwareImageInfo {
    write(dir, &trust(), model, bytes, sha(bytes), at, ImageSource::File).unwrap()
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The sentence of an image that is stored and not used.
fn not_used(stored: Stored) -> String {
    match stored {
        Stored::NotUsed(why) => why,
        other => panic!("expected an image that is not used: {other:?}"),
    }
}

#[test]
fn the_two_files_are_named_after_the_models_pci_ids() {
    let full = model(0x2860);
    assert_eq!(image_file_name(&full), "firmware-10de-2860-1043-1bd3-a1.rom");
    assert_eq!(record_file_name(&full), "firmware-10de-2860-1043-1bd3-a1.json");
    // What the machine does not report is written as such, never as zero.
    let bare = PciIds {
        vendor_id: 0x10DE,
        device_id: 0x0A,
        subsystem_vendor_id: None,
        subsystem_device_id: None,
        revision_id: None,
    };
    assert_eq!(image_file_name(&bare), "firmware-10de-000a-xxxx-xxxx-xx.rom");
    let zero = PciIds { subsystem_vendor_id: Some(0), revision_id: Some(0), ..bare };
    assert_eq!(image_file_name(&zero), "firmware-10de-000a-0000-xxxx-00.rom");
    // Another model, another pair of files.
    assert_ne!(image_file_name(&full), image_file_name(&model(0x2861)));
    let other_board = PciIds { subsystem_device_id: Some(0x1BD4), ..full };
    assert_ne!(record_file_name(&full), record_file_name(&other_board));
    assert!(image_file_name(&full).starts_with(IMAGE_FILE_PREFIX));
}

#[test]
fn an_image_is_kept_with_its_record_and_read_back_checked() {
    let (dir, model) = (temp_dir("kept"), model(0x2860));
    // Nothing there: no image, and looking creates nothing.
    assert_eq!(read(&dir, &trust(), &model), Stored::None);
    assert!(!dir.exists());

    let bytes = image(7, 300_000);
    let info = keep(&dir, &model, &bytes, 1_794_690_000);
    let expected = FirmwareImageInfo {
        sha256: sha(&bytes),
        bytes: 300_000,
        stored: true,
        taken_at_unix_s: 1_794_690_000,
        source: ImageSource::File,
    };
    assert_eq!(info, expected);
    // The folder that was made is the protected one, and holds two files:
    // the image exactly as it was given, and its record.
    secure_dir::check_dir(&dir, &trust()).unwrap();
    assert_eq!(names(&dir), [record_file_name(&model), image_file_name(&model)]);
    assert!(fs::read(dir.join(image_file_name(&model))).unwrap() == bytes);
    let record: ImageRecord =
        serde_json::from_slice(&fs::read(dir.join(record_file_name(&model))).unwrap()).unwrap();
    let recorded = ImageRecord {
        version: IMAGE_RECORD_VERSION,
        gpu_model: model,
        sha256: sha(&bytes),
        bytes: 300_000,
        taken_at_unix_s: 1_794_690_000,
        source: ImageSource::File,
    };
    assert_eq!(record, recorded);

    assert_eq!(read(&dir, &trust(), &model), Stored::Image { info: expected, bytes });
    // Another model has no image, though the folder holds one.
    assert_eq!(read(&dir, &trust(), &self::model(0x2861)), Stored::None);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_newer_image_replaces_the_one_kept_before_and_each_model_has_its_own() {
    let (dir, first, second) = (temp_dir("replaced"), model(0x2860), model(0x2861));
    let (old, new, other) = (image(1, 4_096), image(2, 70_000), image(3, 512));
    keep(&dir, &first, &old, 10);
    keep(&dir, &second, &other, 11);
    let info = keep(&dir, &first, &new, 20);
    assert_eq!((info.bytes, info.taken_at_unix_s), (70_000, 20));
    let Stored::Image { info: read_back, bytes } = read(&dir, &trust(), &first) else {
        panic!("the newer image is held")
    };
    assert_eq!(read_back, info);
    assert!(bytes == new, "nothing of the older, shorter image is left");
    // The other model's image is untouched.
    let Stored::Image { info: theirs, bytes } = read(&dir, &trust(), &second) else {
        panic!("the other model's image is held")
    };
    assert_eq!((theirs.sha256, theirs.taken_at_unix_s), (sha(&other), 11));
    assert!(bytes == other);
    // Two files per model, and no temporary file left behind.
    assert_eq!(names(&dir).len(), 4);
    assert!(names(&dir).iter().all(|name| !name.ends_with(".tmp")));
    // The same image given again is kept again, with the new time.
    assert_eq!(keep(&dir, &first, &new, 30).taken_at_unix_s, 30);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_image_that_no_longer_matches_its_record_is_not_used() {
    let (dir, model) = (temp_dir("changed"), model(0x2860));
    let bytes = image(9, 8_192);
    let path = dir.join(image_file_name(&model));
    keep(&dir, &model, &bytes, 10);

    // One byte differs: the size is right and the hash is not.
    let mut flipped = bytes.clone();
    flipped[4_000] ^= 1;
    fs::write(&path, &flipped).unwrap();
    let why = not_used(read(&dir, &trust(), &model));
    assert!(why.contains("has changed since it was taken and is not used"), "{why}");
    assert!(why.contains("no longer has the SHA-256 its record names"), "{why}");
    assert!(why.contains(&path.display().to_string()) && why.ends_with("Give the image again"), "{why}");
    // A byte more, and a byte less: told from the size alone.
    let mut longer = bytes.clone();
    longer.push(0);
    fs::write(&path, &longer).unwrap();
    let why = not_used(read(&dir, &trust(), &model));
    assert!(why.contains("is 8193 bytes long where its record says 8192"), "{why}");
    fs::write(&path, &bytes[..8_191]).unwrap();
    let why = not_used(read(&dir, &trust(), &model));
    assert!(why.contains("is 8191 bytes long where its record says 8192"), "{why}");
    // Grown past what is ever read: judged from its length, never read.
    let huge = fs::OpenOptions::new().write(true).open(&path).unwrap();
    huge.set_len(1 << 30).unwrap();
    drop(huge);
    let started = std::time::Instant::now();
    let why = not_used(read(&dir, &trust(), &model));
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    assert!(why.contains("has changed since it was taken"), "{why}");
    assert!(why.contains("is 1073741824 bytes long where its record says 8192"), "{why}");
    // Gone altogether, with its record still there.
    fs::remove_file(&path).unwrap();
    let why = not_used(read(&dir, &trust(), &model));
    assert!(why.contains("has changed since it was taken") && why.contains("is no longer there"), "{why}");
    // Put back as it was, it is used again: nothing was repaired or removed
    // in between, and the record never changed.
    fs::write(&path, &bytes).unwrap();
    assert!(matches!(read(&dir, &trust(), &model), Stored::Image { .. }));
    // Giving the image again mends a pair that does not match.
    fs::write(&path, &flipped).unwrap();
    keep(&dir, &model, &bytes, 20);
    assert!(matches!(read(&dir, &trust(), &model), Stored::Image { info, .. } if info.taken_at_unix_s == 20));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn where_the_image_came_from_is_recorded_and_a_record_of_before_that_is_a_files() {
    let (dir, model) = (temp_dir("source"), model(0x2860));
    let bytes = image(9, 4_096);
    let info = write(&dir, &trust(), &model, &bytes, sha(&bytes), 40, ImageSource::Driver).unwrap();
    assert_eq!(info.source, ImageSource::Driver);
    let path = dir.join(record_file_name(&model));
    let text = String::from_utf8(fs::read(&path).unwrap()).unwrap();
    assert!(text.contains("\"source\": \"driver\""), "{text}");
    let read_back = |dir: &Path| match read(dir, &trust(), &model) {
        Stored::Image { info, .. } => info,
        other => panic!("the image is used: {other:?}"),
    };
    assert_eq!(read_back(&dir).source, ImageSource::Driver);
    // A record as this build wrote it before the source was recorded: the
    // same version, no `source`. It is still used, and it is a file's.
    let mut old: serde_json::Value = serde_json::from_str(&text).unwrap();
    old.as_object_mut().unwrap().remove("source");
    assert_eq!(old["version"], IMAGE_RECORD_VERSION);
    fs::write(&path, serde_json::to_vec_pretty(&old).unwrap()).unwrap();
    let info = read_back(&dir);
    assert_eq!((info.source, info.bytes, info.taken_at_unix_s), (ImageSource::File, 4_096, 40));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_record_that_cannot_vouch_for_the_image_is_not_used() {
    let (dir, model) = (temp_dir("record"), model(0x2860));
    let bytes = image(5, 2_048);
    keep(&dir, &model, &bytes, 10);
    let path = dir.join(record_file_name(&model));
    let good: ImageRecord = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let with = |record: &ImageRecord| {
        fs::write(&path, serde_json::to_vec(record).unwrap()).unwrap();
        not_used(read(&dir, &trust(), &model))
    };

    let why = with(&ImageRecord { version: 2, ..good.clone() });
    assert!(why.contains("its record cannot be used"), "{why}");
    assert!(why.contains("it has version 2 and this build reads version 1"), "{why}");
    let why = with(&ImageRecord { gpu_model: self::model(0x2861), ..good.clone() });
    assert!(why.contains("it names another GPU model"), "{why}");
    for sha256 in ["", "abc", &good.sha256.to_uppercase(), &format!("{}0", good.sha256)] {
        let why = with(&ImageRecord { sha256: sha256.to_owned(), ..good.clone() });
        assert!(why.contains("its SHA-256 is not 64 lowercase hexadecimal digits"), "{why}");
    }
    for size in [0, FIRMWARE_IMAGE_MAX_BYTES as u32 + 1] {
        let why = with(&ImageRecord { bytes: size, ..good.clone() });
        assert!(why.contains(&format!("it names an image of {size} bytes")), "{why}");
    }
    // The right form with the wrong numbers: the image does not match it.
    let why = with(&ImageRecord { bytes: 2_047, ..good.clone() });
    assert!(why.contains("has changed since it was taken"), "{why}");
    let why = with(&ImageRecord { sha256: sha(b"another image"), ..good.clone() });
    assert!(why.contains("no longer has the SHA-256 its record names"), "{why}");
    // Not a record at all, and one too large to be one.
    fs::write(&path, b"{broken").unwrap();
    let why = not_used(read(&dir, &trust(), &model));
    assert!(why.contains("its record cannot be used") && why.contains("it is not valid"), "{why}");
    fs::write(&path, vec![b' '; MAX_IMAGE_RECORD_BYTES as usize + 1]).unwrap();
    let why = not_used(read(&dir, &trust(), &model));
    assert!(why.contains("cannot be read, so it is not used"), "{why}");
    assert!(why.contains("more than the 16384 bytes accepted"), "{why}");
    // An image without any record was never taken to the end: it is none.
    fs::remove_file(&path).unwrap();
    assert_eq!(read(&dir, &trust(), &model), Stored::None);
    // Through all of it the image file itself was left alone.
    assert!(fs::read(dir.join(image_file_name(&model))).unwrap() == bytes);
    // A record that is merely unusable does not stop the image from being
    // given again: both files are replaced.
    fs::write(&path, b"{broken").unwrap();
    keep(&dir, &model, &bytes, 30);
    assert!(matches!(read(&dir, &trust(), &model), Stored::Image { .. }));
    assert_eq!(names(&dir).len(), 2);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_untrusted_folder_is_neither_read_nor_written() {
    // An ordinary folder, as any user could make under ProgramData before
    // the service first runs, holding an image and a record that match.
    // Judged by the machine rule, as the service judges it.
    let (dir, model) = (temp_dir("planted"), model(0x2860));
    fs::create_dir_all(&dir).unwrap();
    let planted = image(66, 1_024);
    let record = ImageRecord {
        version: IMAGE_RECORD_VERSION,
        gpu_model: model,
        sha256: sha(&planted),
        bytes: 1_024,
        taken_at_unix_s: 5,
        source: ImageSource::File,
    };
    let record = serde_json::to_vec(&record).unwrap();
    fs::write(dir.join(image_file_name(&model)), &planted).unwrap();
    fs::write(dir.join(record_file_name(&model)), &record).unwrap();
    let machine = Trust::machine();

    let why = not_used(read(&dir, &machine, &model));
    assert!(why.contains("cannot be read, so it is not used"), "{why}");
    assert!(why.contains("is not trusted and is not used"), "{why}");
    assert!(why.contains(&dir.display().to_string()), "{why}");
    let real = image(1, 2_048);
    let refused = write(&dir, &machine, &model, &real, sha(&real), 10, ImageSource::File).unwrap_err();
    let TuningStoreError::Untrusted { path, .. } = &refused else { panic!("{refused}") };
    assert_eq!(path, &dir);
    assert!(!refused.needs_administrator_rights());
    // Nothing was read into use, replaced, added or removed.
    assert!(fs::read(dir.join(image_file_name(&model))).unwrap() == planted);
    assert_eq!(fs::read(dir.join(record_file_name(&model))).unwrap(), record);
    assert_eq!(names(&dir).len(), 2);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_untrusted_file_in_a_trusted_folder_is_neither_read_nor_replaced() {
    let (dir, model) = (temp_dir("planted-file"), model(0x2860));
    let bytes = image(3, 4_096);
    keep(&dir, &model, &bytes, 10);
    // The image file gets a second name outside the folder: whoever holds
    // that name can rewrite the "firmware" at will.
    let outside = temp_dir("planted-file-outside");
    fs::create_dir_all(&outside).unwrap();
    let image_path = dir.join(image_file_name(&model));
    fs::hard_link(&image_path, outside.join("elsewhere.rom")).unwrap();
    let why = not_used(read(&dir, &trust(), &model));
    assert!(why.contains("is not trusted and is not used"), "{why}");
    assert!(why.contains("hard links"), "{why}");
    let newer = image(4, 4_096);
    let refused = write(&dir, &trust(), &model, &newer, sha(&newer), 20, ImageSource::File).unwrap_err();
    let TuningStoreError::UntrustedFile { path, .. } = &refused else { panic!("{refused}") };
    assert_eq!(path, &image_path);
    // Neither file was replaced: the record is the old one still.
    assert!(fs::read(outside.join("elsewhere.rom")).unwrap() == bytes);
    let record: ImageRecord =
        serde_json::from_slice(&fs::read(dir.join(record_file_name(&model))).unwrap()).unwrap();
    assert_eq!(record.taken_at_unix_s, 10);
    // The same for a record with a second name.
    fs::remove_file(outside.join("elsewhere.rom")).unwrap();
    assert!(matches!(read(&dir, &trust(), &model), Stored::Image { .. }));
    fs::hard_link(dir.join(record_file_name(&model)), outside.join("elsewhere.json")).unwrap();
    assert!(not_used(read(&dir, &trust(), &model)).contains("hard links"));
    let refused = write(&dir, &trust(), &model, &newer, sha(&newer), 20, ImageSource::File).unwrap_err();
    assert!(matches!(refused, TuningStoreError::UntrustedFile { .. }), "{refused}");
    assert!(fs::read(&image_path).unwrap() == bytes, "the image was not replaced either");
    fs::remove_dir_all(&dir).unwrap();
    fs::remove_dir_all(&outside).unwrap();
}

#[test]
fn nothing_is_written_where_it_may_not_be_or_cannot_be_read_back() {
    let root = temp_dir("refused");
    fs::create_dir_all(&root).unwrap();
    let (model, bytes) = (model(0x2860), image(1, 64));
    // The old app's folders are never written, and not created either.
    for name in ["GPUTuner", "nvvoltapp"] {
        let dir = root.join(name);
        let refused = write(&dir, &trust(), &model, &bytes, sha(&bytes), 10, ImageSource::File).unwrap_err();
        assert!(matches!(refused, TuningStoreError::LegacyDirectory { .. }), "{refused}");
        assert!(!dir.exists());
    }
    // A file where the folder should be.
    let blocked = root.join("blocked");
    fs::write(&blocked, b"x").unwrap();
    let refused = write(&blocked, &trust(), &model, &bytes, sha(&bytes), 10, ImageSource::File).unwrap_err();
    assert!(matches!(refused, TuningStoreError::Untrusted { .. }), "{refused}");
    assert_eq!(fs::read(&blocked).unwrap(), b"x");
    assert!(matches!(read(&blocked, &trust(), &model), Stored::NotUsed(_)));
    // An image longer than is ever read back is not written at all: not
    // even the folder is made.
    let dir = root.join("data");
    let large = vec![0u8; FIRMWARE_IMAGE_MAX_BYTES + 1];
    let refused = write(&dir, &trust(), &model, &large, sha(&large), 10, ImageSource::File).unwrap_err();
    let TuningStoreError::Io { source: SecureDirError::TooLarge { size, max }, .. } = &refused
    else {
        panic!("{refused}")
    };
    assert_eq!((*size, *max), (large.len() as u64, FIRMWARE_IMAGE_MAX_BYTES as u64));
    assert!(!dir.exists());
    // One of exactly the largest size is kept and read back whole.
    let largest = image(8, FIRMWARE_IMAGE_MAX_BYTES);
    let info = keep(&dir, &model, &largest, 10);
    assert_eq!(info.bytes as usize, FIRMWARE_IMAGE_MAX_BYTES);
    let Stored::Image { bytes: back, .. } = read(&dir, &trust(), &model) else {
        panic!("the largest image is held")
    };
    assert!(back == largest);
    fs::remove_dir_all(&root).unwrap();
}
