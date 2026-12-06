//! Tests of the pure rules and of the folder checks. The file functions are
//! tested in `tests_files.rs` and the log functions in `tests_log.rs`.

use super::create::create_dir_with_sddl;
use super::*;
use std::fs;
use std::path::{Path, PathBuf};

pub(super) const USER: &str = "S-1-5-21-1111111111-2222222222-3333333333-1001";
pub(super) const USERS: &str = "S-1-5-32-545";
pub(super) const FULL: u32 = 0x001f_01ff;
pub(super) const READ_EXECUTE: u32 = 0x0012_00a9;
/// `OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE`: applies here and inside.
pub(super) const INHERITS: u8 = 0x03;
/// `INHERITED_ACE`: the entry came down from the parent.
pub(super) const INHERITED: u8 = 0x10;

/// A fresh, empty folder under the system temporary folder, removed again
/// when the test ends, whether it passed or not.
pub(super) struct Scratch(PathBuf);

impl Scratch {
    pub(super) fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("gt-platform-secure-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    pub(super) fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // A junction inside is removed as the link it is, not followed.
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Makes `link` a junction to `target`. `mklink /J` needs no privilege; it
/// is the documented way to make one.
pub(super) fn junction(link: &Path, target: &Path) {
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
}

/// The trust rule for tests and the SID of the account they run as.
pub(super) fn me() -> (Trust, String) {
    let sid = crate::token::current_process_token_facts().unwrap().user_sid;
    (Trust::with_account(&sid).unwrap(), sid)
}

/// A folder owned by this user in which the Users group may also write:
/// what a folder made with plain `mkdir` under `\ProgramData` amounts to.
pub(super) fn dir_writable_by_users(path: &Path, owner: &str) {
    let sddl = format!("O:{owner}D:P(A;OICI;FA;;;{owner})(A;OICI;0x1301bf;;;{USERS})");
    assert!(create_dir_with_sddl(path, &sddl).unwrap());
}

/// The DACL as (account, rights, flags) triples.
pub(super) fn granted(security: &Security) -> Vec<(&str, u32, u8)> {
    security.dacl.as_ref().unwrap().iter().map(|e| (e.sid.as_str(), e.mask, e.flags)).collect()
}

fn allow(sid: &str, mask: u32) -> AccessEntry {
    AccessEntry { ace_type: ACCESS_ALLOWED_ACE_TYPE, flags: 0, mask, sid: sid.to_owned() }
}

fn security(owner: &str, entries: Vec<AccessEntry>) -> Security {
    Security { owner_sid: owner.to_owned(), dacl: Some(entries) }
}

/// What `create_protected_dir` produces for the machine rule's program
/// folder.
fn protected() -> Vec<AccessEntry> {
    vec![
        allow(LOCAL_SYSTEM_SID, FULL),
        allow(ADMINISTRATORS_GROUP_SID, FULL),
        allow(USERS, READ_EXECUTE),
    ]
}

#[test]
fn the_machine_rule_accepts_only_system_and_administrators_as_owner() {
    let trust = Trust::machine();
    for owner in [LOCAL_SYSTEM_SID, ADMINISTRATORS_GROUP_SID] {
        assert!(judge_owner(&security(owner, protected()), &trust).is_ok(), "{owner}");
    }
    for owner in [USER, USERS, "S-1-3-0", "S-1-5-19", "S-1-5-32-5440", TRUSTED_INSTALLER_SID, ""] {
        let refused = judge_owner(&security(owner, protected()), &trust);
        assert!(matches!(refused, Err(SecureDirError::Owner { .. })), "{owner}");
    }
    assert!(judge_owner(&security(USER, protected()), &Trust::with_account(USER).unwrap()).is_ok());
}

#[test]
fn the_dacl_must_give_write_rights_to_trusted_accounts_only() {
    let trust = Trust::machine();
    let judge = |entries: Vec<AccessEntry>| judge_dacl(&security(LOCAL_SYSTEM_SID, entries), &trust);
    assert!(judge(protected()).is_ok());
    assert!(judge(Vec::new()).is_ok(), "an empty DACL grants nothing");
    // What Users get on the data folder itself is not a write right.
    assert_eq!(USERS_DATA_DIR_RIGHTS & WRITE_RIGHTS, 0);
    assert_eq!(USERS_PROGRAM_RIGHTS & WRITE_RIGHTS, 0);
    assert!(judge(vec![allow(LOCAL_SYSTEM_SID, FULL), allow(USERS, USERS_DATA_DIR_RIGHTS)]).is_ok());
    // What \ProgramData hands down to a folder made with plain mkdir:
    // Users may add files (WD) and folders (AD).
    let mut inherited = protected();
    inherited.push(allow(USERS, 0x0002 | 0x0004));
    assert!(matches!(judge(inherited), Err(SecureDirError::Writable { mask: 0x6, .. })));
    // Each write right on its own is enough to refuse.
    for bit in 0..32 {
        let mask = 1u32 << bit;
        let refused = judge(vec![allow(USER, READ_EXECUTE | mask)]).is_err();
        assert_eq!(refused, mask & WRITE_RIGHTS != 0, "bit {bit}");
    }
    // CREATOR OWNER with generic all, as inherited folders carry it. For
    // the app's own folder an inherit-only entry counts like any other: it
    // decides who can change what is created inside.
    let mut creator_owner = allow("S-1-3-0", 0x1000_0000);
    creator_owner.flags = INHERITS | INHERIT_ONLY_ACE;
    assert!(judge(vec![creator_owner]).is_err());
    // A deny entry takes rights away and is never a reason to refuse.
    let deny =
        AccessEntry { ace_type: ACCESS_DENIED_ACE_TYPE, flags: 0, mask: FULL, sid: USER.into() };
    assert!(judge(vec![deny, allow(LOCAL_SYSTEM_SID, FULL)]).is_ok());
    // Anything else (object, callback, audit entries) is not understood.
    let odd = AccessEntry { ace_type: 9, flags: 0, mask: 0, sid: String::new() };
    assert!(matches!(judge(vec![odd]), Err(SecureDirError::UnknownAce { ace_type: 9 })));
    let none = Security { owner_sid: LOCAL_SYSTEM_SID.into(), dacl: None };
    assert!(matches!(judge_dacl(&none, &trust), Err(SecureDirError::NoDacl)));
}

#[test]
fn the_parent_rule_looks_at_the_owner_and_at_who_can_remove_entries() {
    // \ProgramData as Windows sets it up: every user may add entries, and
    // CREATOR OWNER gets full control of what it makes (inherit-only).
    let inherit_only = |sid: &str, mask: u32| AccessEntry {
        ace_type: ACCESS_ALLOWED_ACE_TYPE,
        flags: INHERITS | INHERIT_ONLY_ACE,
        mask,
        sid: sid.to_owned(),
    };
    let program_data = || {
        vec![
            allow(LOCAL_SYSTEM_SID, FULL),
            allow(ADMINISTRATORS_GROUP_SID, FULL),
            inherit_only("S-1-3-0", 0x1000_0000),
            allow(USERS, READ_EXECUTE),
            allow(USERS, 0x0002 | 0x0004 | 0x0010 | 0x0100),
        ]
    };
    for owner in [LOCAL_SYSTEM_SID, ADMINISTRATORS_GROUP_SID, TRUSTED_INSTALLER_SID] {
        assert!(judge_parent(&security(owner, program_data())).is_ok(), "{owner}");
    }
    for owner in [USER, USERS, "S-1-3-0", "S-1-5-19", ""] {
        let refused = judge_parent(&security(owner, program_data()));
        assert!(matches!(refused, Err(SecureDirError::ParentOwner { .. })), "{owner}");
    }
    // Each of the five rights refuses on its own when it applies to the
    // folder itself; no other right does.
    for bit in 0..32 {
        let mask = 1u32 << bit;
        let mut entries = program_data();
        entries.push(allow(USERS, mask));
        let refused = judge_parent(&security(LOCAL_SYSTEM_SID, entries));
        assert_eq!(refused.is_err(), mask & PARENT_FORBIDDEN_RIGHTS != 0, "bit {bit}");
        let mut entries = program_data();
        entries.push(inherit_only(USERS, mask));
        assert!(judge_parent(&security(LOCAL_SYSTEM_SID, entries)).is_ok(), "bit {bit}");
    }
    assert_eq!(PARENT_FORBIDDEN_RIGHTS.count_ones(), 5);
    let removable = judge_parent(&security(LOCAL_SYSTEM_SID, vec![allow(USER, 0x0040)]));
    assert!(matches!(removable, Err(SecureDirError::Removable { mask: 0x40, .. })));
    // TrustedInstaller holding full control, as on the Program Files folder.
    let program_files = vec![allow(TRUSTED_INSTALLER_SID, FULL), allow(USERS, READ_EXECUTE)];
    assert!(judge_parent(&security(TRUSTED_INSTALLER_SID, program_files)).is_ok());
    // Fail closed on what is not understood, unless it is inherit-only.
    let odd = |flags| AccessEntry { ace_type: 9, flags, mask: 0, sid: String::new() };
    let refused = judge_parent(&security(LOCAL_SYSTEM_SID, vec![odd(0)]));
    assert!(matches!(refused, Err(SecureDirError::UnknownAce { ace_type: 9 })));
    assert!(judge_parent(&security(LOCAL_SYSTEM_SID, vec![odd(INHERIT_ONLY_ACE)])).is_ok());
    let none = Security { owner_sid: LOCAL_SYSTEM_SID.into(), dacl: None };
    assert!(matches!(judge_parent(&none), Err(SecureDirError::NoDacl)));
}

#[test]
fn the_descriptors_are_protected_and_name_only_plain_sids() {
    let machine = Trust::machine();
    assert_eq!(
        machine.dir_sddl(Kind::Data),
        "O:S-1-5-32-544D:P(A;OICI;FA;;;S-1-5-18)(A;OICI;FA;;;S-1-5-32-544)\
         (A;;0x120080;;;S-1-5-32-545)"
    );
    // The program folder: Users read and run on the folder itself, which
    // nothing inside inherits; the same whichever program kind is named.
    for kind in [Kind::Program, Kind::CommandLineProgram, Kind::ServiceProgram] {
        assert_eq!(
            machine.dir_sddl(kind),
            "O:S-1-5-32-544D:P(A;OICI;FA;;;S-1-5-18)(A;OICI;FA;;;S-1-5-32-544)\
             (A;;0x1200a9;;;S-1-5-32-545)",
            "{kind:?}"
        );
    }
    // A data file and the lock file: nothing for Users.
    for kind in [Kind::Data, Kind::Program] {
        assert_eq!(
            machine.file_sddl(kind),
            "O:S-1-5-32-544D:P(A;;FA;;;S-1-5-18)(A;;FA;;;S-1-5-32-544)",
            "{kind:?}"
        );
    }
    assert_eq!(
        machine.file_sddl(Kind::CommandLineProgram),
        "O:S-1-5-32-544D:P(A;;FA;;;S-1-5-18)(A;;FA;;;S-1-5-32-544)(A;;0x1200a9;;;S-1-5-32-545)"
    );
    assert_eq!(
        machine.file_sddl(Kind::ServiceProgram),
        "O:S-1-5-32-544D:P(A;;FA;;;S-1-5-18)(A;;FA;;;S-1-5-32-544)(A;;0x120080;;;S-1-5-32-545)"
    );
    let with = Trust::with_account(USER).unwrap();
    for sddl in [with.dir_sddl(Kind::Data), with.dir_sddl(Kind::Program)] {
        assert!(sddl.starts_with(&format!("O:{USER}D:P")));
        assert!(sddl.contains(&format!("(A;OICI;FA;;;{USER})")));
    }
    assert!(with.file_sddl(Kind::Data).ends_with(&format!("(A;;FA;;;{USER})")));
    // Naming an account that is already trusted adds no second entry.
    let system = Trust::with_account(LOCAL_SYSTEM_SID).unwrap();
    assert_eq!(system.dir_sddl(Kind::Data).matches("S-1-5-18").count(), 2);
    for bad in ["", "BA", "S-1-", "S-1-5-", "S-1-5-18)(A;;FA;;;WD", "S-1-5--18", "s-1-5-18"] {
        assert!(matches!(Trust::with_account(bad), Err(SecureDirError::BadSid(_))), "{bad:?}");
    }
}

#[test]
fn a_created_data_folder_is_protected_and_closed_to_users() {
    let (trust, me) = me();
    let scratch = Scratch::new("data");
    let dir = scratch.join("GPUTuner2");
    assert!(ensure_dir(&dir, &trust, Kind::Data).unwrap(), "created");
    assert!(!ensure_dir(&dir, &trust, Kind::Data).unwrap(), "already there, and still passes");
    assert!(!create_protected_dir(&dir, &trust, Kind::Data).unwrap());
    check_dir(&dir, &trust).unwrap();
    // Exactly the entries asked for: nothing came down from the parent, and
    // what Users get is on the folder itself only.
    let found = dir_security(&dir).unwrap();
    assert_eq!(found.owner_sid, me);
    let expected = [
        (LOCAL_SYSTEM_SID, FULL, INHERITS),
        (ADMINISTRATORS_GROUP_SID, FULL, INHERITS),
        (me.as_str(), FULL, INHERITS),
        (USERS, USERS_DATA_DIR_RIGHTS, 0),
    ];
    assert_eq!(granted(&found), expected);
    // A folder made inside inherits the trusted accounts and no Users entry.
    fs::create_dir(dir.join("inside")).unwrap();
    let inside = dir_security(&dir.join("inside")).unwrap();
    let inherited: Vec<_> = expected[..3].iter().map(|(s, m, f)| (*s, *m, f | INHERITED)).collect();
    assert_eq!(granted(&inside), inherited);
    // A directory is not a file, a file is not a directory, and a folder
    // that is not there is told apart from one that fails the check.
    fs::write(dir.join("file"), b"{}").unwrap();
    let refused = check_dir(&dir.join("file"), &trust).unwrap_err();
    assert!(matches!(refused, SecureDirError::WrongKind { .. }) && !refused.is_not_found());
    let absent = check_dir(&dir.join("absent"), &trust).unwrap_err();
    assert!(matches!(absent, SecureDirError::Open(_)) && absent.is_not_found());
}

#[test]
fn a_created_program_folder_lets_users_list_it_and_hands_nothing_down_to_them() {
    let (trust, me) = me();
    let scratch = Scratch::new("program");
    let dir = scratch.join("GPUTuner2");
    assert!(ensure_dir(&dir, &trust, Kind::Program).unwrap());
    let found = dir_security(&dir).unwrap();
    let expected = [
        (LOCAL_SYSTEM_SID, FULL, INHERITS),
        (ADMINISTRATORS_GROUP_SID, FULL, INHERITS),
        (me.as_str(), FULL, INHERITS),
        (USERS, USERS_PROGRAM_RIGHTS, 0),
    ];
    assert_eq!(granted(&found), expected);
    check_dir(&dir, &trust).unwrap();
    // A folder made inside inherits the trusted accounts and no Users entry.
    fs::create_dir(dir.join("inside")).unwrap();
    let inside = dir_security(&dir.join("inside")).unwrap();
    let inherited: Vec<_> = expected[..3].iter().map(|(s, m, f)| (*s, *m, f | INHERITED)).collect();
    assert_eq!(granted(&inside), inherited);
}

#[test]
fn an_ordinary_folder_fails_the_machine_rule() {
    // Made the ordinary way in the temporary folder: this user can write it
    // (and, unless the test runs elevated, owns it).
    let scratch = Scratch::new("ordinary");
    let dir = scratch.join("GPUTuner2");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("settings.json"), b"{}").unwrap();
    let machine = Trust::machine();
    let untrusted =
        |e: &SecureDirError| matches!(e, SecureDirError::Owner { .. } | SecureDirError::Writable { .. });
    let refused = check_dir(&dir, &machine).unwrap_err();
    assert!(untrusted(&refused), "{refused}");
    // It is found, not created, and refused all the same; and nothing in it
    // is read, written or appended to.
    for kind in [Kind::Data, Kind::Program] {
        assert!(untrusted(&ensure_dir(&dir, &machine, kind).unwrap_err()));
    }
    assert!(untrusted(&read_file(&dir, "settings.json", &machine, 1024).unwrap_err()));
    assert!(untrusted(&read_tail(&dir, "settings.json", &machine, 1024).unwrap_err()));
    assert!(untrusted(&write_file(&dir, "settings.json", &machine, Kind::Data, b"[]").unwrap_err()));
    assert!(untrusted(&append_line(&dir, "service.log", &machine, 1024, "x").unwrap_err()));
    assert_eq!(fs::read(dir.join("settings.json")).unwrap(), b"{}");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "nothing was added");

