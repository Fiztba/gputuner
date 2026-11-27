//! The fact about Windows that the program folder's access lists rest on,
//! shown on real files and folders in a temporary folder: sharing modes are
//! checked only between opens that ask for reading, writing or `DELETE`. A
//! handle that holds only the rights Users get on the service program
//! ([`USERS_SERVICE_PROGRAM_RIGHTS`]: attributes, security, synchronize),
//! opened with no sharing at all, blocks nothing. Each test has a control:
//! the same handle with `FILE_READ_DATA` (for a folder `FILE_LIST_DIRECTORY`)
//! added does block, with a sharing violation, so that a test that blocked
//! nothing for another reason would be noticed.

use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;

use super::tests::Scratch;
use super::*;

/// `FILE_READ_DATA` on a file, `FILE_LIST_DIRECTORY` on a folder.
const READ_DATA: u32 = 0x0000_0001;
/// `DELETE`.
const DELETE: u32 = 0x0001_0000;
/// `SYNCHRONIZE`.
const SYNCHRONIZE: u32 = 0x0010_0000;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
/// Windows error 32.
const SHARING_VIOLATION: i32 = 32;

/// Opens `path` (a folder when `directory`) asking for exactly `access`,
/// sharing nothing with anyone, and keeps the handle.
fn hold(path: &Path, access: u32, directory: bool) -> File {
    let flags = if directory { FILE_FLAG_BACKUP_SEMANTICS } else { 0 };
    OpenOptions::new().access_mode(access).share_mode(0).custom_flags(flags).open(path).unwrap()
}

/// What install's own look does before it stops the service: the entry
/// itself, opened for `DELETE` with every kind of sharing, then closed.
fn open_for_delete(path: &Path, directory: bool) -> std::io::Result<File> {
    let mut flags = FILE_FLAG_OPEN_REPARSE_POINT;
    if directory {
        flags |= FILE_FLAG_BACKUP_SEMANTICS;
    }
    OpenOptions::new()
        .access_mode(DELETE | SYNCHRONIZE)
        .share_mode(0x7)
        .custom_flags(flags)
        .open(path)
}

fn is_sharing_violation<T: std::fmt::Debug>(result: std::io::Result<T>) -> bool {
    matches!(result, Err(e) if e.raw_os_error() == Some(SHARING_VIOLATION))
}

#[test]
fn the_rights_users_get_on_the_service_program_are_not_rights_that_join_sharing() {
    // The mask itself: attributes, security, synchronize, and none of read
    // data, execute, write data, append data or delete.
    assert_eq!(USERS_SERVICE_PROGRAM_RIGHTS, 0x0000_0080 | 0x0002_0000 | SYNCHRONIZE);
    assert_eq!(USERS_SERVICE_PROGRAM_RIGHTS & (READ_DATA | 0x20 | 0x2 | 0x4 | DELETE), 0);
    // The folder's own: list and traverse join sharing, which is why a held
    // handle on the folder is something install says rather than prevents.
    assert_eq!(USERS_PROGRAM_RIGHTS & (READ_DATA | 0x20), READ_DATA | 0x20);
}

#[test]
fn a_file_held_with_attribute_and_security_rights_only_can_be_read_renamed_and_deleted() {
    let scratch = Scratch::new("share-file");
    let path = scratch.join("gputuner-service.exe");
    fs::write(&path, b"MZ program").unwrap();
    let held = hold(&path, USERS_SERVICE_PROGRAM_RIGHTS, false);

    // Read, by an open that shares nothing either.
    let mut contents = Vec::new();
    OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap()
        .read_to_end(&mut contents)
        .unwrap();
    assert_eq!(contents, b"MZ program");
    // Opened for deleting, as install's look before the stop does.
    drop(open_for_delete(&path, false).unwrap());
    // Renamed, and deleted.
    let renamed = scratch.join("gputuner-service.exe.old.1");
    fs::rename(&path, &renamed).unwrap();
    assert!(!path.exists());
    fs::remove_file(&renamed).unwrap();
    drop(held);
    assert!(!renamed.exists(), "the file is gone once the last handle is closed");
}

#[test]
fn the_control_a_file_held_with_read_data_and_no_sharing_blocks_all_of_that() {
    let scratch = Scratch::new("share-file-control");
    let path = scratch.join("gputuner-service.exe");
    fs::write(&path, b"MZ program").unwrap();
    let held = hold(&path, USERS_SERVICE_PROGRAM_RIGHTS | READ_DATA, false);

    assert!(is_sharing_violation(File::open(&path)));
    assert!(is_sharing_violation(open_for_delete(&path, false)));
    let renamed = scratch.join("gputuner-service.exe.old.1");
    assert!(is_sharing_violation(fs::rename(&path, &renamed)));
    assert!(is_sharing_violation(fs::remove_file(&path)));
    assert!(path.exists() && !renamed.exists(), "nothing was renamed");
    drop(held);
    // Free again once the handle is closed.
    fs::rename(&path, &renamed).unwrap();
    fs::remove_file(&renamed).unwrap();
}

#[test]
fn a_folder_held_with_attribute_and_security_rights_only_can_be_listed_renamed_and_removed() {
    let scratch = Scratch::new("share-dir");
    let dir = scratch.join("GPUTuner2");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("gputuner.exe"), b"MZ").unwrap();
    let held = hold(&dir, USERS_SERVICE_PROGRAM_RIGHTS, true);

    let names: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names, ["gputuner.exe"]);
    drop(open_for_delete(&dir, true).unwrap());
    let renamed = scratch.join("GPUTuner2.aside");
    fs::rename(&dir, &renamed).unwrap();
    fs::remove_file(renamed.join("gputuner.exe")).unwrap();
    fs::remove_dir(&renamed).unwrap();
    drop(held);
    assert!(!renamed.exists() && !dir.exists());
}

#[test]
fn the_control_a_folder_held_with_list_directory_and_no_sharing_blocks_all_of_that() {
    let scratch = Scratch::new("share-dir-control");
    let dir = scratch.join("GPUTuner2");
    fs::create_dir(&dir).unwrap();
    let held = hold(&dir, USERS_SERVICE_PROGRAM_RIGHTS | READ_DATA, true);

    assert!(is_sharing_violation(fs::read_dir(&dir)));
    assert!(is_sharing_violation(open_for_delete(&dir, true)));
    let renamed = scratch.join("GPUTuner2.aside");
    assert!(is_sharing_violation(fs::rename(&dir, &renamed)));
    assert!(is_sharing_violation(fs::remove_dir(&dir)));
    // The rights Users keep on the program folder (read and run) are such a
    // handle too: held without sharing, they keep the folder from being
    // listed, which install and uninstall say when it happens.
    drop(held);
    let held = hold(&dir, USERS_PROGRAM_RIGHTS, true);
    assert!(is_sharing_violation(fs::read_dir(&dir)));
    drop(held);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    fs::remove_dir(&dir).unwrap();
}
