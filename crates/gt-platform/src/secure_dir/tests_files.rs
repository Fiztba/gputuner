//! Tests of the file check and of reading, creating and replacing files.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH};

use super::check::{read_security, READ_CONTROL};
use super::create::create_file_with_sddl;
use super::tests::{granted, junction, me, Scratch, FULL, INHERITED, USERS};
use super::*;

/// A trusted data folder inside a fresh scratch folder.
fn data_dir(name: &str) -> (Scratch, std::path::PathBuf, Trust, String) {
    let (trust, sid) = me();
    let scratch = Scratch::new(name);
    let dir = scratch.join("GPUTuner2");
    assert!(ensure_dir(&dir, &trust, Kind::Data).unwrap());
    (scratch, dir, trust, sid)
}

/// A file that a reader has open cannot be replaced by a move: the save
/// waits for the reader instead of failing, and gives up, with the old
/// file intact and no temporary file left, only when the reader stays.
#[test]
fn a_save_waits_for_a_reader_of_the_file_and_fails_only_when_the_reader_stays() {
    let (_scratch, dir, trust, _) = data_dir("write-reader");
    write_file(&dir, "state.json", &trust, Kind::Data, b"old").unwrap();
    let path = dir.join("state.json");
    // The fact this rests on: with the file open, even for reading with
    // every kind of sharing, one move over it fails as "open elsewhere".
    let reader = File::open(&path).unwrap();
    let temporary = dir.join("probe.tmp");
    fs::write(&temporary, b"probe").unwrap();
    let flags = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;
    let refused = super::store::move_entry(&temporary, &path, flags).unwrap_err();
    assert!(super::store::open_elsewhere(&refused), "{refused}");
    fs::remove_file(&temporary).unwrap();
    // A reader that goes away after a moment: the save succeeds.
    let closing = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(120));
        drop(reader);
    });
    write_file(&dir, "state.json", &trust, Kind::Data, b"new").unwrap();
    closing.join().unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"new");
    // A reader that stays: the save fails after its half second, the old
    // file is as it was and no temporary file is left.
    let reader = File::open(&path).unwrap();
    let began = std::time::Instant::now();
    let error = write_file(&dir, "state.json", &trust, Kind::Data, b"newer").unwrap_err();
    assert!(super::store::open_elsewhere(&error), "{error}");
    assert!(began.elapsed() >= super::store::MOVE_RETRY_PAUSE * super::store::MOVE_RETRIES);
    drop(reader);
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert!(!dir.join("state.json.tmp").exists());
}

/// Brief P47-P, finding 13: one lock served every save in the process, held
/// across the folder's check, the flush and up to half a second of moves,
/// so that a save waiting for a reader of one file held up the saves of
/// every other. The lock is there so that two saves do not remove each
/// other's temporary file, which is per name: now it is a lock per name.
#[test]
fn saves_of_different_names_do_not_wait_for_each_other() {
    let (_scratch, dir, trust, _) = data_dir("write-names");
    write_file(&dir, "slow.json", &trust, Kind::Data, b"old").unwrap();
    let reader = File::open(dir.join("slow.json")).unwrap();
    // This save waits for the reader for its whole half second, and fails.
    let slow = {
        let (dir, trust) = (dir.clone(), trust.clone());
        std::thread::spawn(move || write_file(&dir, "slow.json", &trust, Kind::Data, b"new"))
    };
    std::thread::sleep(std::time::Duration::from_millis(100));
    let began = std::time::Instant::now();
    write_file(&dir, "quick.json", &trust, Kind::Data, b"quick").unwrap();
    let took = began.elapsed();
    assert!(!slow.is_finished(), "the save of another name waited for this one ({took:?})");
    assert!(slow.join().unwrap().is_err());
    drop(reader);
    assert_eq!(fs::read(dir.join("quick.json")).unwrap(), b"quick");
    assert_eq!(fs::read(dir.join("slow.json")).unwrap(), b"old");
    // Two saves of the same name still take turns: neither loses its file.
    let savers: Vec<_> = (0..4u8)
        .map(|n| {
            let (dir, trust) = (dir.clone(), trust.clone());
            std::thread::spawn(move || {
                for _ in 0..10 {
                    write_file(&dir, "same.json", &trust, Kind::Data, &[b'0' + n; 64]).unwrap();
                }
            })
        })
        .collect();
    for saver in savers {
        saver.join().unwrap();
    }
    assert_eq!(fs::read(dir.join("same.json")).unwrap().len(), 64);
    assert!(!dir.join("same.json.tmp").exists());
}

