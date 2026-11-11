use super::*;
use std::fs;
use std::path::PathBuf;

const USER: &str = "S-1-5-21-1111111111-2222222222-3333333333-1001";
const USERS: &str = "S-1-5-32-545";
const FULL: u32 = 0x001f_01ff;
const READ_EXECUTE: u32 = 0x0012_00a9;

fn allow(sid: &str, mask: u32) -> AccessEntry {
    AccessEntry { ace_type: ACCESS_ALLOWED_ACE_TYPE, mask, sid: sid.to_owned() }
}

fn security(owner: &str, entries: Vec<AccessEntry>) -> Security {
    Security { owner_sid: owner.to_owned(), dacl: Some(entries) }
}

/// What `create_protected_dir` produces for the machine rule.
fn protected() -> Vec<AccessEntry> {
    vec![
        allow(LOCAL_SYSTEM_SID, FULL),
        allow(ADMINISTRATORS_GROUP_SID, FULL),
        allow(USERS, READ_EXECUTE),
    ]
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gt-platform-secure-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

#[test]
fn the_machine_rule_accepts_only_system_and_administrators_as_owner() {
    let trust = Trust::machine();
    for owner in [LOCAL_SYSTEM_SID, ADMINISTRATORS_GROUP_SID] {
        assert!(judge_owner(&security(owner, protected()), &trust).is_ok(), "{owner}");
    }
    for owner in [USER, USERS, "S-1-3-0", "S-1-5-19", "S-1-5-32-5440", ""] {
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
    // What %ProgramData% hands down to a folder made with plain mkdir:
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
    // CREATOR OWNER with generic all, as inherited folders carry it.
    assert!(judge(vec![allow("S-1-3-0", 0x1000_0000)]).is_err());
    // A deny entry takes rights away and is never a reason to refuse.
    let deny = AccessEntry { ace_type: ACCESS_DENIED_ACE_TYPE, mask: FULL, sid: USER.into() };
    assert!(judge(vec![deny, allow(LOCAL_SYSTEM_SID, FULL)]).is_ok());
    // Anything else (object, callback, audit entries) is not understood.
    let odd = AccessEntry { ace_type: 9, mask: 0, sid: String::new() };
    assert!(matches!(judge(vec![odd]), Err(SecureDirError::UnknownAce { ace_type: 9 })));
    let none = Security { owner_sid: LOCAL_SYSTEM_SID.into(), dacl: None };
    assert!(matches!(judge_dacl(&none, &trust), Err(SecureDirError::NoDacl)));
}

#[test]
fn the_descriptor_is_protected_and_names_only_plain_sids() {
    assert_eq!(
        Trust::machine().sddl(),
        "O:S-1-5-32-544D:P(A;OICI;FA;;;S-1-5-18)(A;OICI;FA;;;S-1-5-32-544)\
         (A;OICI;0x1200a9;;;S-1-5-32-545)"
    );
    let with = Trust::with_account(USER).unwrap();
    assert!(with.sddl().starts_with(&format!("O:{USER}D:P")));
    assert!(with.sddl().contains(&format!("(A;OICI;FA;;;{USER})")));
    // Naming an account that is already trusted adds no second entry.
    assert_eq!(Trust::with_account(LOCAL_SYSTEM_SID).unwrap().sddl().matches("S-1-5-18").count(), 2);
    for bad in ["", "BA", "S-1-", "S-1-5-", "S-1-5-18)(A;;FA;;;WD", "S-1-5--18", "s-1-5-18"] {
        assert!(matches!(Trust::with_account(bad), Err(SecureDirError::BadSid(_))), "{bad:?}");
    }
}

#[test]
fn a_created_directory_is_protected_and_passes_its_own_check() {
    let trust = Trust::with_current_user().unwrap();
    let dir = temp_dir("created");
    assert!(create_protected_dir(&dir, &trust).unwrap());
    assert!(!create_protected_dir(&dir, &trust).unwrap(), "already there");
    check_dir(&dir, &trust).unwrap();
    // Exactly the entries asked for: nothing came down from the parent.
    let found = dir_security(&dir).unwrap();
    let granted: Vec<(&str, u32)> =
        found.dacl.as_ref().unwrap().iter().map(|e| (e.sid.as_str(), e.mask)).collect();
    let me = found.owner_sid.as_str();
    let expected = [
        (LOCAL_SYSTEM_SID, FULL),
        (ADMINISTRATORS_GROUP_SID, FULL),
        (me, FULL),
        (USERS, READ_EXECUTE),
    ];
    assert_eq!(granted, expected);
    // A file made inside inherits the same protection and a trusted owner.
    let file = dir.join("inside.json");
    fs::write(&file, b"{}").unwrap();
    let (_, len) = open_trusted_file(&file, &trust).unwrap().unwrap();
    assert_eq!(len, 2);
    // A directory is not a file, a file is not a directory.
    assert!(matches!(check_dir(&file, &trust), Err(SecureDirError::WrongKind { .. })));
    assert!(matches!(check_dir(&dir.join("absent"), &trust), Err(SecureDirError::Open(_))));
    let missing = open_trusted_file(&dir.join("absent"), &trust).unwrap_err();
    assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_ordinary_folder_fails_the_machine_rule() {
    // Made the ordinary way in the temporary folder: this user can write it
    // (and, unless the test runs elevated, owns it).
    let dir = temp_dir("ordinary");
    fs::create_dir_all(&dir).unwrap();
    let refused = check_dir(&dir, &Trust::machine()).unwrap_err();
    assert!(
        matches!(refused, SecureDirError::Owner { .. } | SecureDirError::Writable { .. }),
        "{refused}"
    );
    let file = dir.join("planted.json");
    fs::write(&file, b"{}").unwrap();
    if crate::elevation::is_elevated() == Some(false) {
        let planted = open_trusted_file(&file, &Trust::machine()).unwrap();
        assert!(matches!(planted, Err(SecureDirError::Owner { .. })));
        // Nor can this user create the machine directory: the owner cannot
        // be assigned, and nothing is left behind.
        let made = create_protected_dir(&dir.join("machine"), &Trust::machine());
        assert!(matches!(made, Err(SecureDirError::Api { call: "CreateDirectoryW", .. })));
        assert!(!dir.join("machine").exists());
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_junction_is_refused_even_when_its_target_would_pass() {
    let trust = Trust::with_current_user().unwrap();
    let root = temp_dir("junction");
    fs::create_dir_all(&root).unwrap();
    let target = root.join("target");
    assert!(create_protected_dir(&target, &trust).unwrap());
    let link = root.join("link");
    // `mklink /J` needs no privilege; it is the documented way to make one.
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(&target)
        .output()
        .unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    check_dir(&target, &trust).unwrap();
    let refused = check_dir(&link, &trust);
    assert!(matches!(refused, Err(SecureDirError::ReparsePoint { .. })), "{refused:?}");
    // Removing a junction removes the link only.
    fs::remove_dir(&link).unwrap();
    assert!(target.exists());
    fs::remove_dir_all(&root).unwrap();
}
