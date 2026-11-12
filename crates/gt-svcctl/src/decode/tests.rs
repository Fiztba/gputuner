//! Tests of the buffer decoding, on buffers built by hand the way Windows
//! lays them out: the structure first, its strings behind it, and pointers
//! from the one into the other. The buffers are `Vec<u64>`, so they are
//! 8-byte aligned like the ones the real queries use.

use std::mem::{offset_of, size_of};

use windows::Win32::System::Services::{
    QUERY_SERVICE_CONFIGW, SC_ACTION, SERVICE_DESCRIPTIONW, SERVICE_FAILURE_ACTIONSW,
    SERVICE_STATUS_PROCESS, SERVICE_TRIGGER_INFO,
};

use super::*;
use crate::model::{FailureAction, StartType, State};

/// A buffer under construction.
struct Builder {
    words: Vec<u64>,
    /// Where the next string or array goes.
    next: usize,
}

impl Builder {
    /// A zeroed buffer of `bytes` bytes whose first `header` bytes are kept
    /// for the structure.
    fn new(bytes: usize, header: usize) -> Self {
        assert_eq!(bytes % 8, 0);
        Self { words: vec![0u64; bytes / 8], next: header }
    }

    fn put(&mut self, offset: usize, bytes: &[u8]) {
        for (index, byte) in bytes.iter().enumerate() {
            let at = offset + index;
            let mut word = self.words[at / 8].to_ne_bytes();
            word[at % 8] = *byte;
            self.words[at / 8] = u64::from_ne_bytes(word);
        }
    }

    fn put_u32(&mut self, offset: usize, value: u32) {
        self.put(offset, &value.to_ne_bytes());
    }

    /// Stores, in the pointer field at `field`, the address of the buffer's
    /// byte `target`.
    fn point(&mut self, field: usize, target: usize) {
        let address = self.words.as_ptr() as usize + target;
        self.put(field, &address.to_ne_bytes());
    }

    /// Stores a raw address in the pointer field at `field`.
    fn point_at_address(&mut self, field: usize, address: usize) {
        self.put(field, &address.to_ne_bytes());
    }

    /// Appends UTF-16 units and returns where they start.
    fn append_units(&mut self, units: &[u16]) -> usize {
        let start = self.next;
        for unit in units {
            self.put(self.next, &unit.to_ne_bytes());
            self.next += 2;
        }
        start
    }

    /// Appends `text` with its NUL, points the field at it.
    fn string(&mut self, field: usize, text: &str) {
        let mut units: Vec<u16> = text.encode_utf16().collect();
        units.push(0);
        let start = self.append_units(&units);
        self.point(field, start);
    }

    /// Appends a double-NUL-terminated list, points the field at it.
    fn string_list(&mut self, field: usize, items: &[&str]) {
        let mut units: Vec<u16> = Vec::new();
        for item in items {
            units.extend(item.encode_utf16());
            units.push(0);
        }
        units.push(0);
        let start = self.append_units(&units);
        self.point(field, start);
    }
}

const CONFIG_HEADER: usize = size_of::<QUERY_SERVICE_CONFIGW>();

/// A configuration buffer like the one of an installed service.
fn config_buffer() -> Builder {
    let mut b = Builder::new(1024, CONFIG_HEADER);
    b.put_u32(offset_of!(QUERY_SERVICE_CONFIGW, dwServiceType), 0x10);
    b.put_u32(offset_of!(QUERY_SERVICE_CONFIGW, dwStartType), 2);
    b.put_u32(offset_of!(QUERY_SERVICE_CONFIGW, dwErrorControl), 1);
    b.string(
        offset_of!(QUERY_SERVICE_CONFIGW, lpBinaryPathName),
        r#""C:\Program Files\Example\example-service.exe""#,
    );
    b.string(offset_of!(QUERY_SERVICE_CONFIGW, lpLoadOrderGroup), "");
    b.string_list(offset_of!(QUERY_SERVICE_CONFIGW, lpDependencies), &[]);
    b.string(offset_of!(QUERY_SERVICE_CONFIGW, lpServiceStartName), "LocalSystem");
    b.string(offset_of!(QUERY_SERVICE_CONFIGW, lpDisplayName), "Example Service");
    b
}