    if crate::elevation::is_elevated() == Some(false) {
        let planted = check_file(&dir.join("settings.json"), &machine);
        assert!(matches!(planted, Err(SecureDirError::Owner { .. })), "{planted:?}");
        // Nor can this user create the machine folder: the owner cannot be
        // assigned, and nothing is left behind.
        let target = scratch.join("machine");
        for kind in [Kind::Data, Kind::Program] {
            let made = ensure_dir(&target, &machine, kind);
            assert!(matches!(made, Err(SecureDirError::Api { call: "CreateDirectoryW", .. })));
            assert!(!target.exists());
        }
        // The same holds for a file inside a folder this user does own.
        let made = create_new_file(&scratch.join("machine.json"), &machine, Kind::Data);
        assert!(matches!(made, Err(SecureDirError::Api { call: "CreateFileW", .. })), "{made:?}");
        assert!(!scratch.join("machine.json").exists());
    }
}

#[test]
fn a_folder_that_users_can_write_is_refused() {
    let (trust, me) = me();
    let scratch = Scratch::new("users");
    let dir = scratch.join("GPUTuner2");
    dir_writable_by_users(&dir, &me);
    fs::write(dir.join("settings.json"), b"{}").unwrap();
    let writable =
        |e: &SecureDirError| matches!(e, SecureDirError::Writable { sid, .. } if sid == USERS);
    let refused = check_dir(&dir, &trust).unwrap_err();
    assert!(writable(&refused), "{refused}");
    assert_eq!(refused.to_string(), "can be written by S-1-5-32-545 (rights 0x001301bf)");
    assert!(writable(&ensure_dir(&dir, &trust, Kind::Data).unwrap_err()));
    assert!(writable(&read_file(&dir, "settings.json", &trust, 1024).unwrap_err()));
    assert!(writable(&write_file(&dir, "settings.json", &trust, Kind::Data, b"[]").unwrap_err()));
    assert!(writable(&append_line(&dir, "service.log", &trust, 1024, "x").unwrap_err()));
    // Refused means untouched: the check never resets the permissions.
    assert_eq!(fs::read(dir.join("settings.json")).unwrap(), b"{}");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    assert!(writable(&check_dir(&dir, &trust).unwrap_err()));
}