/// The owner and DACL of the file at `path`.
fn file_security(path: &Path) -> Security {
    let file = OpenOptions::new().access_mode(READ_CONTROL).open(path).unwrap();
    read_security(HANDLE(file.as_raw_handle())).unwrap()
}

#[test]
fn a_written_file_reads_back_and_carries_its_own_protection() {
    let (_scratch, dir, trust, me) = data_dir("roundtrip");
    assert_eq!(read_file(&dir, "settings.json", &trust, 1024).unwrap(), None);
    write_file(&dir, "settings.json", &trust, Kind::Data, b"{\"a\":1}").unwrap();
    assert_eq!(read_file(&dir, "settings.json", &trust, 1024).unwrap().unwrap(), b"{\"a\":1}");
    assert!(!dir.join("settings.json.tmp").exists());
    // Owner and DACL were set when the file was created: explicit entries
    // for the trusted accounts and nothing for Users, nothing inherited.
    let found = file_security(&dir.join("settings.json"));
    assert_eq!(found.owner_sid, me);
    let trusted = [LOCAL_SYSTEM_SID, ADMINISTRATORS_GROUP_SID, me.as_str()].map(|sid| (sid, FULL, 0));
    assert_eq!(granted(&found), trusted);
    // Writing again replaces the contents, shorter or longer, also empty.
    write_file(&dir, "settings.json", &trust, Kind::Data, b"[]").unwrap();
    assert_eq!(read_file(&dir, "settings.json", &trust, 1024).unwrap().unwrap(), b"[]");
    write_file(&dir, "settings.json", &trust, Kind::Data, b"").unwrap();
    assert_eq!(read_file(&dir, "settings.json", &trust, 0).unwrap().unwrap(), b"");
    assert_eq!(check_file(&dir.join("settings.json"), &trust).unwrap(), 0);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);

    // In the program folder Users may read and run the command line
    // program, no more.
    let program = dir.parent().unwrap().join("Program");
    assert!(ensure_dir(&program, &trust, Kind::Program).unwrap());
    write_file(&program, "gputuner.exe", &trust, Kind::CommandLineProgram, b"MZ").unwrap();
    let found = file_security(&program.join("gputuner.exe"));
    let mut expected = trusted.to_vec();
    expected.push((USERS, USERS_PROGRAM_RIGHTS, 0));
    assert_eq!(granted(&found), expected);
    assert_eq!(check_file(&program.join("gputuner.exe"), &trust).unwrap(), 2);
}

#[test]
fn a_missing_folder_or_file_reads_as_nothing_and_writes_as_an_error() {
    let (trust, _) = me();
    let scratch = Scratch::new("missing");
    let dir = scratch.join("GPUTuner2");
    assert_eq!(read_file(&dir, "settings.json", &trust, 1024).unwrap(), None);
    assert_eq!(read_tail(&dir, "service.log", &trust, 1024).unwrap(), None);
    // Writing never creates the folder: only ensure_dir does.
    let refused = write_file(&dir, "settings.json", &trust, Kind::Data, b"{}").unwrap_err();
    assert!(refused.is_not_found(), "{refused}");
    let refused = append_line(&dir, "service.log", &trust, 1024, "x").unwrap_err();
    assert!(refused.is_not_found(), "{refused}");
    assert!(!dir.exists());
    let absent = check_file(&dir.join("settings.json"), &trust).unwrap_err();
    assert!(absent.is_not_found());
    let outer = open_trusted_file(&dir.join("settings.json"), &trust).unwrap_err();
    assert_eq!(outer.kind(), std::io::ErrorKind::NotFound);
}

#[test]
fn names_that_are_not_one_plain_file_name_are_refused() {
    let (_scratch, dir, trust, _) = data_dir("names");
    write_file(&dir, "settings.json", &trust, Kind::Data, b"{}").unwrap();
    let bad = [
        "",
        ".",
        "..",
        r"..\settings.json",
        "sub/settings.json",
        r"sub\x",
        "settings.json:evil",
        "C:x",
        "a?",
        "name ",
        "name.",
        "a\nb",
    ];
    for name in bad {
        let is_bad = |r: Result<(), SecureDirError>| matches!(r, Err(SecureDirError::BadName(_)));
        assert!(is_bad(read_file(&dir, name, &trust, 1024).map(|_| ())), "{name:?}");
        assert!(is_bad(read_tail(&dir, name, &trust, 1024).map(|_| ())), "{name:?}");
        assert!(is_bad(write_file(&dir, name, &trust, Kind::Data, b"x")), "{name:?}");
        assert!(is_bad(append_line(&dir, name, &trust, 1024, "x")), "{name:?}");
    }
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
}

