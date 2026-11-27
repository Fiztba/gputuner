//! The real hooks against a private pipe this test serves itself (never
//! the service's own name): what a look at a pipe name finds, a whole
//! session, and the limit on an answer.

use std::io::Read;
use std::time::Instant;

use gt_ipc::{Request, Response};
use gt_platform::pipe_peer::is_trusted_pipe_owner;

use super::*;
use crate::pipe::tests::{private_pipe, private_pipe_name};

fn hooks_for(name: &str, answer_limit: Duration) -> RealHooks {
    RealHooks { pipe_name: name.to_owned(), answer_limit, print: true }
}

fn connect(hooks: &RealHooks) -> Box<dyn Session> {
    match hooks.connect() {
        Ok(session) => session,
        Err(error) => panic!("{error:?}"),
    }
}

#[test]
fn the_hooks_for_this_machine_use_the_services_pipe_and_five_seconds() {
    let hooks = RealHooks::machine();
    assert_eq!(hooks.pipe_name, r"\\.\pipe\GPUTuner2.Service");
    assert_eq!(hooks.pipe_name, gt_platform::PIPE_NAME);
    assert_eq!(hooks.answer_limit, Duration::from_secs(5));
    assert_eq!(limit_text(hooks.answer_limit), "5 s");
    assert_eq!(limit_text(Duration::from_millis(250)), "250 ms");
    // About now: after this was written, and before the year 2100.
    assert!((1_780_000_000_000..4_102_444_800_000).contains(&hooks.unix_ms()));
}

#[test]
fn a_pipe_name_nothing_serves_is_free_and_cannot_be_connected_to() {
    let hooks = hooks_for(&private_pipe_name("free"), ANSWER_LIMIT);
    assert_eq!(hooks.pipe(), PipeState::Free);
    assert!(matches!(hooks.connect(), Err(ConnectError::NoPipe)));
}

#[test]
fn a_served_pipe_is_reported_with_owner_and_server_and_nothing_is_written_to_it() {
    let name = private_pipe_name("served");
    let mut server = private_pipe(&name);
    let hooks = hooks_for(&name, ANSWER_LIMIT);
    let PipeState::Served(peer) = hooks.pipe() else {
        panic!("the pipe is served by this test");
    };
    assert_eq!(peer.server_pid, Some(std::process::id()));
    let me = token::current_process_token_facts().unwrap().user_sid;
    assert!(is_trusted_pipe_owner(&peer.owner_sid, &me), "{}", peer.owner_sid);
    // The look connected and left again. Not a byte arrived: the server
    // reads the end of the stream.
    let mut byte = [0u8; 1];
    assert!(matches!(server.read(&mut byte), Ok(0)));
    // The server's process can be opened and names its program.
    let process = hooks.open_process(std::process::id()).unwrap();
    assert!(!process.wait_exit(Duration::ZERO));
    let image = process.image_path().unwrap();
    assert!(dirs::same_file(&image, &std::env::current_exe().unwrap()).unwrap(), "{image:?}");
    assert!(hooks.open_process(0xffff_fff3).is_err(), "no such process");
}

#[test]
fn a_session_reads_the_peer_first_then_says_hello_and_asks_for_discovery() {
    let name = private_pipe_name("session");
    let mut server = private_pipe(&name);
    let hooks = hooks_for(&name, ANSWER_LIMIT);
    let mut session = connect(&hooks);
    // Before anything is written: who serves the pipe.
    let peer = session.peer().unwrap();
    assert_eq!(peer.server_pid, Some(std::process::id()));

    let serving = std::thread::spawn(move || {
        let mut requests: Vec<Request> = Vec::new();
        let answers: [fn(u64) -> Response; 4] = [
            |id| {
                let result = json!({
                    "protocol_version": 1,
                    "service_version": "1.2.3",
                    "build": "debug\u{1b}[31m",
                });
                Response::ok(id, result)
            },
            |id| Response::error(id, ErrorCode::Starting, "still finding the hardware"),
            |id| {
                let gpu = json!({
                    "identity": { "id": "pci-10de-2860-0100", "name": "Example GPU" },
                    "backend": "nvidia",
                });
                Response::ok(id, json!({ "gpus": [gpu, {}] }))
            },
            |id| Response::error(id, ErrorCode::Internal, "broken\u{7}"),
        ];
        for answer in answers {
            let request: Request = gt_ipc::read_message(&mut server).unwrap();
            gt_ipc::write_message(&mut server, &answer(request.id)).unwrap();
            requests.push(request);
        }
        requests
    });

    let hello = session.hello().unwrap();
    assert_eq!(
        hello,
        HelloInfo {
            protocol_version: Some(1),
            service_version: Some("1.2.3".to_owned()),
            // What the service sends is made safe to print.
            build: Some("debug?[31m".to_owned()),
        }
    );
    assert_eq!(session.discovery(), Ok(None), "`starting` means: not finished yet");
    assert_eq!(
        session.discovery(),
        Ok(Some(vec![
            "Example GPU (pci-10de-2860-0100, nvidia backend)".to_owned(),
            "a GPU that reports no name (unknown, unknown backend)".to_owned(),
        ]))
    );
    assert_eq!(
        session.discovery(),
        Err("the service refused 'get_system': broken?".to_owned()),
        "any other refusal ends the wait"
    );

    let requests = serving.join().unwrap();
    let methods: Vec<&str> = requests.iter().map(|request| request.method.as_str()).collect();
    assert_eq!(methods, ["hello", "get_system", "get_system", "get_system"]);
    let ids: Vec<u64> = requests.iter().map(|request| request.id).collect();
    assert_eq!(ids, [1, 2, 3, 4]);
    assert_eq!(requests[0].params["protocol_version"], json!(gt_ipc::PROTOCOL_VERSION));
}

