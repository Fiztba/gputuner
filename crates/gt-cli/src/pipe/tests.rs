//! Tests of the pipe client: who may serve the pipe, the retry while the
//! service is starting, and a real exchange over a private pipe (never the
//! service's own name).

use std::cell::Cell;

use gt_platform::token::{ADMINISTRATORS_GROUP_SID, LOCAL_SYSTEM_SID};

use super::*;

const ME: &str = "S-1-5-21-1111111111-2222222222-3333333333-1001";
const OTHER: &str = "S-1-5-21-1111111111-2222222222-3333333333-1002";

fn refused(code: ErrorCode) -> ServiceFailure {
    ServiceFailure::Refused { code, message: "said so".to_owned() }
}

#[test]
fn a_pipe_owned_by_system_administrators_or_this_user_is_accepted() {
    for owner in [LOCAL_SYSTEM_SID, ADMINISTRATORS_GROUP_SID, ME] {
        let peer = PipePeer { owner_sid: owner.to_owned(), server_pid: Some(4321) };
        assert!(judge_peer(&peer, ME).is_ok(), "{owner}");
    }
}

#[test]
fn a_pipe_owned_by_anyone_else_is_refused_and_the_message_names_owner_and_process() {
    let peer = PipePeer { owner_sid: OTHER.to_owned(), server_pid: Some(4321) };
    let error = judge_peer(&peer, ME).unwrap_err();
    assert!(matches!(error, CliError::UntrustedPipe { .. }), "{error:?}");
    let text = error.to_string();
    for part in [OTHER, "process 4321", "Nothing was sent"] {
        assert!(text.contains(part), "{part:?} missing from: {text}");
    }
    // A server Windows would not name, and an account that is unknown.
    let unnamed = PipePeer { owner_sid: "S-1-5-19".to_owned(), server_pid: None };
    let text = judge_peer(&unnamed, "").unwrap_err().to_string();
    assert!(text.contains("S-1-5-19") && text.contains("an unknown process"), "{text}");
}

#[test]
fn starting_is_retried_every_quarter_second_until_the_service_answers() {
    let (calls, slept) = (Cell::new(0u32), Cell::new(Duration::ZERO));
    let result = retry_while_starting(
        || {
            calls.set(calls.get() + 1);
            if calls.get() < 4 {
                Err(refused(ErrorCode::Starting))
            } else {
                Ok(json!({ "ready": true }))
            }
        },
        |pause| {
            assert_eq!(pause, STARTING_RETRY);
            slept.set(slept.get() + pause);
        },
        Method::GetSystem,
    );
    assert_eq!(result.unwrap(), json!({ "ready": true }));
    assert_eq!(calls.get(), 4);
    assert_eq!(slept.get(), STARTING_RETRY * 3);
}

#[test]
fn starting_gives_up_after_thirty_seconds_with_a_plain_message() {
    let (calls, slept) = (Cell::new(0u32), Cell::new(Duration::ZERO));
    let error = retry_while_starting(
        || {
            calls.set(calls.get() + 1);
            Err(refused(ErrorCode::Starting))
        },
        |pause| slept.set(slept.get() + pause),
        Method::GetSystem,
    )
    .unwrap_err();
    assert!(matches!(error, CliError::ServiceStarting), "{error:?}");
    assert_eq!(slept.get(), STARTING_LIMIT);
    assert_eq!(calls.get(), 121, "one try at once, then one every 250 ms for 30 s");
    let text = error.to_string();
    assert!(text.contains("30 s") && text.contains("gputuner service status"), "{text}");
}

#[test]
fn busy_is_reported_plainly_and_not_retried() {
    let calls = Cell::new(0u32);
    let error = retry_while_starting(
        || {
            calls.set(calls.get() + 1);
            Err(refused(ErrorCode::Busy))
        },
        |_| panic!("busy must not wait"),
        Method::Hello,
    )
    .unwrap_err();
    assert!(matches!(error, CliError::ServiceBusy(_)), "{error:?}");
    assert_eq!(calls.get(), 1);
    // In the service's own words: it says which of its limits was met.
    assert_eq!(error.to_string(), "the GPUTuner service is busy: said so");
    // An answer without a sentence gets the usual one, and one with line
    // breaks in it is said on one line.
    let blank = ServiceFailure::Refused { code: ErrorCode::Busy, message: "  ".to_owned() };
    assert_eq!(
        failure_error(blank, Method::Hello).to_string(),
        "the GPUTuner service is busy: every client slot is taken; try again shortly"
    );
    let lines = ServiceFailure::Refused { code: ErrorCode::Busy, message: "one\ntwo".to_owned() };
    assert!(!failure_error(lines, Method::Hello).to_string().contains('\n'));
}

#[test]
fn other_refusals_and_pipe_failures_pass_through_unchanged() {
    let error = retry_while_starting(
        || Err(refused(ErrorCode::AccessDenied)),
        |_| panic!("must not wait"),
        Method::SetAdapterRating,
    )
    .unwrap_err();
    match error {
        CliError::Service { method, code, message } => {
            assert_eq!(method, "set_adapter_rating");
            assert_eq!(code, "access_denied");
            assert_eq!(message, "said so");
        }
        other => panic!("{other:?}"),
    }
    let error = retry_while_starting(
        || Err(ServiceFailure::Pipe(CliError::Pipe("broken".to_owned()))),
        |_| panic!("must not wait"),
        Method::Hello,
    )
    .unwrap_err();
    assert!(matches!(error, CliError::Pipe(ref text) if text == "broken"), "{error:?}");
}

