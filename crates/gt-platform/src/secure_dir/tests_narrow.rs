//! Tests of the program folder's rule as created, and of narrowing an
//! existing access list in place: on real folders and files in a temporary
//! folder, read back through Windows.

use std::fs::{self, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows::Win32::Foundation::{HANDLE, HLOCAL, LocalFree, ERROR_SUCCESS};
use windows::Win32::Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT};
use windows::Win32::Security::{
    GetKernelObjectSecurity, GetSecurityDescriptorControl, DACL_SECURITY_INFORMATION,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
};

use super::check::read_security;
use super::create::{create_dir_with_sddl, create_file_with_sddl};
use super::tests::{dir_writable_by_users, granted, junction, me, Scratch, FULL, INHERITED, INHERITS, USERS};
use super::*;

/// `READ_CONTROL`.
const READ_CONTROL: u32 = 0x0002_0000;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
/// `SE_DACL_PROTECTED`: the DACL inherits nothing from the parent.
const SE_DACL_PROTECTED: u16 = 0x1000;
/// The rights that let their holder open a file for reading or running, or
/// change it: `FILE_READ_DATA`, `FILE_EXECUTE` and [`WRITE_RIGHTS`].
const OPEN_OR_WRITE: u32 = 0x0001 | 0x0020 | WRITE_RIGHTS;
/// An account that is neither trusted nor Users.
const STRANGER: &str = "S-1-5-21-1111111111-2222222222-3333333333-1002";

/// Opens `path` for reading its security only.
fn open_security(path: &Path) -> std::fs::File {
    let flags = if path.is_dir() { FILE_FLAG_BACKUP_SEMANTICS } else { 0 };
    OpenOptions::new().access_mode(READ_CONTROL).custom_flags(flags).open(path).unwrap()
}

/// The owner and DACL of the file or folder at `path`.
fn security_of(path: &Path) -> Security {
    read_security(HANDLE(open_security(path).as_raw_handle())).unwrap()
}

/// The security descriptor of `path` (owner and DACL) exactly as the file
/// system stores it, byte for byte, read with `GetKernelObjectSecurity`.
/// `GetSecurityInfo` is not that: for an entry inherited from a parent whose
/// list has changed since, it reports the entry as the object's own (seen
/// on Windows 11 while writing these tests), so a child's list compared
/// through it would seem changed when the file system did not change it.
fn stored_descriptor(path: &Path) -> Vec<u8> {
    let entry = open_security(path);
    let mut bytes = vec![0u8; 4096];
    let mut needed = 0u32;
    // SAFETY: the handle belongs to `entry` and was opened with
    // READ_CONTROL; the buffer is writable and as long as the length given.
    unsafe {
        GetKernelObjectSecurity(
            HANDLE(entry.as_raw_handle()),
            (OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION).0,
            Some(PSECURITY_DESCRIPTOR(bytes.as_mut_ptr().cast())),
            bytes.len() as u32,
            &mut needed,
        )
    }
    .unwrap();
    bytes.truncate(needed as usize);
    bytes
}

/// Whether the DACL of `path` is protected (inherits nothing).
fn is_protected(path: &Path) -> bool {
    let entry = open_security(path);
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the handle belongs to `entry` and was opened with
    // READ_CONTROL; `descriptor` receives one allocation, freed below.
    let status = unsafe {
        GetSecurityInfo(
            HANDLE(entry.as_raw_handle()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            None,
            None,
            Some(&mut descriptor),
        )
    };
    assert_eq!(status, ERROR_SUCCESS);
    let (mut control, mut revision) = (0u16, 0u32);
    // SAFETY: `descriptor` is the valid security descriptor just returned;
    // both out-pointers are writable locals.
    unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) }.unwrap();
    // SAFETY: allocated by GetSecurityInfo, which names LocalFree as its
    // release; freed exactly once.
    let _ = unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    control & SE_DACL_PROTECTED != 0
}

/// The program folder's DACL as an earlier build wrote it: Users read and
/// run, inherited by everything inside.
fn old_dir_sddl(me: &str) -> String {
    format!(
        "O:{me}D:P(A;OICI;FA;;;{LOCAL_SYSTEM_SID})(A;OICI;FA;;;{ADMINISTRATORS_GROUP_SID})\
         (A;OICI;FA;;;{me})(A;OICI;0x1200a9;;;{USERS})"
    )
}