#[test]
fn the_buffers_are_eight_byte_aligned() {
    let b = config_buffer();
    assert_eq!(b.words.as_ptr() as usize % 8, 0);
    assert_eq!(std::mem::align_of::<QUERY_SERVICE_CONFIGW>(), std::mem::align_of::<usize>());
}

#[test]
fn a_configuration_is_decoded_with_its_strings() {
    let b = config_buffer();
    let config = decode_config(&b.words).expect("well formed");
    assert_eq!(
        config,
        Config {
            service_type: 0x10,
            own_process: true,
            start_type: StartType::Automatic,
            error_control: 1,
            binary_path: r#""C:\Program Files\Example\example-service.exe""#.into(),
            load_order_group: String::new(),
            dependencies: Vec::new(),
            account: "LocalSystem".into(),
            display_name: "Example Service".into(),
        }
    );
}

#[test]
fn the_path_is_kept_exactly_as_stored() {
    let mut b = config_buffer();
    let stored = r"C:\Program Files\Example\example-service.exe --console  ";
    b.string(offset_of!(QUERY_SERVICE_CONFIGW, lpBinaryPathName), stored);
    assert_eq!(decode_config(&b.words).expect("well formed").binary_path, stored);
}

#[test]
fn dependencies_group_type_and_start_are_decoded() {
    let mut b = config_buffer();
    b.put_u32(offset_of!(QUERY_SERVICE_CONFIGW, dwServiceType), 0x20);
    b.put_u32(offset_of!(QUERY_SERVICE_CONFIGW, dwStartType), 4);
    b.put_u32(offset_of!(QUERY_SERVICE_CONFIGW, dwErrorControl), 0);
    b.string(offset_of!(QUERY_SERVICE_CONFIGW, lpLoadOrderGroup), "Video");
    b.string_list(
        offset_of!(QUERY_SERVICE_CONFIGW, lpDependencies),
        &["Tcpip", "+NetworkProvider", "RpcSs"],
    );
    b.string(offset_of!(QUERY_SERVICE_CONFIGW, lpServiceStartName), r"NT AUTHORITY\LocalService");
    let config = decode_config(&b.words).expect("well formed");
    assert_eq!(config.service_type, 0x20);
    assert!(!config.own_process);
    assert_eq!(config.start_type, StartType::Disabled);
    assert_eq!(config.error_control, 0);
    assert_eq!(config.load_order_group, "Video");
    assert_eq!(config.dependencies, ["Tcpip", "+NetworkProvider", "RpcSs"]);
    assert_eq!(config.account, r"NT AUTHORITY\LocalService");
}

#[test]
fn null_pointers_read_as_empty() {
    let mut b = Builder::new(256, CONFIG_HEADER);
    b.put_u32(offset_of!(QUERY_SERVICE_CONFIGW, dwServiceType), 0x1);
    let config = decode_config(&b.words).expect("well formed");
    assert_eq!(config.binary_path, "");
    assert_eq!(config.account, "");
    assert_eq!(config.display_name, "");
    assert_eq!(config.load_order_group, "");
    assert!(config.dependencies.is_empty());
    assert_eq!(config.start_type, StartType::Boot);
}

#[test]
fn text_outside_the_basic_plane_survives() {
    let mut b = config_buffer();
    b.string(offset_of!(QUERY_SERVICE_CONFIGW, lpDisplayName), "Dienst \u{1F600} für Ärger");
    let config = decode_config(&b.words).expect("well formed");
    assert_eq!(config.display_name, "Dienst \u{1F600} für Ärger");
}

#[test]
fn a_string_may_start_at_an_odd_looking_but_valid_offset() {
    // Windows packs the strings back to back: they are 2-byte aligned, not
    // 8-byte aligned.
    let mut b = config_buffer();
    b.next += 6;
    b.string(offset_of!(QUERY_SERVICE_CONFIGW, lpDisplayName), "Packed");
    assert_eq!(decode_config(&b.words).expect("well formed").display_name, "Packed");
}