#[test]
fn a_service_that_does_not_answer_is_given_up_on_at_the_limit() {
    let name = private_pipe_name("silent");
    let mut server = private_pipe(&name);
    let hooks = hooks_for(&name, Duration::from_millis(200));
    let mut session = connect(&hooks);
    let started = Instant::now();
    assert_eq!(session.hello(), Err("no answer to 'hello' within 200 ms".to_owned()));
    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(200) && waited < ANSWER_LIMIT, "{waited:?}");
    // The request did arrive; the server just said nothing.
    let request: Request = gt_ipc::read_message(&mut server).unwrap();
    assert_eq!(request.method, "hello");
    // Closing the server's end lets the helper thread that still waits go.
    drop(server);
}

#[test]
fn a_service_that_closes_the_connection_is_reported_as_lost() {
    let name = private_pipe_name("closed");
    let mut server = private_pipe(&name);
    let hooks = hooks_for(&name, ANSWER_LIMIT);
    let mut session = connect(&hooks);
    let serving = std::thread::spawn(move || {
        let _request: Request = gt_ipc::read_message(&mut server).unwrap();
        // Dropped without an answer.
    });
    let started = Instant::now();
    let lost = session.discovery().unwrap_err();
    serving.join().unwrap();
    assert!(started.elapsed() < ANSWER_LIMIT, "noticed at once, not at the limit");
    assert!(!lost.contains("no answer"), "{lost}");
}

#[test]
fn a_gpu_is_listed_with_its_name_id_and_backend() {
    let gpu = json!({
        "identity": { "id": "pci-10de-2860-0100", "name": "NVIDIA GeForce RTX 4070 Laptop GPU" },
        "backend": "nvidia",
    });
    assert_eq!(
        gpu_line(&gpu),
        "NVIDIA GeForce RTX 4070 Laptop GPU (pci-10de-2860-0100, nvidia backend)"
    );
    // A name is not always reported; nothing is made up in its place.
    let unnamed =
        json!({ "identity": { "id": "pci-8086-a7a0-0004", "name": null }, "backend": "generic" });
    assert_eq!(
        gpu_line(&unnamed),
        "a GPU that reports no name (pci-8086-a7a0-0004, generic backend)"
    );
    assert_eq!(gpu_line(&json!({})), "a GPU that reports no name (unknown, unknown backend)");
    // A name a driver reports is printed like any text from outside.
    let odd = json!({ "identity": { "id": "x", "name": "GPU\u{1b}]0;title\u{7}" }, "backend": "generic" });
    assert_eq!(gpu_line(&odd), "GPU?]0;title? (x, generic backend)");
}

/// The `result` of one of the protocol's example messages in `schemas/`.
fn schema_result(text: &str) -> Value {
    let message: Value = serde_json::from_str(text).unwrap();
    message["result"].clone()
}

#[test]
fn the_answers_are_read_as_the_protocols_examples_have_them() {
    let hello = schema_result(include_str!("../../../../../schemas/hello.response.json"));
    assert_eq!(
        hello_info(&hello),
        HelloInfo {
            protocol_version: Some(u64::from(gt_ipc::PROTOCOL_VERSION)),
            service_version: Some("0.1.0".to_owned()),
            build: None,
        }
    );
    let system = schema_result(include_str!("../../../../../schemas/get_system.response.json"));
    let lines = gpu_lines(&system);
    assert_eq!(lines.len(), system["gpus"].as_array().unwrap().len());
    assert_eq!(lines[0], "NVIDIA GeForce RTX 4070 Laptop GPU (pci-10de-2860-0100, nvidia backend)");
    assert!(lines.iter().all(|line| !line.contains("unknown")), "{lines:?}");
    assert!(gpu_lines(&json!({ "gpus": [] })).is_empty());
    assert!(gpu_lines(&json!({})).is_empty());
}