/// A file's DACL as an earlier build wrote it for every file in the program
/// folder: Users read and run.
fn old_file_sddl(me: &str) -> String {
    format!(
        "O:{me}D:P(A;;FA;;;{LOCAL_SYSTEM_SID})(A;;FA;;;{ADMINISTRATORS_GROUP_SID})(A;;FA;;;{me})\
         (A;;0x1200a9;;;{USERS})"
    )
}

/// What no account outside `trust` may get on the file at `path`: a right
/// to open it for reading or running, or to change it. Read back.
fn assert_closed_to_others(path: &Path, trust: &Trust) {
    let found = security_of(path);
    for (sid, mask, flags) in granted(&found) {
        if !trust.is_trusted(sid) {
            assert_eq!(mask & OPEN_OR_WRITE, 0, "{}: {sid} gets {mask:#x}", path.display());
            assert_eq!(flags & INHERITED, 0, "{}: {sid}'s entry is inherited", path.display());
        }
    }
}

#[test]
fn each_kind_gives_users_its_own_entry_and_nothing_is_inherited_from_a_folder() {
    let rule = |kind: Kind, directory| kind.users_entry(directory);
    for kind in [Kind::Program, Kind::CommandLineProgram, Kind::ServiceProgram] {
        assert_eq!(rule(kind, true), Some((USERS_PROGRAM_RIGHTS, 0)), "{kind:?}");
    }
    assert_eq!(rule(Kind::Data, true), Some((USERS_DATA_DIR_RIGHTS, 0)));
    assert_eq!(rule(Kind::Data, false), None);
    assert_eq!(rule(Kind::Program, false), None, "the lock file");
    assert_eq!(rule(Kind::CommandLineProgram, false), Some((USERS_PROGRAM_RIGHTS, 0)));
    assert_eq!(rule(Kind::ServiceProgram, false), Some((USERS_SERVICE_PROGRAM_RIGHTS, 0)));
    let machine = Trust::machine();
    assert_eq!(
        machine.dacl_sddl(Kind::ServiceProgram, false),
        "D:P(A;;FA;;;S-1-5-18)(A;;FA;;;S-1-5-32-544)(A;;0x120080;;;S-1-5-32-545)"
    );
}

#[test]
fn new_files_in_the_program_folder_get_their_own_level_and_none_inherits_from_the_folder() {
    let (trust, me) = me();
    let scratch = Scratch::new("rule-files");
    let dir = scratch.join("GPUTuner2");
    assert!(ensure_dir(&dir, &trust, Kind::Program).unwrap());
    // The folder: Users read and run on the folder itself, no inheritance
    // flag, and a protected list.
    let folder = dir_security(&dir).unwrap();
    assert_eq!(granted(&folder).last().unwrap(), &(USERS, USERS_PROGRAM_RIGHTS, 0));
    assert!(is_protected(&dir));
    let trusted = [LOCAL_SYSTEM_SID, ADMINISTRATORS_GROUP_SID, me.as_str()].map(|sid| (sid, FULL, 0));
    for (name, kind, users) in [
        ("gputuner-service.exe", Kind::ServiceProgram, Some(USERS_SERVICE_PROGRAM_RIGHTS)),
        ("gputuner-service.exe.new", Kind::ServiceProgram, Some(USERS_SERVICE_PROGRAM_RIGHTS)),
        ("install.lock", Kind::Program, None),
        ("gputuner.exe", Kind::CommandLineProgram, Some(USERS_PROGRAM_RIGHTS)),
        ("gputuner.exe.new", Kind::CommandLineProgram, Some(USERS_PROGRAM_RIGHTS)),
    ] {
        let path = dir.join(name);
        drop(create_new_file(&path, &trust, kind).unwrap());
        let mut expected = trusted.to_vec();
        expected.extend(users.map(|mask| (USERS, mask, 0)));
        assert_eq!(granted(&security_of(&path)), expected, "{name}");
        assert!(is_protected(&path), "{name}");
        assert_eq!(security_of(&path).owner_sid, me);
        if kind != Kind::CommandLineProgram {
            assert_closed_to_others(&path, &trust);
        }
        check_file(&path, &trust).unwrap();
    }
    // A file made the ordinary way in the folder inherits the trusted
    // accounts and nothing for Users.
    fs::write(dir.join("plain"), b"x").unwrap();
    let inherited = trusted.map(|(sid, mask, _)| (sid, mask, INHERITED));
    assert_eq!(granted(&security_of(&dir.join("plain"))), inherited);
}