#[test]
fn a_buffer_shorter_than_the_structure_is_refused() {
    let words = vec![0u64; CONFIG_HEADER / 8 - 1];
    assert_eq!(decode_config(&words), Err(Malformed));
    assert_eq!(decode_config(&[]), Err(Malformed));
}

#[test]
fn a_pointer_outside_the_buffer_is_refused_not_followed() {
    let field = offset_of!(QUERY_SERVICE_CONFIGW, lpBinaryPathName);

    // Just past the end.
    let mut past = config_buffer();
    let end = past.words.len() * 8;
    past.point(field, end);
    assert_eq!(decode_config(&past.words), Err(Malformed));

    // Before the start.
    let mut before = config_buffer();
    let base = before.words.as_ptr() as usize;
    before.point_at_address(field, base - 2);
    assert_eq!(decode_config(&before.words), Err(Malformed));

    // Somewhere else entirely: a valid string, but not in this buffer.
    let elsewhere: Vec<u16> = "elsewhere\0".encode_utf16().collect();
    let mut foreign = config_buffer();
    foreign.point_at_address(field, elsewhere.as_ptr() as usize);
    assert_eq!(decode_config(&foreign.words), Err(Malformed));
}

#[test]
fn a_string_without_an_end_is_refused() {
    let mut b = Builder::new(CONFIG_HEADER + 16, CONFIG_HEADER);
    // Eight non-zero units fill the buffer to its last byte.
    let start = b.append_units(&[0x41; 8]);
    b.point(offset_of!(QUERY_SERVICE_CONFIGW, lpDisplayName), start);
    assert_eq!(decode_config(&b.words), Err(Malformed));

    // The same for a list that never reaches its empty string.
    let mut list = Builder::new(CONFIG_HEADER + 16, CONFIG_HEADER);
    let start = list.append_units(&[0x41, 0x42, 0, 0x43, 0x44, 0, 0x45, 0x46]);
    list.point(offset_of!(QUERY_SERVICE_CONFIGW, lpDependencies), start);
    assert_eq!(decode_config(&list.words), Err(Malformed));
}

/// A status as `QueryServiceStatusEx` writes it.
fn status_bytes(state: u32, process_id: u32) -> [u8; STATUS_BYTES] {
    let mut bytes = [0u8; STATUS_BYTES];
    let mut put = |offset: usize, value: u32| {
        bytes[offset..offset + 4].copy_from_slice(&value.to_ne_bytes());
    };
    put(offset_of!(SERVICE_STATUS_PROCESS, dwServiceType), 0x10);
    put(offset_of!(SERVICE_STATUS_PROCESS, dwCurrentState), state);
    put(offset_of!(SERVICE_STATUS_PROCESS, dwControlsAccepted), 5);
    put(offset_of!(SERVICE_STATUS_PROCESS, dwWin32ExitCode), 1066);
    put(offset_of!(SERVICE_STATUS_PROCESS, dwServiceSpecificExitCode), 2);
    put(offset_of!(SERVICE_STATUS_PROCESS, dwCheckPoint), 7);
    put(offset_of!(SERVICE_STATUS_PROCESS, dwWaitHint), 30_000);
    put(offset_of!(SERVICE_STATUS_PROCESS, dwProcessId), process_id);
    bytes
}

#[test]
fn a_status_is_thirty_six_bytes() {
    assert_eq!(STATUS_BYTES, 36);
}

#[test]
fn a_status_is_decoded_field_by_field() {
    let status = decode_status(&status_bytes(4, 4321));
    assert_eq!(status.state, State::Running);
    assert_eq!(status.process_id, Some(4321));
    assert_eq!(status.pending_process_id, None);
    assert_eq!(status.win32_exit_code, 1066);
    assert_eq!(status.service_exit_code, 2);
    assert_eq!(status.checkpoint, 7);
    assert_eq!(status.wait_hint_ms, 30_000);
}

