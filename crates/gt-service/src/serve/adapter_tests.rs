//! A whole run of the service with the watch over display adapters driven
//! by hand: a stop of the service that arrives while the engine in use is
//! closed, because a display adapter restarts, neither hangs nor writes.
//! On a private pipe name, with engines that touch no hardware.

use gt_engine::testing::FakeClose;
use gt_platform::adapter_watch::AdapterEvent::Stopping;

use super::tests::{fast, Run};
use super::*;
use crate::supervisor::adapter_tests::{adapter_of, closable_gpu};
use crate::testing::{engine_with_gpus, unique_gpu, wait_for, HandWatcher};

#[test]
fn a_stop_of_the_service_while_the_engine_is_closed_ends_at_once_and_writes_nothing() {
    let gpu = unique_gpu("serve-closed");
    let adapter = format!(r"PCI\VEN_10DE&DEV_1234\{gpu}");
    let watcher = HandWatcher::new(vec![adapter_of(&adapter)]);
    let close = FakeClose::closing();
    let run = {
        let (gpu, close) = (gpu.clone(), close.clone());
        let identify = pipe_server::live_identify();
        Run::start_watched("serve-closed", Limits::default(), fast(), identify, watcher.clone(), move || {
            Ok(engine_with_gpus(vec![closable_gpu(&gpu, &close)]))
        })
    };
    wait_for("the watch over the engine's adapter", || watcher.live() == 1);
    assert!(watcher.fire(Stopping, Some(&adapter)));
    assert_eq!(close.calls().len(), 1);
    let begun = Instant::now();
    run.stop.request();
    let outcome = run.outcome_within(Duration::from_secs(10));
    assert!(begun.elapsed() < Duration::from_secs(5), "{:?}", begun.elapsed());
    assert_eq!((outcome.exit_code(), outcome.abandon), (0, false));
    let said = log::capture::containing(
        "stopping: the engine has closed its hardware while a display adapter restarts, and nothing is applied, so nothing is written",
    );
    assert!(!said.is_empty());
    // The watch ended with the supervisor, on its thread.
    assert_eq!((watcher.live(), watcher.dropped_on()), (0, vec!["gt-supervisor".to_owned()]));
}
