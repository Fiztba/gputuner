//! The unpack folder and its files: exactly the staging folder's access
//! list, a link standing at the folder's name, and the read-back.

use std::path::Path;

use gt_platform::secure_dir::Kind;
use gt_platform::token;
use gt_platform::{CLI_EXE_NAME, SERVICE_EXE_NAME};
use windows::core::{HSTRING, PWSTR};
use windows::Win32::Foundation::{LocalFree, ERROR_SUCCESS, HLOCAL};
use windows::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW,
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW, SDDL_REVISION_1,
    SE_FILE_OBJECT,
};
use windows::Win32::Security::{
    DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
};

use super::{
    cabinet, junction, names_in, payload_of, required_programs, FakeClock, FakeDialog, FakeMachine,
    Temp, VERSION,
};
use crate::payload::Payload;
use crate::steps::{run, Exit, Setup, INSTALL_LIMIT, POLL};
use crate::unpack::{create_unpack_dir, read_back, unpack_files, UNPACK_KIND};

/// A security descriptor (owner and DACL) as Windows writes it as text.
fn descriptor_text(descriptor: PSECURITY_DESCRIPTOR) -> String {
    let mut text = PWSTR::null();
    // SAFETY: `descriptor` is a valid descriptor; `text` receives a
    // LocalAlloc'd string, freed below.
    unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut text,
            None,
        )
    }
    .unwrap();
    // SAFETY: a NUL-terminated string from the call above.
    let result = unsafe { text.to_string() }.unwrap();
    // SAFETY: freed once, as the function documents.
    let _ = unsafe { LocalFree(Some(HLOCAL(text.0.cast()))) };
    result
}

/// The owner and DACL of the file or folder at `path`, as text.
fn security_text(path: &Path) -> String {
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the name outlives the call; only the descriptor is asked
    // for, and it is freed below.
    let status = unsafe {
        GetNamedSecurityInfoW(
            &HSTRING::from(path.as_os_str()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            None,
            None,
            None,
            None,
            &mut descriptor,
        )
    };
    assert_eq!(status, ERROR_SUCCESS, "{}", path.display());
    let text = descriptor_text(descriptor);
    // SAFETY: freed once, as GetNamedSecurityInfoW documents.
    let _ = unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    text
}

/// `sddl` as Windows writes it back (well-known SIDs abbreviated, rights
/// as Windows spells them), so that two texts can be compared.
fn canonical(sddl: &str) -> String {
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the string outlives the call; the descriptor is freed below.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &HSTRING::from(sddl),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
    }
    .unwrap();
    let text = descriptor_text(descriptor);
    // SAFETY: freed once.
    let _ = unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    text
}

#[test]
fn the_unpack_folder_and_its_files_carry_exactly_the_staging_folders_access_list() {
    let temp = Temp::new("acl");
    let parent = temp.dir("Program Files");
    let dir = parent.join("GPUTuner2-setup.0123456789abcdef");
    create_unpack_dir(&dir, &temp.trust).unwrap();
    let bytes = payload_of(&required_programs());
    let payload = Payload::parse(&bytes).unwrap();
    let mut written = Vec::new();
    unpack_files(&dir, &payload, &cabinet(), &temp.trust, &mut written).unwrap();
    assert_eq!(written.len(), 3);

    let me = token::current_process_token_facts().unwrap().user_sid;
    // The staging folder's list (gt-cli's STAGING_KIND is Kind::Data):
    // SYSTEM, Administrators and the trusted account in full, inherited by
    // what is inside; Users may read the folder's attributes and security.
    let folder = format!(
        "O:{me}D:P(A;OICI;FA;;;S-1-5-18)(A;OICI;FA;;;S-1-5-32-544)(A;OICI;FA;;;{me})\
         (A;;0x120080;;;S-1-5-32-545)"
    );
    let file = format!("O:{me}D:P(A;;FA;;;S-1-5-18)(A;;FA;;;S-1-5-32-544)(A;;FA;;;{me})");
    assert_eq!(UNPACK_KIND, Kind::Data);
    assert_eq!(canonical(&folder), canonical(&temp.trust.dir_sddl(Kind::Data)));
    assert_eq!(canonical(&file), canonical(&temp.trust.file_sddl(Kind::Data)));
    assert_eq!(security_text(&dir), canonical(&folder));
    for path in &written {
        assert_eq!(security_text(path), canonical(&file), "{}", path.display());
    }
}