#[test]
fn an_oversized_file_is_refused_before_it_is_read() {
    let (_scratch, dir, trust, _) = data_dir("oversized");
    write_file(&dir, "baselines.json", &trust, Kind::Data, &[b'x'; 4097]).unwrap();
    let refused = read_file(&dir, "baselines.json", &trust, 4096).unwrap_err();
    assert!(matches!(refused, SecureDirError::TooLarge { size: 4097, max: 4096 }), "{refused}");
    assert_eq!(refused.to_string(), "is 4097 bytes long, more than the 4096 bytes accepted");
    assert_eq!(read_file(&dir, "baselines.json", &trust, 4097).unwrap().unwrap().len(), 4097);
    // A sparse file costs nothing to make and must not be read either.
    let sparse = OpenOptions::new().write(true).open(dir.join("baselines.json")).unwrap();
    sparse.set_len(64 * 1024 * 1024).unwrap();
    drop(sparse);
    let refused = read_file(&dir, "baselines.json", &trust, 1024 * 1024).unwrap_err();
    assert!(matches!(refused, SecureDirError::TooLarge { .. }));
    // The tail of it is cheap, and is at most what was asked for.
    assert_eq!(read_tail(&dir, "baselines.json", &trust, 10).unwrap().unwrap(), [0u8; 10]);
}

#[test]
fn a_binary_file_as_large_as_a_firmware_image_is_kept_byte_for_byte() {
    let (_scratch, dir, trust, _) = data_dir("binary");
    let max = gt_core::FIRMWARE_IMAGE_MAX_BYTES;
    // Every byte value, none of it text, and exactly as long as the largest
    // firmware image the app keeps.
    let image: Vec<u8> = (0..max).map(|i| (i % 251) as u8).collect();
    write_file(&dir, "firmware.rom", &trust, Kind::Data, &image).unwrap();
    let back = read_file(&dir, "firmware.rom", &trust, max as u64).unwrap().unwrap();
    assert_eq!(back.len(), max);
    assert!(back == image, "the file reads back as it was written");
    assert_eq!(check_file(&dir.join("firmware.rom"), &trust).unwrap(), max as u64);
    // One byte under the cap is one byte too few for it.
    let refused = read_file(&dir, "firmware.rom", &trust, max as u64 - 1).unwrap_err();
    assert!(matches!(refused, SecureDirError::TooLarge { .. }), "{refused}");
    // A file that grew behind the reader's back is refused, not cut short.
    let mut grown = OpenOptions::new().append(true).open(dir.join("firmware.rom")).unwrap();
    grown.write_all(&[0xAA]).unwrap();
    drop(grown);
    let refused = read_file(&dir, "firmware.rom", &trust, max as u64).unwrap_err();
    assert!(matches!(refused, SecureDirError::TooLarge { size, .. } if size == max as u64 + 1));
    // A shorter image replaces it whole: nothing of the longer one is left.
    write_file(&dir, "firmware.rom", &trust, Kind::Data, &image[..4096]).unwrap();
    assert!(read_file(&dir, "firmware.rom", &trust, max as u64).unwrap().unwrap() == image[..4096]);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
}