#[test]
fn the_process_id_is_taken_only_when_the_state_makes_it_valid() {
    // Running, continue pending, pause pending, paused.
    for state in [4, 5, 6, 7] {
        let status = decode_status(&status_bytes(state, 99));
        assert_eq!(status.process_id, Some(99), "state {state}");
        assert_eq!(status.pending_process_id, None, "state {state}");
    }
    // Start pending and stop pending: reported, but not to be acted on.
    for state in [2, 3] {
        let status = decode_status(&status_bytes(state, 99));
        assert_eq!(status.process_id, None, "state {state}");
        assert_eq!(status.pending_process_id, Some(99), "state {state}");
    }
    // Stopped: never valid, whatever number is left there.
    let stopped = decode_status(&status_bytes(1, 99));
    assert_eq!(stopped.process_id, None);
    assert_eq!(stopped.pending_process_id, None);
    // Zero is no process id; it stays missing rather than becoming Some(0).
    assert_eq!(decode_status(&status_bytes(4, 0)).process_id, None);
    assert_eq!(decode_status(&status_bytes(2, 0)).pending_process_id, None);
    // An unknown state promises nothing.
    assert_eq!(decode_status(&status_bytes(42, 99)).process_id, None);
}

const ACTIONS_HEADER: usize = size_of::<SERVICE_FAILURE_ACTIONSW>();

/// A failure-actions buffer with the given `(type, delay)` steps.
fn actions_buffer(period: u32, steps: &[(u32, u32)]) -> Builder {
    let mut b = Builder::new(512, ACTIONS_HEADER);
    b.put_u32(offset_of!(SERVICE_FAILURE_ACTIONSW, dwResetPeriod), period);
    b.put_u32(offset_of!(SERVICE_FAILURE_ACTIONSW, cActions), steps.len() as u32);
    if !steps.is_empty() {
        let start = b.next;
        for (index, (kind, delay)) in steps.iter().enumerate() {
            let at = start + index * size_of::<SC_ACTION>();
            b.put_u32(at + offset_of!(SC_ACTION, Type), *kind);
            b.put_u32(at + offset_of!(SC_ACTION, Delay), *delay);
        }
        b.next = start + steps.len() * size_of::<SC_ACTION>();
        b.point(offset_of!(SERVICE_FAILURE_ACTIONSW, lpsaActions), start);
    }
    b
}

#[test]
fn failure_actions_are_decoded_in_order() {
    let b = actions_buffer(86_400, &[(1, 5_000), (1, 30_000), (1, 300_000)]);
    let actions = decode_failure_actions(&b.words).expect("well formed");
    assert_eq!(actions.reset_period_s, 86_400);
    assert_eq!(
        actions.actions,
        [
            FailureAction::Restart { delay_ms: 5_000 },
            FailureAction::Restart { delay_ms: 30_000 },
            FailureAction::Restart { delay_ms: 300_000 },
        ]
    );
    assert_eq!(actions.command, None);
    assert_eq!(actions.reboot_message, None);
    // The flag is a separate query.
    assert_eq!(actions.on_error_stop, None);
}

#[test]
fn every_kind_of_failure_action_is_decoded() {
    let b = actions_buffer(60, &[(0, 0), (1, 1), (2, 2), (3, 3), (4, 4)]);
    let actions = decode_failure_actions(&b.words).expect("well formed");
    assert_eq!(
        actions.actions,
        [
            FailureAction::None,
            FailureAction::Restart { delay_ms: 1 },
            FailureAction::Reboot { delay_ms: 2 },
            FailureAction::RunCommand { delay_ms: 3 },
            FailureAction::Other { kind: 4, delay_ms: 4 },
        ]
    );
}

