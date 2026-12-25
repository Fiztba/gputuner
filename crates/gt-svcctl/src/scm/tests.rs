//! Tests of the real service control: the pure argument builders, and live
//! tests that only *query* Windows.
//!
//! No test here calls a method of `Scm` that changes anything
//! (`probe_changeable`, `create_or_rewrite`, `set_start_type`,
//! `set_failure_actions`, `start`, `request_stop`, `delete`), and none may
//! ever be added: tests must not create, change, start, stop or delete a
//! Windows service.

use std::path::Path;
use std::time::Duration;

use windows::Win32::System::Services::{SC_ACTION_NONE, SC_ACTION_RESTART};

use super::write::{failure_steps, quoted_program_wide, start_vector};
use super::{wide, Scm};
use crate::control::ServiceControl;
use crate::error::SvcError;
use crate::model::{
    is_own_process, quote_program_path, FailureAction, FailureActions, StartType, State,
};
use crate::wait::wait_for_state;

/// A service that exists and runs on every Windows machine.
const ALWAYS_THERE: &str = "EventLog";
/// A name no service has.
const NEVER_THERE: &str = "GtSvcctlTestNoSuchService7f3a9c";

#[test]
fn wide_strings_end_with_one_nul() {
    assert_eq!(wide("ab"), Some(vec![0x61, 0x62, 0]));
    assert_eq!(wide(""), Some(vec![0]));
    assert_eq!(wide("a\0b"), None);
}

#[test]
fn a_start_with_arguments_begins_with_the_services_name() {
    assert_eq!(start_vector("svc", &[]), Ok(Vec::new()));
    let vector = start_vector("svc", &["--one=1".to_owned()]);
    assert_eq!(vector, Ok(vec![wide("svc").unwrap(), wide("--one=1").unwrap()]));
    assert!(start_vector("svc", &["a\0b".to_owned()]).is_err());
}

#[test]
fn the_registered_path_is_the_quoted_path_in_wide_form() {
    let program = Path::new(r"C:\Program Files\Example\example-service.exe");
    let mut expected: Vec<u16> = quote_program_path(program).encode_utf16().collect();
    expected.push(0);
    assert_eq!(quoted_program_wide(program), Ok(expected));
}

#[test]
fn a_path_that_would_break_the_quoting_is_refused() {
    for bad in ["", "C:\\a\" --evil \"b.exe", "C:\\a\0b.exe"] {
        assert!(
            matches!(quoted_program_wide(Path::new(bad)), Err(SvcError::InvalidInput { .. })),
            "{bad:?}"
        );
    }
}

#[test]
fn restart_and_do_nothing_are_the_only_steps_written() {
    let wanted = FailureActions {
        reset_period_s: 86_400,
        actions: vec![
            FailureAction::Restart { delay_ms: 5_000 },
            FailureAction::Restart { delay_ms: 30_000 },
            FailureAction::None,
        ],
        command: None,
        reboot_message: None,
        on_error_stop: Some(true),
    };
    let steps = failure_steps(&wanted).expect("writable");
    assert_eq!(steps.len(), 3);
    assert_eq!((steps[0].Type, steps[0].Delay), (SC_ACTION_RESTART, 5_000));
    assert_eq!((steps[1].Type, steps[1].Delay), (SC_ACTION_RESTART, 30_000));
    assert_eq!((steps[2].Type, steps[2].Delay), (SC_ACTION_NONE, 0));
    assert_eq!(failure_steps(&FailureActions::none()).map(|steps| steps.len()), Ok(0));
}