#[test]
fn a_file_with_a_second_name_is_refused() {
    let (scratch, dir, trust, _) = data_dir("hardlink");
    write_file(&dir, "settings.json", &trust, Kind::Data, b"{}").unwrap();
    assert_eq!(check_file(&dir.join("settings.json"), &trust).unwrap(), 2);
    // The second name lies outside the checked folder, where anyone who can
    // write that place could reach the file.
    let outside = scratch.join("outside.json");
    fs::hard_link(dir.join("settings.json"), &outside).unwrap();
    let linked = |e: &SecureDirError| matches!(e, SecureDirError::HardLinks { count: 2 });
    let refused = check_file(&dir.join("settings.json"), &trust).unwrap_err();
    assert!(linked(&refused), "{refused}");
    assert!(linked(&read_file(&dir, "settings.json", &trust, 1024).unwrap_err()));
    assert!(linked(&read_tail(&dir, "settings.json", &trust, 1024).unwrap_err()));
    assert!(linked(&append_line(&dir, "settings.json", &trust, 1024, "x").unwrap_err()));
    assert!(linked(&open_trusted_file(&dir.join("settings.json"), &trust).unwrap().unwrap_err()));
    // A file that is only read from the folder install runs from may have
    // further names: a build tool gives every program it produces a second.
    assert_eq!(check_source_file(&dir.join("settings.json"), &trust).unwrap(), 2);
    let (_, size) = open_source_file(&dir.join("settings.json"), &trust).unwrap().unwrap();
    assert_eq!(size, 2);
    assert_eq!(fs::read(&outside).unwrap(), b"{}", "nothing was appended through the link");
    // Replacing the file gives the name a new file with one name; the old
    // one lives on only under its other name.
    write_file(&dir, "settings.json", &trust, Kind::Data, b"[1]").unwrap();
    assert_eq!(read_file(&dir, "settings.json", &trust, 1024).unwrap().unwrap(), b"[1]");
    assert_eq!(fs::read(&outside).unwrap(), b"{}");
}

#[test]
fn a_file_that_users_can_write_is_refused() {
    let (_scratch, dir, trust, me) = data_dir("userfile");
    // Owned by a trusted account, in a trusted folder, but carrying its own
    // entry that lets Users write: the folder check cannot see that.
    let sddl = format!("O:{me}D:P(A;;FA;;;{me})(A;;0x1301bf;;;{USERS})");
    drop(create_file_with_sddl(&dir.join("settings.json"), &sddl).unwrap());
    check_dir(&dir, &trust).unwrap();
    let writable =
        |e: &SecureDirError| matches!(e, SecureDirError::Writable { sid, .. } if sid == USERS);
    let refused = check_file(&dir.join("settings.json"), &trust).unwrap_err();
    assert!(writable(&refused), "{refused}");
    assert!(writable(&read_file(&dir, "settings.json", &trust, 1024).unwrap_err()));
    assert!(writable(&append_line(&dir, "settings.json", &trust, 1024, "x").unwrap_err()));
    assert_eq!(fs::metadata(dir.join("settings.json")).unwrap().len(), 0, "nothing was appended");
    // A file owned by an account outside the rule is refused for its owner.
    let outsider = Trust::machine();
    if crate::elevation::is_elevated() == Some(false) {
        let refused = check_file(&dir.join("settings.json"), &outsider).unwrap_err();
        assert!(matches!(refused, SecureDirError::Owner { .. }), "{refused}");
    }
    // A file made the ordinary way inside the folder inherits the trusted
    // accounts only, and passes.
    fs::write(dir.join("plain.json"), b"{}").unwrap();
    let inherited = file_security(&dir.join("plain.json"));
    let expected =
        [LOCAL_SYSTEM_SID, ADMINISTRATORS_GROUP_SID, me.as_str()].map(|sid| (sid, FULL, INHERITED));
    assert_eq!(granted(&inherited), expected);
    assert_eq!(read_file(&dir, "plain.json", &trust, 1024).unwrap().unwrap(), b"{}");
}

#[test]
fn things_that_are_not_plain_disk_files_are_refused() {
    let (scratch, dir, trust, _) = data_dir("kinds");
    // A device answers GetFileType with something other than "disk".
    let device = File::open("NUL").unwrap();
    let refused = check_open_file(&device, &trust).unwrap_err();
    assert!(matches!(refused, SecureDirError::WrongKind { expected: "file" }), "{refused}");
    // A folder of the wanted name cannot be opened as a file at all.
    fs::create_dir(dir.join("settings.json")).unwrap();
    let refused = read_file(&dir, "settings.json", &trust, 1024).unwrap_err();
    assert!(matches!(refused, SecureDirError::Open(_)) && !refused.is_not_found(), "{refused}");
    assert!(matches!(check_file(&dir.join("settings.json"), &trust), Err(SecureDirError::Open(_))));
    // Nor is it replaced: a folder is not a file to move another one over.
    let refused = write_file(&dir, "settings.json", &trust, Kind::Data, b"{}").unwrap_err();
    assert!(matches!(refused, SecureDirError::Api { call: "MoveFileExW", .. }), "{refused}");
    assert!(dir.join("settings.json").is_dir() && !dir.join("settings.json.tmp").exists());
    // A junction of the wanted name is not followed to a file behind it.
    let behind = scratch.join("behind");
    fs::create_dir(&behind).unwrap();
    junction(&dir.join("baselines.json"), &behind);
    assert!(read_file(&dir, "baselines.json", &trust, 1024).is_err());
    assert!(check_file(&dir.join("baselines.json"), &trust).is_err());
    fs::remove_dir(dir.join("baselines.json")).unwrap();
}