#[test]
fn a_junction_is_refused_even_when_its_target_would_pass() {
    let (trust, _) = me();
    let scratch = Scratch::new("junction");
    let target = scratch.join("target");
    assert!(ensure_dir(&target, &trust, Kind::Data).unwrap());
    write_file(&target, "settings.json", &trust, Kind::Data, b"{}").unwrap();
    let link = scratch.join("GPUTuner2");
    junction(&link, &target);
    check_dir(&target, &trust).unwrap();
    let is_link = |e: &SecureDirError| matches!(e, SecureDirError::ReparsePoint { .. });
    assert!(is_link(&check_dir(&link, &trust).unwrap_err()));
    assert!(is_link(&check_parent(&link).unwrap_err()));
    // Found rather than created, and then refused.
    assert!(is_link(&ensure_dir(&link, &trust, Kind::Data).unwrap_err()));
    assert!(is_link(&read_file(&link, "settings.json", &trust, 1024).unwrap_err()));
    assert!(is_link(&read_tail(&link, "settings.json", &trust, 1024).unwrap_err()));
    assert!(is_link(&write_file(&link, "settings.json", &trust, Kind::Data, b"[]").unwrap_err()));
    assert!(is_link(&append_line(&link, "service.log", &trust, 1024, "x").unwrap_err()));
    // Nothing went through the link.
    assert_eq!(fs::read(target.join("settings.json")).unwrap(), b"{}");
    assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
    // Setting the link aside renames the link itself; its target stays.
    rename_entry_aside(&link, "GPUTuner2.untrusted-1-abc").unwrap();
    assert!(!link.exists());
    let aside = scratch.join("GPUTuner2.untrusted-1-abc");
    assert!(is_link(&check_dir(&aside, &trust).unwrap_err()));
    assert!(target.join("settings.json").exists());
    // The name is free again, and a real folder can take it.
    assert!(ensure_dir(&link, &trust, Kind::Data).unwrap());
    fs::remove_dir(&aside).unwrap();
}