#[test]
fn only_a_list_that_grants_an_outsider_more_than_the_rule_counts_as_more() {
    let trust = Trust::with_account(STRANGER.replace("1002", "1001").as_str()).unwrap();
    let allow = |sid: &str, mask: u32, flags: u8| AccessEntry {
        ace_type: ACCESS_ALLOWED_ACE_TYPE,
        flags,
        mask,
        sid: sid.to_owned(),
    };
    let more = |entries: Vec<AccessEntry>, kind: Kind, directory: bool| {
        let security = Security { owner_sid: LOCAL_SYSTEM_SID.to_owned(), dacl: Some(entries) };
        grants_more(&security, &trust, kind, directory)
    };
    let full = || {
        vec![allow(LOCAL_SYSTEM_SID, FULL, INHERITS), allow(ADMINISTRATORS_GROUP_SID, FULL, INHERITS)]
    };
    let with = |extra: Vec<AccessEntry>| full().into_iter().chain(extra).collect::<Vec<_>>();
    // Exactly the rule, less than it, or nothing for Users: not more.
    assert!(!more(with(vec![allow(USERS, USERS_PROGRAM_RIGHTS, 0)]), Kind::Program, true));
    assert!(!more(with(vec![allow(USERS, 0x0012_0080, 0)]), Kind::Program, true));
    assert!(!more(full(), Kind::Program, true));
    assert!(!more(full(), Kind::ServiceProgram, false));
    assert!(!more(with(vec![allow(USERS, USERS_SERVICE_PROGRAM_RIGHTS, 0)]), Kind::ServiceProgram, false));
    // The old program folder: the same rights, inherited by what is inside.
    assert!(more(with(vec![allow(USERS, USERS_PROGRAM_RIGHTS, INHERITS)]), Kind::Program, true));
    // An inherit-only entry, or an entry inherited from the parent.
    assert!(more(with(vec![allow(USERS, 0x0012_0080, 0x08 | 0x01)]), Kind::Program, true));
    assert!(more(with(vec![allow(USERS, USERS_PROGRAM_RIGHTS, INHERITED)]), Kind::CommandLineProgram, false));
    // The old service program: read and run where the rule has attributes.
    assert!(more(with(vec![allow(USERS, USERS_PROGRAM_RIGHTS, 0)]), Kind::ServiceProgram, false));
    // Each right beyond the rule's mask on its own is more.
    for bit in 0..32 {
        let mask = USERS_SERVICE_PROGRAM_RIGHTS | (1u32 << bit);
        let beyond = mask != USERS_SERVICE_PROGRAM_RIGHTS;
        assert_eq!(more(with(vec![allow(USERS, mask, 0)]), Kind::ServiceProgram, false), beyond, "bit {bit}");
    }
    // Any allow entry for an outsider the rule does not name; the lock file
    // names nobody at all.
    assert!(more(with(vec![allow(STRANGER, 0x0012_0080, 0)]), Kind::Program, true));
    assert!(more(with(vec![allow(USERS, 0x0010_0000, 0)]), Kind::Program, false));
    assert!(more(with(vec![allow(STRANGER, 0, 0)]), Kind::ServiceProgram, false));
    // Deny entries and the trusted accounts' entries never count.
    let deny = AccessEntry { ace_type: ACCESS_DENIED_ACE_TYPE, flags: INHERITS, mask: FULL, sid: USERS.into() };
    assert!(!more(with(vec![deny]), Kind::Program, false));
    assert!(!more(with(vec![allow(&STRANGER.replace("1002", "1001"), FULL, INHERITS)]), Kind::Program, true));
    // What is not understood counts as more.
    let odd = AccessEntry { ace_type: 9, flags: 0, mask: 0, sid: String::new() };
    assert!(more(with(vec![odd]), Kind::Program, true));
    let none = Security { owner_sid: LOCAL_SYSTEM_SID.to_owned(), dacl: None };
    assert!(grants_more(&none, &trust, Kind::Program, true));
}