#[test]
fn a_new_file_never_opens_what_is_already_there() {
    let (scratch, dir, trust, _) = data_dir("createnew");
    let path = dir.join("gputuner.exe.new");
    let mut file = create_new_file(&path, &trust, Kind::Program).unwrap();
    // Read and write access, and no sharing while it is being written.
    file.write_all(b"MZ\x90").unwrap();
    file.sync_all().unwrap();
    file.seek(SeekFrom::Start(0)).unwrap();
    let mut back = Vec::new();
    file.read_to_end(&mut back).unwrap();
    assert_eq!(back, b"MZ\x90");
    let shared = File::open(&path).unwrap_err();
    assert_eq!(shared.raw_os_error(), Some(32), "sharing violation");
    drop(file);
    let exists = |r: Result<File, SecureDirError>| matches!(r, Err(SecureDirError::AlreadyExists));
    assert!(exists(create_new_file(&path, &trust, Kind::Program)));
    assert!(exists(create_new_file(&path, &trust, Kind::Data)));
    assert_eq!(fs::read(&path).unwrap(), b"MZ\x90", "the existing file was not truncated");
    // A folder or a junction of that name is in the way just the same, and
    // nothing is created behind the junction.
    fs::create_dir(dir.join("folder")).unwrap();
    assert!(exists(create_new_file(&dir.join("folder"), &trust, Kind::Data)));
    let behind = scratch.join("behind");
    fs::create_dir(&behind).unwrap();
    junction(&dir.join("link"), &behind);
    assert!(exists(create_new_file(&dir.join("link"), &trust, Kind::Data)));
    assert_eq!(fs::read_dir(&behind).unwrap().count(), 0);
    fs::remove_dir(dir.join("link")).unwrap();
    // A folder that is not there is not created either.
    let nowhere = create_new_file(&dir.join("absent").join("x"), &trust, Kind::Data);
    assert!(matches!(nowhere, Err(SecureDirError::Api { call: "CreateFileW", .. })), "{nowhere:?}");
    assert!(!dir.join("absent").exists());
}

#[test]
fn a_leftover_temporary_file_is_removed_not_reused() {
    let (scratch, dir, trust, me) = data_dir("leftover");
    write_file(&dir, "settings.json", &trust, Kind::Data, b"old").unwrap();
    // An interrupted write left a temporary file. Here it is a second name
    // of a file outside the folder and lets Users write: reusing it would
    // write through to that file and keep its permissions.
    let outside = scratch.join("outside.txt");
    let sddl = format!("O:{me}D:P(A;;FA;;;{me})(A;;0x1301bf;;;{USERS})");
    let mut planted = create_file_with_sddl(&outside, &sddl).unwrap();
    planted.write_all(b"outside").unwrap();
    drop(planted);
    fs::hard_link(&outside, dir.join("settings.json.tmp")).unwrap();

    write_file(&dir, "settings.json", &trust, Kind::Data, b"new").unwrap();
    assert_eq!(read_file(&dir, "settings.json", &trust, 1024).unwrap().unwrap(), b"new");
    assert!(!dir.join("settings.json.tmp").exists());
    assert_eq!(fs::read(&outside).unwrap(), b"outside", "the leftover's file was not written");
    let found = file_security(&dir.join("settings.json"));
    assert!(granted(&found).iter().all(|(sid, _, _)| *sid != USERS));
    assert_eq!(check_file(&dir.join("settings.json"), &trust).unwrap(), 3);

    // A leftover that cannot be removed (a folder of that name) stops the
    // write and leaves the old file as it was.
    fs::create_dir(dir.join("settings.json.tmp")).unwrap();
    let refused = write_file(&dir, "settings.json", &trust, Kind::Data, b"newer").unwrap_err();
    assert!(matches!(refused, SecureDirError::Io { .. } | SecureDirError::AlreadyExists), "{refused}");
    assert_eq!(read_file(&dir, "settings.json", &trust, 1024).unwrap().unwrap(), b"new");
}
