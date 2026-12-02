//! Tests of the shared wording. All pure.

use std::path::Path;

use super::*;

fn stopped(win32_exit_code: u32, service_exit_code: u32) -> Status {
    Status {
        state: State::Stopped,
        process_id: None,
        pending_process_id: None,
        win32_exit_code,
        service_exit_code,
        checkpoint: 0,
        wait_hint_ms: 0,
    }
}

#[test]
fn well_known_accounts_are_named_and_others_shown_as_they_are() {
    assert_eq!(account("S-1-5-18"), "SYSTEM (S-1-5-18)");
    assert_eq!(account("S-1-5-32-544"), "Administrators (S-1-5-32-544)");
    assert_eq!(account("S-1-5-32-545"), "Users (S-1-5-32-545)");
    assert_eq!(account("S-1-5-19"), "LocalService (S-1-5-19)");
    assert_eq!(account("S-1-5-21-1-2-3-1001"), "S-1-5-21-1-2-3-1001");
    assert_eq!(account(""), "an unknown account");
    assert!(is_system_or_administrators("S-1-5-18"));
    assert!(is_system_or_administrators("S-1-5-32-544"));
    for other in ["S-1-5-19", "S-1-5-32-545", "S-1-5-21-1-2-3-1001", ""] {
        assert!(!is_system_or_administrators(other), "{other}");
    }
}

#[test]
fn control_and_invisible_characters_are_replaced_before_printing() {
    assert_eq!(printable("plain text, 100 %"), "plain text, 100 %");
    assert_eq!(printable("a\tb"), "a b");
    assert_eq!(printable("\u{1b}[31mred\u{1b}[0m"), "?[31mred?[0m");
    assert_eq!(printable("bell\u{7}back\u{8}nul\0del\u{7f}c1\u{9b}"), "bell?back?nul?del?c1?");
    // Text that would be shown in another order, or not at all.
    assert_eq!(printable("exe.\u{202e}cod\u{202c}"), "exe.?cod?");
    assert_eq!(printable("a\u{200b}b\u{feff}c\u{2028}d"), "a?b?c?d");
    // Ordinary text in any language is left alone.
    assert_eq!(printable("Grüße, 日本語, Ελληνικά"), "Grüße, 日本語, Ελληνικά");
}

#[test]
fn a_cut_tail_drops_its_first_partial_line_and_a_whole_file_keeps_it() {
    let bytes = b"half a line\r\n2026-11-11T10:00:00Z one\r\n2026-11-11T10:00:01Z two\n";
    assert_eq!(tail_lines(bytes, true), ["2026-11-11T10:00:00Z one", "2026-11-11T10:00:01Z two"]);
    assert_eq!(tail_lines(bytes, false).len(), 3);
    assert_eq!(tail_lines(b"", false), Vec::<String>::new());
    // One long line without a line feed is shown rather than dropped.
    assert_eq!(tail_lines(b"only line", true), ["only line"]);
    // Bytes that are not UTF-8, and an escape sequence, do no harm.
    let odd = tail_lines(b"ok\n\xff\xfe \x1b[2J\n", false);
    assert_eq!(odd.len(), 2);
    assert!(!odd[1].contains('\u{1b}'), "{odd:?}");
}

#[test]
fn a_stopped_service_is_described_with_its_exit_code_by_name() {
    assert_eq!(
        state_line(&stopped(1066, 2)),
        "stopped; it last ended with service exit code 2 (the pipe name is held by another \
         process)"
    );
    assert_eq!(
        state_line(&stopped(1067, 0)),
        "stopped; it last ended with Windows error 1067 (the service's process ended unexpectedly)"
    );
    // A requested stop, and a service that was registered and never run.
    assert_eq!(state_line(&stopped(0, 0)), "stopped; it last ended without an error (exit code 0)");
    assert_eq!(
        state_line(&stopped(1077, 0)),
        "stopped; it has not been started since Windows started (Windows error 1077)"
    );
    let running = Status { state: State::Running, process_id: Some(4321), ..stopped(0, 0) };
    assert_eq!(state_line(&running), "running, process id 4321");
}

#[test]
fn only_a_refusal_by_windows_counts_as_needing_rights() {
    let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    assert!(is_access_denied(&SecureDirError::Open(denied)));
    assert!(is_access_denied(&SecureDirError::Api { call: "CreateFileW", code: 0x8007_0005 }));
    assert!(!is_access_denied(&SecureDirError::Owner { sid: "S-1-5-21-1".into() }));
    assert!(!is_access_denied(&SecureDirError::NoDacl));
    let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
    assert!(!is_access_denied(&SecureDirError::Open(missing)));
}

#[test]
fn a_plain_path_gives_one_command_that_every_terminal_takes() {
    let exe = Path::new(r"C:\Users\someone\tools\gputuner-0.1\gputuner.exe");
    assert_eq!(
        command_lines(exe, "install"),
        [r"C:\Users\someone\tools\gputuner-0.1\gputuner.exe service install"]
    );
    // A short name, as Windows may report a path.
    let short = Path::new(r"C:\PROGRA~1\GPUTuner2\gputuner.exe");
    assert_eq!(command_lines(short, "stop"), [r"C:\PROGRA~1\GPUTuner2\gputuner.exe service stop"]);
}