#[test]
fn an_old_program_folder_is_narrowed_on_itself_and_what_is_inside_keeps_its_own_list() {
    let (trust, me) = me();
    let scratch = Scratch::new("narrow-dir");
    let dir = scratch.join("GPUTuner2");
    assert!(create_dir_with_sddl(&dir, &old_dir_sddl(&me)).unwrap());
    // Inside: a file with its own protected list, as earlier installs made
    // the programs, and a file and a folder that inherit from the folder.
    let own = dir.join("gputuner-service.exe");
    drop(create_file_with_sddl(&own, &old_file_sddl(&me)).unwrap());
    let plain = dir.join("plain.txt");
    fs::write(&plain, b"x").unwrap();
    let sub = dir.join("sub");
    fs::create_dir(&sub).unwrap();
    let children = [&own, &plain, &sub];
    let before = children.map(|p| stored_descriptor(p));
    assert!(granted(&security_of(&plain)).contains(&(USERS, USERS_PROGRAM_RIGHTS, INHERITED)));
    let own_before = security_of(&own);
    check_dir(&dir, &trust).unwrap();

    assert!(narrow_dir(&dir, &trust, Kind::Program).unwrap(), "narrowed");

    // The folder: protected, exactly the entries a new install writes, and
    // the owner it had.
    let after = dir_security(&dir).unwrap();
    assert_eq!(after.owner_sid, me);
    assert!(is_protected(&dir));
    assert_eq!(
        granted(&after),
        [
            (LOCAL_SYSTEM_SID, FULL, INHERITS),
            (ADMINISTRATORS_GROUP_SID, FULL, INHERITS),
            (me.as_str(), FULL, INHERITS),
            (USERS, USERS_PROGRAM_RIGHTS, 0),
        ]
    );
    assert_eq!(granted(&after), granted(&security_of(&{
        let fresh = scratch.join("fresh");
        assert!(create_protected_dir(&fresh, &trust, Kind::Program).unwrap());
        fresh
    })));
    // What is inside was not touched: the protected file and the entries
    // the others inherited from the old list alike, byte for byte as the
    // file system stores them (the call sets the one object only and
    // propagates nothing).
    assert_eq!(children.map(|p| stored_descriptor(p)), before);
    assert_eq!(security_of(&own), own_before);
    assert!(is_protected(&own) && !is_protected(&plain) && !is_protected(&sub));
    // Done once: a second call finds nothing to narrow and changes nothing.
    assert!(!narrow_dir(&dir, &trust, Kind::Program).unwrap());
    assert_eq!(dir_security(&dir).unwrap(), after);
    check_dir(&dir, &trust).unwrap();
}

#[test]
fn an_old_service_program_is_narrowed_even_while_another_program_holds_it_open() {
    let (trust, me) = me();
    let scratch = Scratch::new("narrow-file");
    let dir = scratch.join("GPUTuner2");
    assert!(ensure_dir(&dir, &trust, Kind::Program).unwrap());
    let service = dir.join("gputuner-service.exe");
    let cli = dir.join("gputuner.exe");
    for path in [&service, &cli] {
        drop(create_file_with_sddl(path, &old_file_sddl(&me)).unwrap());
    }
    // Open for reading by someone who shares nothing: the narrowing asks
    // for no right that joins sharing, so it is not kept out.
    let held = OpenOptions::new().read(true).share_mode(0).open(&service).unwrap();
    assert!(narrow_file(&service, &trust, Kind::ServiceProgram).unwrap());
    drop(held);
    let found = security_of(&service);
    assert_eq!(found.owner_sid, me);
    assert!(is_protected(&service));
    assert_eq!(
        granted(&found),
        [
            (LOCAL_SYSTEM_SID, FULL, 0),
            (ADMINISTRATORS_GROUP_SID, FULL, 0),
            (me.as_str(), FULL, 0),
            (USERS, USERS_SERVICE_PROGRAM_RIGHTS, 0),
        ]
    );
    assert_closed_to_others(&service, &trust);
    assert_eq!(check_file(&service, &trust).unwrap(), 0);
    // The command line program's rule is the old list: nothing changes.
    let before = security_of(&cli);
    assert!(!narrow_file(&cli, &trust, Kind::CommandLineProgram).unwrap());
    assert_eq!(security_of(&cli), before);
    // The same file under the lock file's rule loses Users altogether.
    assert!(narrow_file(&cli, &trust, Kind::Program).unwrap());
    assert!(granted(&security_of(&cli)).iter().all(|(sid, _, _)| *sid != USERS));
    // A file that is not there is said to be missing.
    assert!(narrow_file(&dir.join("absent"), &trust, Kind::Program).unwrap_err().is_not_found());
}