#[test]
fn a_failure_command_and_reboot_message_are_decoded() {
    let mut b = actions_buffer(0, &[(3, 1_000)]);
    b.string(offset_of!(SERVICE_FAILURE_ACTIONSW, lpCommand), r"C:\Temp\run.cmd /x");
    b.string(offset_of!(SERVICE_FAILURE_ACTIONSW, lpRebootMsg), "Going down");
    let actions = decode_failure_actions(&b.words).expect("well formed");
    assert_eq!(actions.command.as_deref(), Some(r"C:\Temp\run.cmd /x"));
    assert_eq!(actions.reboot_message.as_deref(), Some("Going down"));
}

#[test]
fn a_service_without_failure_actions_reads_as_an_empty_list() {
    let mut b = actions_buffer(0, &[]);
    // Empty strings are no command and no message.
    b.string(offset_of!(SERVICE_FAILURE_ACTIONSW, lpCommand), "");
    b.string(offset_of!(SERVICE_FAILURE_ACTIONSW, lpRebootMsg), "");
    let actions = decode_failure_actions(&b.words).expect("well formed");
    assert!(actions.actions.is_empty());
    assert_eq!(actions.command, None);
    assert_eq!(actions.reboot_message, None);
}

#[test]
fn malformed_failure_actions_are_refused() {
    // A count with no array.
    let mut no_array = actions_buffer(0, &[]);
    no_array.put_u32(offset_of!(SERVICE_FAILURE_ACTIONSW, cActions), 2);
    assert_eq!(decode_failure_actions(&no_array.words), Err(Malformed));

    // A count that runs past the end of the buffer.
    let mut too_many = actions_buffer(0, &[(1, 1)]);
    too_many.put_u32(offset_of!(SERVICE_FAILURE_ACTIONSW, cActions), u32::MAX);
    assert_eq!(decode_failure_actions(&too_many.words), Err(Malformed));

    // An array outside the buffer.
    let mut outside = actions_buffer(0, &[(1, 1)]);
    let end = outside.words.len() * 8;
    outside.point(offset_of!(SERVICE_FAILURE_ACTIONSW, lpsaActions), end);
    assert_eq!(decode_failure_actions(&outside.words), Err(Malformed));

    // Too short for the structure.
    assert_eq!(decode_failure_actions(&[0u64; 2]), Err(Malformed));
}

#[test]
fn a_description_is_decoded_or_missing() {
    let header = size_of::<SERVICE_DESCRIPTIONW>();
    let mut with = Builder::new(256, header);
    with.string(offset_of!(SERVICE_DESCRIPTIONW, lpDescription), "Reads GPU sensors.");
    assert_eq!(decode_description(&with.words), Ok(Some("Reads GPU sensors.".into())));

    let null = Builder::new(64, header);
    assert_eq!(decode_description(&null.words), Ok(None));

    let mut empty = Builder::new(64, header);
    empty.string(offset_of!(SERVICE_DESCRIPTIONW, lpDescription), "");
    assert_eq!(decode_description(&empty.words), Ok(None));

    assert_eq!(decode_description(&[]), Err(Malformed));
}

#[test]
fn the_flags_and_the_trigger_count_are_decoded() {
    assert_eq!(decode_delayed_start(&[0]), Ok(false));
    assert_eq!(decode_delayed_start(&[u64::from_ne_bytes([1, 0, 0, 0, 0, 0, 0, 0])]), Ok(true));
    assert_eq!(decode_failure_flag(&[0]), Ok(false));
    assert_eq!(decode_failure_flag(&[u64::from_ne_bytes([1, 0, 0, 0, 0, 0, 0, 0])]), Ok(true));
    assert_eq!(decode_delayed_start(&[]), Err(Malformed));
    assert_eq!(decode_failure_flag(&[]), Err(Malformed));

    let mut triggers = Builder::new(64, size_of::<SERVICE_TRIGGER_INFO>());
    triggers.put_u32(offset_of!(SERVICE_TRIGGER_INFO, cTriggers), 3);
    assert_eq!(decode_trigger_count(&triggers.words), Ok(3));
    assert_eq!(decode_trigger_count(&[0u64; 3]), Ok(0));
    assert_eq!(decode_trigger_count(&[]), Err(Malformed));
}