#[test]
fn renaming_aside_never_replaces_and_stays_in_the_folder() {
    let scratch = Scratch::new("aside");
    let (first, second) = (scratch.join("first"), scratch.join("second"));
    fs::create_dir(&first).unwrap();
    fs::write(first.join("kept"), b"1").unwrap();
    fs::write(&second, b"2").unwrap();
    let taken = rename_entry_aside(&first, "second");
    assert!(matches!(taken, Err(SecureDirError::AlreadyExists)), "{taken:?}");
    let bad =
        ["", ".", "..", r"..\escaped", "a/b", r"sub\name", "C:name", "name:stream", "a*", "trail."];
    for bad in bad {
        let refused = rename_entry_aside(&first, bad);
        assert!(matches!(refused, Err(SecureDirError::BadName(_))), "{bad:?}");
    }
    assert!(first.join("kept").exists() && fs::read(&second).unwrap() == b"2");
    rename_entry_aside(&first, "third").unwrap();
    assert!(!first.exists() && scratch.join("third").join("kept").exists());
    rename_entry_aside(&second, "fourth").unwrap();
    assert_eq!(fs::read(scratch.join("fourth")).unwrap(), b"2");
    let missing = rename_entry_aside(&first, "fifth");
    assert!(matches!(missing, Err(SecureDirError::Api { call: "MoveFileExW", .. })), "{missing:?}");
}

