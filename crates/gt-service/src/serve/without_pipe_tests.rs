//! A run whose pipe name another process holds: it reports itself ready,
//! finds the hardware and watches what is applied all the same, serves
//! clients once the holder lets go, says that the name is held once and then
//! at most at its own pace, and stops in an orderly way while it waits. The
//! holder is the test's own pipe under a private name, never the real one;
//! the GPU is on the engine crate's fake backend, its power limit in memory.

use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use gt_engine::testing::FakeControls;
use gt_ipc::methods as m;
use serde_json::json;

use super::tests::{fast, Run};
use super::without_pipe::{owned_line, still_line};
use super::*;
use crate::pipe_server::wire_tests::{lone_pipe, Client};
use crate::pipe_server::Descriptor;
use crate::testing::{
    engine_without_gpus, open_client, raised_engine, temp_dir, test_pipe_name, unique_gpu,
    wait_for,
};

const CLEAN_STOP: Outcome = Outcome { requested: true, failure: None, abandon: false };

/// The installed service's way of running, on the pipe `name`.
fn service(
    name: &str,
    limits: Limits,
    timing: Timing,
    start_engine: impl Fn() -> std::io::Result<Engine> + Send + Sync + 'static,
) -> Service {
    Service {
        pipe_name: name.to_owned(),
        stop: Stop::new(),
        start_engine: Arc::new(start_engine),
        reload_settings: Box::new(|_| {}),
        identify: pipe_server::live_identify(),
        limits,
        timing,
        adapters: crate::testing::HandWatcher::new(Vec::new()),
        frames: crate::frames::Frames::new(crate::testing::HandFrames::new()),
        without_pipe: WithoutPipe::CarryOn,
        registration: None,
    }
}

/// The claim at start gives up on a held name after this.
fn short_claim() -> Limits {
    Limits { claim_wait: Duration::from_millis(300), ..Limits::default() }
}

fn lines(name: &str, part: &str) -> Vec<String> {
    log::capture::containing(name).into_iter().filter(|line| line.contains(part)).collect()
}

#[test]
fn a_held_pipe_name_keeps_nothing_off_and_clients_are_served_once_the_holder_lets_go() {
    let name = test_pipe_name("serve-nopipe-held");
    // Somebody created the name while the service was down.
    let holder = lone_pipe(&name, &Descriptor::for_pipe().unwrap());
    let (dir, gpu) = (temp_dir("serve-without-pipe"), unique_gpu("serve-without-pipe"));
    // A power ceiling of 200 W in force over a factory maximum of 175 W.
    let controls = FakeControls::laptop();
    controls.power_limit().set_range(Some(5_000), Some(150_000), Some(200_000));
    let started = Arc::new(AtomicBool::new(false));
    let start = {
        let (dir, gpu, controls, started) =
            (dir.clone(), gpu.clone(), controls.clone(), Arc::clone(&started));
        move || {
            started.store(true, Ordering::SeqCst);
            Ok(raised_engine(&dir, &gpu, &controls, (175_000, 200_000)))
        }
    };
    let timing = Timing {
        applied_check_every: Duration::from_millis(100),
        pipe_claim_every: Duration::from_millis(50),
        ..fast()
    };
    let run = Run::of(service(&name, short_claim(), timing, start));

    // Ready all the same, and the hardware is looked for.
    wait_for("the service to report itself ready", || run.ready.load(Ordering::SeqCst));
    wait_for("the engine to be started", || started.load(Ordering::SeqCst));
    let said = lines(&name, "the service runs on without it");
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("is still held by another process"), "{said:?}");
    assert!(said[0].contains(&format!("process {}", std::process::id())), "who holds it: {said:?}");
    assert!(said[0].contains("tries to claim the name again every 0.05 s"), "{said:?}");

    // The watch runs: the driver loads with the raised maximum and the power
    // limit reads 200 W; it is held down at the factory maximum, and again
    // when it is raised once more.
    controls.power_limit().set_current(200_000);
    wait_for("the hold", || controls.power_limit().current() == Some(175_000));
    let writes = controls.power_limit().writes().len();
    controls.power_limit().set_current(200_000);
    wait_for("the watch's hold", || {
        controls.power_limit().writes().len() > writes
            && controls.power_limit().current() == Some(175_000)
    });

    // The holder lets go: clients are served from then on.
    drop(holder);
    let mut client = Client { pipe: open_client(&name), next_id: 1 };
    client.ok::<m::Hello>(json!({ "protocol_version": gt_ipc::PROTOCOL_VERSION }));
    wait_for("discovery to finish", || client.call(m::GetSystem::NAME, json!({})).outcome.is_ok());
    assert_eq!(log::capture::containing(&owned_line(&name)).len(), 1);
    // Said once only: the start's line is the only one of its kind.
    assert_eq!(lines(&name, "the service runs on without it").len(), 1);

    drop(client);
    run.stop.request();
    assert_eq!(run.outcome_within(Duration::from_secs(10)), CLEAN_STOP);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_stop_while_the_service_waits_for_its_pipe_name_ends_the_run_cleanly() {
    let name = test_pipe_name("serve-nopipe-stop");
    let _holder = lone_pipe(&name, &Descriptor::for_pipe().unwrap());
    // It would try again only in ten seconds; the stop does not wait for it.
    let timing = Timing { pipe_claim_every: Duration::from_secs(10), ..fast() };
    let run = Run::of(service(&name, short_claim(), timing, || Ok(engine_without_gpus())));
    wait_for("the service to report itself ready", || run.ready.load(Ordering::SeqCst));
    thread::sleep(Duration::from_millis(200));
    let begun = Instant::now();
    run.stop.request();
    assert_eq!(run.outcome_within(Duration::from_secs(5)), CLEAN_STOP);
    assert!(begun.elapsed() < Duration::from_secs(2), "took {:?}", begun.elapsed());
    assert!(log::capture::containing(&owned_line(&name)).is_empty());
}