#[test]
fn a_path_that_needs_quotes_gives_the_command_for_each_terminal() {
    let exe = Path::new(r"C:\Program Files\GPUTuner2\gputuner.exe");
    assert_eq!(
        command_lines(exe, "uninstall"),
        [
            r"PowerShell:      & 'C:\Program Files\GPUTuner2\gputuner.exe' service uninstall",
            r#"Command Prompt:  "C:\Program Files\GPUTuner2\gputuner.exe" service uninstall"#,
        ]
    );
    // Characters a terminal would act on are never left bare, and a quote
    // inside PowerShell's quotes is doubled.
    for path in
        [r"C:\Users\O'Brien\gputuner.exe", r"C:\a&b\gputuner.exe", r"C:\$x\(1)\gputuner.exe"]
    {
        let lines = command_lines(Path::new(path), "start");
        assert_eq!(lines.len(), 2, "{path}");
        assert!(lines[1].contains(&format!("\"{path}\" service start")), "{lines:?}");
    }
    let lines = command_lines(Path::new(r"C:\Users\O'Brien\gputuner.exe"), "start");
    assert!(lines[0].contains(r"& 'C:\Users\O''Brien\gputuner.exe' service start"), "{lines:?}");
}

/// A folder's security as install creates it, plus `extra` entries.
fn folder_with(owner: &str, extra: &[(u8, u32, &str)]) -> Security {
    use gt_platform::secure_dir::AccessEntry;
    let entry = |ace_type: u8, mask: u32, sid: &str| AccessEntry {
        ace_type,
        flags: 0x03,
        mask,
        sid: sid.to_owned(),
    };
    let mut dacl = vec![
        entry(ACCESS_ALLOWED_ACE_TYPE, 0x001f_01ff, LOCAL_SYSTEM_SID),
        entry(ACCESS_ALLOWED_ACE_TYPE, 0x001f_01ff, ADMINISTRATORS_GROUP_SID),
        entry(ACCESS_ALLOWED_ACE_TYPE, 0x0012_0080, USERS_GROUP_SID),
    ];
    dacl.extend(extra.iter().map(|(ace_type, mask, sid)| entry(*ace_type, *mask, sid)));
    Security { owner_sid: owner.to_owned(), dacl: Some(dacl) }
}

#[test]
fn the_explorer_sentence_is_said_only_for_the_callers_own_write_entry() {
    const ME: &str = "S-1-5-21-1-2-3-1001";
    const OTHER: &str = "S-1-5-21-1-2-3-1002";
    const FULL: u32 = 0x001f_01ff;
    let trust = Trust::machine();
    let remedy = "'gputuner service stage' from an administrator terminal puts it right";
    let cause = |security: &Security, caller: Option<&str>| {
        explorer_cause(security, &trust, caller, remedy)
    };
    let explorer = folder_with(ADMINISTRATORS_GROUP_SID, &[(ACCESS_ALLOWED_ACE_TYPE, FULL, ME)]);
    let said = cause(&explorer, Some(ME)).unwrap();
    assert_eq!(
        said,
        format!(
            "That entry is for your own account ({ME}): File Explorer adds one when an \
             administrator opens the folder and chooses Continue, and {remedy}."
        )
    );
    // A deny entry beside it changes nothing.
    let with_deny = folder_with(
        ADMINISTRATORS_GROUP_SID,
        &[(ACCESS_DENIED_ACE_TYPE, FULL, OTHER), (ACCESS_ALLOWED_ACE_TYPE, 0x0002, ME)],
    );
    assert!(cause(&with_deny, Some(ME)).is_some());

    // Every other cause: none is guessed at.
    for (security, caller) in [
        // Another account's entry, or the caller's beside another's.
        (folder_with(ADMINISTRATORS_GROUP_SID, &[(ACCESS_ALLOWED_ACE_TYPE, FULL, OTHER)]), ME),
        (
            folder_with(
                ADMINISTRATORS_GROUP_SID,
                &[
                    (ACCESS_ALLOWED_ACE_TYPE, FULL, ME),
                    (ACCESS_ALLOWED_ACE_TYPE, 0x0002, USERS_GROUP_SID),
                ],
            ),
            ME,
        ),
        // The caller may only read: that is not what fails.
        (folder_with(ADMINISTRATORS_GROUP_SID, &[(ACCESS_ALLOWED_ACE_TYPE, 0x0012_00a9, ME)]), ME),
        // The owner is the caller: that is a folder the caller made.
        (folder_with(ME, &[(ACCESS_ALLOWED_ACE_TYPE, FULL, ME)]), ME),
        // An entry of a kind the check does not understand.
        (
            folder_with(ADMINISTRATORS_GROUP_SID, &[(ACCESS_ALLOWED_ACE_TYPE, FULL, ME), (9, 0, "")]),
            ME,
        ),
        // No access list at all.
        (Security { owner_sid: ADMINISTRATORS_GROUP_SID.to_owned(), dacl: None }, ME),
        // Nothing fails.
        (folder_with(ADMINISTRATORS_GROUP_SID, &[]), ME),
    ] {
        assert_eq!(cause(&security, Some(caller)), None, "{security:?}");
    }
    // The caller's account not known.
    assert_eq!(cause(&explorer, None), None);
    assert_eq!(cause(&explorer, Some("")), None);
}