#[test]
fn random_suffixes_are_sixteen_hex_digits_and_differ() {
    let all: Vec<String> = (0..64).map(|_| random_suffix()).collect();
    for suffix in &all {
        assert_eq!(suffix.len(), 16);
        assert!(suffix.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)), "{suffix}");
    }
    let distinct: std::collections::HashSet<&String> = all.iter().collect();
    assert_eq!(distinct.len(), all.len());
}

/// The Start menu programs folder as Windows leaves it on the development
/// machine (read on 2026-12-06): SYSTEM and Administrators full control,
/// Users and Everyone read and run, all inherited, and the signed-in user
/// `DELETE | FILE_DELETE_CHILD`, inherited too.
fn start_menu_programs(extra: Vec<AccessEntry>) -> Security {
    let inherited = |sid: &str, mask: u32| AccessEntry {
        ace_type: ACCESS_ALLOWED_ACE_TYPE,
        flags: INHERITS | INHERITED,
        mask,
        sid: sid.to_owned(),
    };
    let mut entries = vec![
        inherited(USER, 0x0001_0040),
        inherited(LOCAL_SYSTEM_SID, FULL),
        inherited(ADMINISTRATORS_GROUP_SID, FULL),
        inherited(USERS, READ_EXECUTE),
        inherited("S-1-1-0", READ_EXECUTE),
    ];
    entries.extend(extra);
    security(LOCAL_SYSTEM_SID, entries)
}