#[test]
fn a_reboot_a_command_or_an_unknown_step_is_never_written() {
    let refused = [
        FailureAction::Reboot { delay_ms: 0 },
        FailureAction::RunCommand { delay_ms: 0 },
        FailureAction::Other { kind: 4, delay_ms: 0 },
    ];
    for action in refused {
        let request = FailureActions { actions: vec![action], ..FailureActions::none() };
        assert!(
            matches!(failure_steps(&request), Err(SvcError::InvalidInput { .. })),
            "{action:?}"
        );
    }
    let with_command =
        FailureActions { command: Some("x.cmd".into()), ..FailureActions::none() };
    assert!(matches!(failure_steps(&with_command), Err(SvcError::InvalidInput { .. })));
    let with_message =
        FailureActions { reboot_message: Some("bye".into()), ..FailureActions::none() };
    assert!(matches!(failure_steps(&with_message), Err(SvcError::InvalidInput { .. })));
}

#[test]
fn live_the_event_log_service_is_decoded_sensibly() {
    let (registration, status) = Scm::new(ALWAYS_THERE)
        .query()
        .expect("querying needs no rights")
        .expect("the event log service exists on every Windows machine");
    println!("{registration:#?}\n{status:#?}");

    // The status: it runs, so it has a process.
    assert_eq!(status.state, State::Running);
    assert!(status.process_id.is_some_and(|id| id != 0));
    assert_eq!(status.pending_process_id, None);
    assert_eq!(status.win32_exit_code, 0);

    // The registration: a Win32 service hosted by svchost that starts with
    // Windows, under a service account.
    assert_eq!(registration.start_type, StartType::Automatic);
    assert!(registration.binary_path.to_lowercase().contains("svchost"));
    assert!(registration.service_type & 0x30 != 0, "{:#x}", registration.service_type);
    assert_eq!(registration.own_process, is_own_process(registration.service_type));
    assert!(registration.error_control <= 3);
    assert!(!registration.account.is_empty());
    assert!(!registration.display_name.is_empty());
    assert!(registration.description.as_deref().is_none_or(|text| !text.is_empty()));
    assert!(registration.dependencies.iter().all(|name| !name.is_empty()));

    // The extended settings can be read without rights too.
    assert!(registration.delayed_start.is_some());
    assert!(registration.trigger_count.is_some());
    let actions = registration.failure_actions.expect("failure actions are readable");
    assert!(actions.on_error_stop.is_some());
    assert!(actions.command.as_deref().is_none_or(|text| !text.is_empty()));
}

#[test]
fn live_status_alone_agrees_with_the_full_query() {
    let control = Scm::new(ALWAYS_THERE);
    let alone = control.status().expect("querying needs no rights").expect("installed");
    let (_, full) = control.query().expect("querying needs no rights").expect("installed");
    assert_eq!(alone.state, full.state);
    assert_eq!(alone.process_id, full.process_id);
}

#[test]
fn live_the_service_name_is_not_case_sensitive() {
    let lower = Scm::new(ALWAYS_THERE.to_lowercase()).status().expect("querying needs no rights");
    assert!(lower.is_some());
}

#[test]
fn live_a_service_that_does_not_exist_is_none() {
    let control = Scm::new(NEVER_THERE);
    assert_eq!(control.query(), Ok(None));
    assert_eq!(control.status(), Ok(None));
}

#[test]
fn live_a_name_windows_cannot_take_is_refused_before_it_is_used() {
    assert!(matches!(Scm::new("").status(), Err(SvcError::InvalidInput { .. })));
    assert!(matches!(Scm::new("a\0b").query(), Err(SvcError::InvalidInput { .. })));
}

#[test]
fn live_waiting_for_a_running_service_returns_at_once() {
    // Only status queries: the real clock and the real control together.
    let control = Scm::new(ALWAYS_THERE);
    let poll = Duration::from_millis(100);
    let status = wait_for_state(&control, State::Running, Duration::from_secs(5), poll)
        .expect("the event log service is running");
    assert_eq!(status.state, State::Running);

    // And a service that is not there is reported as such, not waited for.
    let missing = Scm::new(NEVER_THERE);
    assert_eq!(
        wait_for_state(&missing, State::Running, Duration::from_secs(5), poll),
        Err(SvcError::NotInstalled)
    );
}