#[test]
fn the_name_still_held_is_said_again_at_most_once_in_its_interval() {
    assert_eq!(Timing::default().pipe_claim_every, Duration::from_secs(5));
    assert_eq!(Timing::default().pipe_held_note_every, Duration::from_secs(60));
    let every = Duration::from_millis(20);
    let watch = Duration::from_millis(1_200);

    // With the service's own interval, a minute: dozens of attempts, and not
    // one line more than the one at the start.
    let name = test_pipe_name("serve-nopipe-minute");
    let _holder = lone_pipe(&name, &Descriptor::for_pipe().unwrap());
    let timing = Timing { pipe_claim_every: every, ..fast() };
    assert_eq!(timing.pipe_held_note_every, Duration::from_secs(60));
    let run = Run::of(service(&name, short_claim(), timing, || Ok(engine_without_gpus())));
    wait_for("the service to report itself ready", || run.ready.load(Ordering::SeqCst));
    thread::sleep(watch);
    run.stop.request();
    assert_eq!(run.outcome_within(Duration::from_secs(5)), CLEAN_STOP);
    assert!(log::capture::containing(&still_line(&name, None, every)).is_empty());
    assert_eq!(lines(&name, "the service runs on without it").len(), 1);

    // With an interval of 300 ms: a line in each, and no more.
    let name = test_pipe_name("serve-nopipe-pace");
    let _holder = lone_pipe(&name, &Descriptor::for_pipe().unwrap());
    let note = Duration::from_millis(300);
    let timing = Timing { pipe_claim_every: every, pipe_held_note_every: note, ..fast() };
    let run = Run::of(service(&name, short_claim(), timing, || Ok(engine_without_gpus())));
    wait_for("the service to report itself ready", || run.ready.load(Ordering::SeqCst));
    let begun = Instant::now();
    thread::sleep(watch);
    run.stop.request();
    let waited = begun.elapsed();
    assert_eq!(run.outcome_within(Duration::from_secs(5)), CLEAN_STOP);
    let said = log::capture::containing(&still_line(&name, None, every)).len();
    // The first repeat comes an interval after the line at the start, which
    // came before `begun`.
    let most = usize::try_from(waited.as_millis() / note.as_millis()).unwrap() + 1;
    assert!(said >= 2 && said <= most, "{said} lines in {waited:?}");
}
