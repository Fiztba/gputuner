//! Tests of the value types, the path quoting and the request check.

use std::path::{Path, PathBuf};

use super::*;

fn desired() -> Desired {
    Desired {
        name: "ExampleService".into(),
        display_name: "Example Service".into(),
        description: "An example.".into(),
        program: PathBuf::from(r"C:\Program Files\Example\example-service.exe"),
    }
}

#[test]
fn the_program_path_is_always_quoted() {
    let spaced = Path::new(r"C:\Program Files\Example\example-service.exe");
    assert_eq!(
        quote_program_path(spaced),
        r#""C:\Program Files\Example\example-service.exe""#
    );
    // Quoted even when there is no space: one rule, no arguments ever.
    assert_eq!(quote_program_path(Path::new(r"C:\Tools\svc.exe")), r#""C:\Tools\svc.exe""#);
    let quoted = quote_program_path(Path::new(r"D:\a b\c d.exe"));
    assert!(quoted.starts_with('"') && quoted.ends_with('"'));
    assert_eq!(quoted.matches('"').count(), 2);
}

#[test]
fn states_and_start_types_round_trip() {
    for raw in 0..10 {
        assert_eq!(State::from_raw(raw).raw(), raw);
        assert_eq!(StartType::from_raw(raw).raw(), raw);
    }
    assert_eq!(State::from_raw(4), State::Running);
    assert_eq!(State::from_raw(1), State::Stopped);
    assert_eq!(State::from_raw(9), State::Other(9));
    assert_eq!(StartType::from_raw(2), StartType::Automatic);
    assert_eq!(StartType::from_raw(4), StartType::Disabled);
    assert_eq!(StartType::from_raw(7), StartType::Other(7));
}

#[test]
fn the_process_id_is_valid_only_in_four_states() {
    let valid = [State::Running, State::PausePending, State::Paused, State::ContinuePending];
    let not = [State::Stopped, State::StartPending, State::StopPending, State::Other(0)];
    assert!(valid.iter().all(|state| state.process_id_is_valid()));
    assert!(not.iter().all(|state| !state.process_id_is_valid()));
}

#[test]
fn own_process_ignores_only_the_interactive_flag() {
    assert!(is_own_process(0x10));
    assert!(is_own_process(0x110));
    assert!(!is_own_process(0x20));
    assert!(!is_own_process(0x30));
    assert!(!is_own_process(0x50));
    assert!(!is_own_process(0x1));
    assert!(!is_own_process(0));
}

#[test]
fn local_system_is_recognised_as_windows_stores_it() {
    assert!(is_local_system("LocalSystem"));
    assert!(is_local_system("localsystem"));
    assert!(is_local_system(r".\LocalSystem"));
    assert!(!is_local_system(r"NT AUTHORITY\LocalService"));
    assert!(!is_local_system(r".\someone"));
    assert!(!is_local_system(""));
}

#[test]
fn a_sound_request_passes_validation() {
    assert_eq!(desired().validate(), Ok(()));
    let no_description = Desired { description: String::new(), ..desired() };
    assert_eq!(no_description.validate(), Ok(()));
    assert_eq!(no_description.registration().description, None);
}

#[test]
fn requests_windows_would_misread_are_refused() {
    let bad = [
        Desired { name: String::new(), ..desired() },
        Desired { name: "a/b".into(), ..desired() },
        Desired { name: r"a\b".into(), ..desired() },
        Desired { name: "a\0b".into(), ..desired() },
        Desired { name: "n".repeat(257), ..desired() },
        Desired { display_name: String::new(), ..desired() },
        Desired { display_name: "d\0".into(), ..desired() },
        Desired { description: "x\0y".into(), ..desired() },
        Desired { program: PathBuf::from("example-service.exe"), ..desired() },
        Desired { program: PathBuf::from(r"Example\example-service.exe"), ..desired() },
        Desired { program: PathBuf::from("C:\\a\" --evil \"b.exe"), ..desired() },
    ];
    for request in bad {
        assert!(
            matches!(request.validate(), Err(SvcError::InvalidInput { .. })),
            "{request:?}"
        );
    }
}

#[test]
fn status_text_names_the_state_and_the_process() {
    let mut status = Status {
        state: State::Running,
        process_id: Some(812),
        pending_process_id: None,
        win32_exit_code: 0,
        service_exit_code: 0,
        checkpoint: 0,
        wait_hint_ms: 0,
    };
    assert_eq!(status.to_string(), "running, process id 812");
    status.state = State::Stopped;
    status.process_id = None;
    assert_eq!(status.to_string(), "stopped");
    status.state = State::StopPending;
    status.pending_process_id = Some(812);
    assert_eq!(status.to_string(), "stop pending, process id 812 as last reported");
}

#[test]
fn failure_actions_read_in_words() {
    assert_eq!(FailureAction::Restart { delay_ms: 5000 }.to_string(), "restart after 5 s");
    assert_eq!(FailureAction::Restart { delay_ms: 250 }.to_string(), "restart after 250 ms");
    assert_eq!(FailureAction::None.to_string(), "do nothing");
    assert_eq!(
        FailureAction::RunCommand { delay_ms: 0 }.to_string(),
        "run the failure command after 0 s"
    );
}