#[test]
fn a_list_that_grants_less_than_the_rule_is_never_widened() {
    let (trust, me) = me();
    let scratch = Scratch::new("narrow-less");
    // An administrator took Users off the folder and the programs.
    let dir = scratch.join("GPUTuner2");
    let sddl = format!("O:{me}D:P(A;OICI;FA;;;{LOCAL_SYSTEM_SID})(A;OICI;FA;;;{me})");
    assert!(create_dir_with_sddl(&dir, &sddl).unwrap());
    let file = dir.join("gputuner.exe");
    let file_sddl = format!("O:{me}D:P(A;;FA;;;{me})(A;;0x120080;;;{USERS})");
    drop(create_file_with_sddl(&file, &file_sddl).unwrap());
    let (dir_before, file_before) = (dir_security(&dir).unwrap(), security_of(&file));
    assert!(!narrow_dir(&dir, &trust, Kind::Program).unwrap());
    for kind in [Kind::CommandLineProgram, Kind::ServiceProgram] {
        assert!(!narrow_file(&file, &trust, kind).unwrap(), "{kind:?}");
    }
    assert_eq!(dir_security(&dir).unwrap(), dir_before);
    assert_eq!(security_of(&file), file_before);
    // A stranger with read access is more than any rule gives, and goes.
    let other = dir.join("gputuner-service.exe");
    let stranger = format!("O:{me}D:P(A;;FA;;;{me})(A;;0x1200a9;;;{STRANGER})");
    drop(create_file_with_sddl(&other, &stranger).unwrap());
    assert!(narrow_file(&other, &trust, Kind::ServiceProgram).unwrap());
    assert!(granted(&security_of(&other)).iter().all(|(sid, _, _)| *sid != STRANGER));
}

#[test]
fn what_fails_the_trust_judgement_is_never_narrowed() {
    let (trust, me) = me();
    let scratch = Scratch::new("narrow-refused");
    // A folder Users can write.
    let writable = scratch.join("writable");
    dir_writable_by_users(&writable, &me);
    let before = dir_security(&writable).unwrap();
    let refused = narrow_dir(&writable, &trust, Kind::Program).unwrap_err();
    assert!(matches!(refused, SecureDirError::Writable { .. }), "{refused}");
    assert_eq!(dir_security(&writable).unwrap(), before);
    // A file Users can write, in a trusted folder.
    let dir = scratch.join("GPUTuner2");
    assert!(ensure_dir(&dir, &trust, Kind::Program).unwrap());
    let file = dir.join("gputuner-service.exe");
    let sddl = format!("O:{me}D:P(A;;FA;;;{me})(A;;0x1301bf;;;{USERS})");
    drop(create_file_with_sddl(&file, &sddl).unwrap());
    let before = security_of(&file);
    let refused = narrow_file(&file, &trust, Kind::ServiceProgram).unwrap_err();
    assert!(matches!(refused, SecureDirError::Writable { .. }), "{refused}");
    assert_eq!(security_of(&file), before);
    // Owned by an account outside the rule (the machine rule does not trust
    // the account the tests run as, unless they run elevated).
    if crate::elevation::is_elevated() == Some(false) {
        let old = dir.join("gputuner.exe");
        drop(create_file_with_sddl(&old, &old_file_sddl(&me)).unwrap());
        let before = security_of(&old);
        let refused = narrow_file(&old, &Trust::machine(), Kind::ServiceProgram).unwrap_err();
        assert!(matches!(refused, SecureDirError::Owner { .. }), "{refused}");
        assert_eq!(security_of(&old), before);
        let refused = narrow_dir(&dir, &Trust::machine(), Kind::Program).unwrap_err();
        assert!(matches!(refused, SecureDirError::Owner { .. }), "{refused}");
    }
    // A file with a second name.
    let linked = dir.join("linked.exe");
    drop(create_file_with_sddl(&linked, &old_file_sddl(&me)).unwrap());
    fs::hard_link(&linked, scratch.join("second-name.exe")).unwrap();
    let before = security_of(&linked);
    let refused = narrow_file(&linked, &trust, Kind::ServiceProgram).unwrap_err();
    assert!(matches!(refused, SecureDirError::HardLinks { count: 2 }), "{refused}");
    assert_eq!(security_of(&linked), before);
    // A junction to a folder with the old list: the link is opened, not
    // followed, and refused; its target keeps its list.
    let target = scratch.join("target");
    assert!(create_dir_with_sddl(&target, &old_dir_sddl(&me)).unwrap());
    let link = scratch.join("link");
    junction(&link, &target);
    let before = dir_security(&target).unwrap();
    let refused = narrow_dir(&link, &trust, Kind::Program).unwrap_err();
    assert!(matches!(refused, SecureDirError::ReparsePoint { .. }), "{refused}");
    assert_eq!(dir_security(&target).unwrap(), before);
    fs::remove_dir(&link).unwrap();
    // A folder is not a file and a file is not a folder.
    assert!(narrow_file(&dir, &trust, Kind::Program).is_err());
    let refused = narrow_dir(&file, &trust, Kind::Program).unwrap_err();
    assert!(matches!(refused, SecureDirError::WrongKind { .. }), "{refused}");
}