#[test]
fn the_shortcut_folder_rule_tolerates_delete_rights_and_nothing_else_that_changes_it() {
    assert_eq!(SHORTCUT_FOLDER_FORBIDDEN_RIGHTS, 0x500c_0116);
    // Windows' own folder, with the delete-only grant: passes.
    judge_shortcut_folder(&start_menu_programs(vec![])).unwrap();
    // Delete-only for another account directly on the folder: passes.
    judge_shortcut_folder(&start_menu_programs(vec![allow(USERS, 0x0001_0040)])).unwrap();
    // Owned by TrustedInstaller or Administrators: passes.
    for owner in [TRUSTED_INSTALLER_SID, ADMINISTRATORS_GROUP_SID] {
        let mut found = start_menu_programs(vec![]);
        found.owner_sid = owner.to_owned();
        judge_shortcut_folder(&found).unwrap();
    }
    // Each right that adds an entry or changes the folder's security, held
    // by another account, fails; so do GENERIC_WRITE and GENERIC_ALL.
    let named = [
        ("add a file", 0x0002),
        ("add a subfolder", 0x0004),
        ("write extended attributes", 0x0010),
        ("write attributes", 0x0100),
        ("write the access list", 0x0004_0000),
        ("take ownership", 0x0008_0000),
        ("generic all", 0x1000_0000),
        ("generic write", 0x4000_0000),
    ];
    for (what, mask) in named {
        let refused = judge_shortcut_folder(&start_menu_programs(vec![allow(USER, mask)]));
        assert!(
            matches!(&refused, Err(SecureDirError::Writable { sid, mask: m }) if sid == USER && *m == mask),
            "{what}: {refused:?}"
        );
    }
    // An add grant that is inherit-only says nothing about the folder: passes.
    let inherit_only = AccessEntry {
        ace_type: ACCESS_ALLOWED_ACE_TYPE,
        flags: INHERITS | INHERIT_ONLY_ACE,
        mask: 0x0002 | 0x0004,
        sid: USER.to_owned(),
    };
    judge_shortcut_folder(&start_menu_programs(vec![inherit_only])).unwrap();
    // A deny entry is passed over; an entry of an unknown kind is refused.
    let deny = AccessEntry { ace_type: ACCESS_DENIED_ACE_TYPE, ..allow(USER, FULL) };
    judge_shortcut_folder(&start_menu_programs(vec![deny])).unwrap();
    let odd = AccessEntry { ace_type: 9, ..allow(USER, 0) };
    let refused = judge_shortcut_folder(&start_menu_programs(vec![odd]));
    assert!(matches!(refused, Err(SecureDirError::UnknownAce { ace_type: 9 })), "{refused:?}");
    // An untrusted owner fails; no access list fails.
    let mut found = start_menu_programs(vec![]);
    found.owner_sid = USER.to_owned();
    let refused = judge_shortcut_folder(&found);
    assert!(matches!(&refused, Err(SecureDirError::ParentOwner { sid }) if sid == USER), "{refused:?}");
    let no_dacl = Security { owner_sid: LOCAL_SYSTEM_SID.to_owned(), dacl: None };
    let refused = judge_shortcut_folder(&no_dacl);
    assert!(matches!(refused, Err(SecureDirError::NoDacl)), "{refused:?}");
}

