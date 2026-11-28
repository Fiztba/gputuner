//! A swap of the engine in use with clients connected, over a real pipe on
//! a private name: every session from before the swap is told to leave
//! before the new engine is in the slot (the supervisor's order), and a
//! session told to leave handles no further request. So a client connected
//! before a swap gets answers from the engine it began with, or a closed
//! connection, never one from the new engine; a client connected after the
//! sessions were told to leave reads the new engine and is not dropped by
//! that swap. The engines run on fake backends; no hardware is touched.

use std::fs::File;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use gt_ipc::{Request, ServerMessage};
use serde_json::{json, Value};

use super::wire_tests::Server;
use crate::testing::{engine_with_gpus, fake_gpu, open_client, same_user_only, unique_gpu};

/// The id of the one GPU of the engine that answers `get_system` on
/// `pipe`, or `None` when the connection is closed.
fn gpu_seen(pipe: &mut File, id: u64) -> Option<String> {
    let request = Request::new(id, "get_system", json!({}));
    gt_ipc::write_frame(&mut *pipe, &serde_json::to_string(&request).ok()?).ok()?;
    loop {
        let text = gt_ipc::read_frame(&mut *pipe).ok()?;
        if let Ok(ServerMessage::Response(response)) = serde_json::from_str(&text) {
            let result: Value = response.outcome.ok()?;
            return result["gpus"][0]["identity"]["id"].as_str().map(str::to_owned);
        }
    }
}

/// The swap as the supervisor makes it: the sessions are told to leave,
/// then the new engine is put into the slot, and the old one stopped.
fn swap(server: &Server, gpu: &str) {
    swap_after(server, gpu, || {});
}

/// [`swap`], with `between` run after the sessions were told to leave and
/// before the new engine is in the slot.
fn swap_after(server: &Server, gpu: &str, between: impl FnOnce()) {
    server.ctx.sessions.disconnect_all();
    between();
    let (_, old) = server.ctx.slot.install(engine_with_gpus(vec![fake_gpu(gpu, false)]));
    if let Some(old) = old {
        assert!(old.shutdown_within(Duration::from_secs(5)));
    }
}

#[test]
fn a_client_from_before_a_swap_never_reads_the_new_engine_and_one_from_after_is_kept() {
    let (old_gpu, new_gpu) = (unique_gpu("swap-old"), unique_gpu("swap-new"));
    let server = Server::start(
        "swap-order",
        Some(engine_with_gpus(vec![fake_gpu(&old_gpu, false)])),
        same_user_only(),
    );
    let mut before = open_client(&server.name);
    assert_eq!(gpu_seen(&mut before, 1).as_deref(), Some(old_gpu.as_str()));
    swap(&server, &new_gpu);
    // The client from before: a closed connection, never the new engine.
    assert_eq!(gpu_seen(&mut before, 2), None, "dropped, not answered from the new engine");
    // A client from after the sessions were told to leave reads the new
    // engine, again and again: that swap does not drop it.
    let mut after = open_client(&server.name);
    for id in 1..=3 {
        assert_eq!(gpu_seen(&mut after, id).as_deref(), Some(new_gpu.as_str()));
        thread::sleep(Duration::from_millis(50));
    }
    drop((before, after));
    server.stop();
}

/// The moment the rule above does not cover by itself: a client that
/// connects after the sessions were told to leave and before the new
/// engine is in the slot was told nothing, and reads the old engine. Its
/// next request must not be answered from the new one.
#[test]
fn a_client_that_connects_in_the_middle_of_a_swap_reads_one_engine_only() {
    let (old_gpu, new_gpu) = (unique_gpu("swap-mid-old"), unique_gpu("swap-mid-new"));
    let server = Server::start(
        "swap-middle",
        Some(engine_with_gpus(vec![fake_gpu(&old_gpu, false)])),
        same_user_only(),
    );
    let mut between = None;
    swap_after(&server, &new_gpu, || {
        let mut pipe = open_client(&server.name);
        assert_eq!(gpu_seen(&mut pipe, 1).as_deref(), Some(old_gpu.as_str()));
        between = Some(pipe);
    });
    let mut between = between.unwrap();
    // Dropped, not answered from the new engine; and a new connection
    // reads the new engine.
    assert_eq!(gpu_seen(&mut between, 2), None);
    let mut after = open_client(&server.name);
    assert_eq!(gpu_seen(&mut after, 1).as_deref(), Some(new_gpu.as_str()));
    assert_eq!(gpu_seen(&mut after, 2).as_deref(), Some(new_gpu.as_str()));
    drop((between, after));
    server.stop();
}

#[test]
fn under_swaps_in_a_row_no_connection_ever_reads_an_engine_newer_than_its_first_answer() {
    let first = unique_gpu("swap-many-0");
    let server = Arc::new(Server::start(
        "swap-many",
        Some(engine_with_gpus(vec![fake_gpu(&first, false)])),
        same_user_only(),
    ));
    let done = Arc::new(AtomicBool::new(false));
    let swapper = {
        let (server, done) = (Arc::clone(&server), Arc::clone(&done));
        thread::spawn(move || {
            for round in 1..=25 {
                thread::sleep(Duration::from_millis(15));
                swap(&server, &unique_gpu(&format!("swap-many-{round}")));
            }
            done.store(true, Ordering::SeqCst);
        })
    };
    let (mut connections, mut answers) = (0, 0);
    while !done.load(Ordering::SeqCst) {
        // A connection reads one engine for as long as it lives.
        let mut pipe = open_client(&server.name);
        connections += 1;
        let Some(seen) = gpu_seen(&mut pipe, 1) else { continue };
        answers += 1;
        let mut id = 2;
        // Until it is dropped, or the swaps are over (after the last one a
        // connection lives on).
        while let Some(again) = gpu_seen(&mut pipe, id) {
            assert_eq!(again, seen, "an answer from another engine on the same connection");
            answers += 1;
            id += 1;
            if done.load(Ordering::SeqCst) {
                break;
            }
        }
    }
    swapper.join().unwrap();
    assert!(connections > 1 && answers > connections, "{connections} connections, {answers} answers");
    let server = Arc::try_unwrap(server).ok().expect("the only holder");
    server.stop();
}