/// Runs the steps with an Install answer on `machine`.
fn run_install(machine: &FakeMachine) -> (Exit, FakeDialog) {
    let payload = payload_of(&required_programs());
    let codec = cabinet();
    let clock = FakeClock::default();
    let setup = Setup {
        machine,
        clock: &clock,
        codec: &codec,
        trust: machine.trust.clone(),
        payload: Some(&payload[..]),
        version: VERSION,
        install_limit: INSTALL_LIMIT,
        poll: POLL,
        details: false,
    };
    let mut dialog = FakeDialog::answering(true);
    let exit = run(&setup, &mut dialog);
    (exit, dialog)
}

#[test]
fn a_junction_at_the_unpack_name_stops_the_setup_and_is_not_followed() {
    let temp = Temp::new("at-junction");
    let machine = FakeMachine::new(&temp);
    let target = temp.dir("elsewhere");
    junction(&machine.unpack_dir(), &target);
    let (exit, dialog) = run_install(&machine);
    assert_eq!(exit, Exit::Failed);
    let details = dialog.end().details.clone().unwrap();
    assert!(details.contains("is already there"), "{details}");
    // Nothing was written through it, and it is still there.
    assert!(names_in(&target).is_empty());
    assert!(std::fs::symlink_metadata(machine.unpack_dir()).is_ok());
    assert!(machine.at_start.borrow().is_none());
}

#[test]
fn a_symbolic_link_at_the_unpack_name_stops_the_setup_where_one_can_be_made() {
    let temp = Temp::new("at-symlink");
    let machine = FakeMachine::new(&temp);
    let target = temp.dir("elsewhere");
    if let Err(e) = std::os::windows::fs::symlink_dir(&target, machine.unpack_dir()) {
        // An ordinary user may make one only in developer mode.
        println!("no symbolic link could be made here ({e}); the case is not tested");
        return;
    }
    let (exit, dialog) = run_install(&machine);
    assert_eq!(exit, Exit::Failed);
    assert!(dialog.end().details.as_ref().unwrap().contains("is already there"));
    assert!(names_in(&target).is_empty());
    assert!(machine.at_start.borrow().is_none());
}

#[test]
fn the_read_back_catches_a_file_that_differs() {
    use std::io::{Seek, SeekFrom, Write};
    let temp = Temp::new("readback");
    temp.dir("Program Files");
    let dir = temp.dir("Program Files/GPUTuner2-setup.0123456789abcdef");
    let bytes = payload_of(&required_programs());
    let payload = Payload::parse(&bytes).unwrap();
    let mut written = Vec::new();
    unpack_files(&dir, &payload, &cabinet(), &temp.trust, &mut written).unwrap();
    let service = payload.file(SERVICE_EXE_NAME).unwrap();
    let path = dir.join(SERVICE_EXE_NAME);
    read_back(&path, service, &temp.trust).unwrap();
    // One byte changed, the length the same.
    let mut file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.seek(SeekFrom::Start(100)).unwrap();
    file.write_all(b"#").unwrap();
    drop(file);
    let refused = read_back(&path, service, &temp.trust).unwrap_err();
    assert!(refused.contains("does not hold what the payload holds"), "{refused}");
    // Another length.
    let cli = payload.file(CLI_EXE_NAME).unwrap();
    let path = dir.join(CLI_EXE_NAME);
    std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(10).unwrap();
    let refused = read_back(&path, cli, &temp.trust).unwrap_err();
    assert!(refused.contains("10 bytes long"), "{refused}");
}