#[test]
fn a_pipe_that_does_not_exist_is_reported_as_not_found() {
    // A name nothing serves; `Service::connect` turns this answer for
    // the real name into "the service is not running".
    let name = private_pipe_name("missing");
    for level in [Level::Identification, Level::Impersonation] {
        let error = open_named(&name, level).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
    }
}

/// A pipe name of this test run's own, never the service's.
pub(crate) fn private_pipe_name(what: &str) -> String {
    format!(
        r"\\.\pipe\gt-cli-test-{what}-{}-{}",
        std::process::id(),
        gt_platform::secure_dir::random_suffix()
    )
}

/// Creates the server end of a private pipe with this process's default
/// owner and DACL, as a `File`. One client can connect to it.
pub(crate) fn private_pipe(name: &str) -> File {
    use std::os::windows::io::FromRawHandle;

    use windows::core::HSTRING;
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::{
        CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };

    // SAFETY: the name is a NUL-terminated string that outlives the call;
    // no security attributes are passed.
    let server = unsafe {
        CreateNamedPipeW(
            &HSTRING::from(name),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            4096,
            4096,
            0,
            None,
        )
    };
    assert!(!server.is_invalid(), "{}", std::io::Error::last_os_error());
    // SAFETY: a valid handle this test owns; closed once, by the `File`.
    unsafe { File::from_raw_handle(server.0) }
}

#[test]
fn a_private_pipe_is_opened_judged_and_talked_to_at_both_levels() {
    let own_sid = gt_platform::token::current_process_token_facts().unwrap().user_sid;
    for level in [Level::Identification, Level::Impersonation] {
        let name = private_pipe_name("talk");
        let mut server = private_pipe(&name);

        // Connecting writes nothing; the peer is read on the bare handle.
        let pipe = open_named(&name, level).unwrap();
        let peer = peer_of(&pipe).unwrap();
        assert_eq!(peer.server_pid, Some(std::process::id()));
        judge_peer(&peer, &own_sid).unwrap();
        // A stranger's client would refuse this very pipe unless an
        // administrator made it.
        let elevated = peer.owner_sid == ADMINISTRATORS_GROUP_SID;
        assert_eq!(judge_peer(&peer, OTHER).is_ok(), elevated);

        // The service's side: `starting` to the first request, then an
        // event in between, then the answer.
        let serving = std::thread::spawn(move || {
            let first: Request = gt_ipc::read_message(&mut server).unwrap();
            let refusal = gt_ipc::Response::error(first.id, ErrorCode::Starting, "still starting");
            gt_ipc::write_message(&mut server, &refusal).unwrap();
            let second: Request = gt_ipc::read_message(&mut server).unwrap();
            let event = gt_ipc::Event::new(TELEMETRY_EVENT, json!({ "gpu": "x", "sample": {} }));
            gt_ipc::write_message(&mut server, &event).unwrap();
            let answer = gt_ipc::Response::ok(second.id, json!({ "gpus": [] }));
            gt_ipc::write_message(&mut server, &answer).unwrap();
            (first, second)
        });
        let mut service = Service { pipe, next_id: 1 };
        let result = service.call(Method::GetSystem, json!({})).unwrap();
        assert_eq!(result, json!({ "gpus": [] }));
        let (first, second) = serving.join().unwrap();
        assert_eq!((first.method.as_str(), second.method.as_str()), ("get_system", "get_system"));
        assert_eq!((first.id, second.id), (1, 2), "the retry is a new request");
    }
}

#[test]
fn call_once_returns_starting_at_once_and_does_not_wait() {
    let name = private_pipe_name("once");
    let mut server = private_pipe(&name);
    let pipe = open_named(&name, Level::Impersonation).unwrap();
    let serving = std::thread::spawn(move || {
        let first: Request = gt_ipc::read_message(&mut server).unwrap();
        let refusal = gt_ipc::Response::error(first.id, ErrorCode::Starting, "still starting");
        gt_ipc::write_message(&mut server, &refusal).unwrap();
        let second: Request = gt_ipc::read_message(&mut server).unwrap();
        let busy = gt_ipc::Response::error(second.id, ErrorCode::Busy, "every slot is taken");
        gt_ipc::write_message(&mut server, &busy).unwrap();
        let third: Request = gt_ipc::read_message(&mut server).unwrap();
        let answer = gt_ipc::Response::ok(third.id, json!({ "state": null }));
        gt_ipc::write_message(&mut server, &answer).unwrap();
        // The pipe closes here, as the service closes it once the adapter is back.
    });
    let mut service = Service { pipe, next_id: 1 };
    let params = json!({ "gpu": "g1" });
    match service.call_once(Method::GetOverride, params.clone()).unwrap_err() {
        CliError::Service { method, code, message } => {
            assert_eq!((method.as_str(), code.as_str()), ("get_override", "starting"));
            assert_eq!(message, "still starting");
        }
        other => panic!("{other:?}"),
    }
    let busy = service.call_once(Method::GetOverride, params.clone()).unwrap_err();
    assert!(matches!(&busy, CliError::ServiceBusy(why) if why == "every slot is taken"), "{busy:?}");
    assert_eq!(service.call_once(Method::GetOverride, params.clone()).unwrap(), json!({ "state": null }));
    serving.join().unwrap();
    // The server is gone: the request cannot be written, so it did not
    // reach the service.
    let lost = service.call_once(Method::GetOverride, params).unwrap_err();
    assert!(matches!(lost, CliError::Unsent(_)), "{lost:?}");
    assert!(lost.to_string().ends_with("The request did not reach it, so nothing was changed by it"));
}