#[test]
fn the_shortcut_folder_check_refuses_a_junction_and_a_folder_this_user_owns() {
    let (_, me) = me();
    let scratch = Scratch::new("shortcutfolder");
    // A folder made under the temporary folder, with a delete-only grant
    // for Users set by the test: owned by this user, so it fails on the
    // owner (unless the test runs elevated, when Administrators own it).
    let dir = scratch.join("Programs");
    let sddl = format!("O:{me}D:P(A;OICI;FA;;;{me})(A;OICI;0x10040;;;{USERS})");
    assert!(create_dir_with_sddl(&dir, &sddl).unwrap());
    let found = dir_security(&dir).unwrap();
    assert_eq!(granted(&found)[1], (USERS, 0x0001_0040, INHERITS));
    if crate::elevation::is_elevated() == Some(false) {
        let refused = check_shortcut_folder(&dir);
        assert!(matches!(&refused, Err(SecureDirError::ParentOwner { sid }) if *sid == me), "{refused:?}");
    }
    // A junction at the last level fails as a link, before its owner or
    // access list is looked at.
    let link = scratch.join("Programs link");
    junction(&link, &dir);
    let refused = check_shortcut_folder(&link);
    assert!(matches!(refused, Err(SecureDirError::ReparsePoint { .. })), "{refused:?}");
    fs::remove_dir(&link).unwrap();
}
