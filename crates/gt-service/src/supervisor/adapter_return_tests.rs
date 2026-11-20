//! When no notice comes that an adapter the engine was closed for is back:
//! the supervisor looks by itself, after a wait and at a pace, whether the
//! adapter's interface is present, and runs discovery once it is; while it
//! is not, no discovery runs at all. Events and the interface's presence
//! are given by hand ([`crate::testing::HandWatcher`]); nothing asks
//! Windows anything.

use gt_platform::adapter_watch::AdapterEvent::{Arrived, Stopping};

use super::adapter_tests::{quiet, Scene};
use super::*;
use crate::testing::wait_for;

/// Timing whose look for a return starts 150 ms after the close and comes
/// every 50 ms, and whose repeats of a degraded discovery would come every
/// 60 ms if anything let them.
fn looking() -> Timing {
    Timing {
        retry: |_| Duration::from_millis(60),
        notice_wait: Duration::from_millis(150),
        presence_every: Duration::from_millis(50),
        ..quiet()
    }
}

const NO_NOTICE: &str = "no notice came that ";

#[test]
fn while_the_interface_is_absent_no_discovery_runs_however_long() {
    let scene = Scene::new("return-absent");
    let rig = scene.rig(looking());
    wait_for("the watch", || scene.watcher.live() == 1);
    let engine = rig.slot.get().unwrap();
    scene.fire(Stopping);
    thread::sleep(Duration::from_millis(900));
    assert_eq!(scene.starts(), 1, "a discovery ran while the adapter was gone");
    assert!(Arc::ptr_eq(&rig.slot.get().unwrap(), &engine) && engine.is_closed());
    // It did look, and only at its pace: about every 50 ms after 150 ms.
    let asked = scene.watcher.asked();
    assert!((5..=20).contains(&asked), "{asked} looks");
    assert!(scene.lines(NO_NOTICE).is_empty());
    rig.end();
}

#[test]
fn an_interface_that_is_back_without_a_notice_brings_exactly_one_discovery() {
    let scene = Scene::new("return-present");
    let rig = scene.rig(looking());
    wait_for("the watch", || scene.watcher.live() == 1);
    let engine = rig.slot.get().unwrap();
    scene.fire(Stopping);
    let closed = Instant::now();
    scene.watcher.set_interface(&scene.adapter, true);
    wait_for("the discovery", || scene.starts() == 2);
    assert!(closed.elapsed() >= Duration::from_millis(150), "looked before the wait");
    wait_for("the new engine", || !Arc::ptr_eq(&rig.slot.get().unwrap(), &engine));
    assert!(!rig.slot.get().unwrap().is_closed());
    let said = scene.lines(NO_NOTICE);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("is back, but its interface is there, so hardware discovery is run as if it had arrived"), "{said:?}");
    thread::sleep(Duration::from_millis(400));
    assert_eq!(scene.starts(), 2);
    rig.end();
}

#[test]
fn an_arrival_that_comes_in_time_is_not_followed_by_a_second_discovery() {
    let scene = Scene::new("return-in-time");
    let rig = scene.rig(Timing { notice_wait: Duration::from_millis(300), ..looking() });
    wait_for("the watch", || scene.watcher.live() == 1);
    let engine = rig.slot.get().unwrap();
    scene.fire(Stopping);
    scene.watcher.set_interface(&scene.adapter, true);
    scene.fire(Arrived);
    wait_for("the new engine", || !Arc::ptr_eq(&rig.slot.get().unwrap(), &engine));
    thread::sleep(Duration::from_millis(700));
    assert_eq!(scene.starts(), 2);
    assert!(scene.lines(NO_NOTICE).is_empty());
    rig.end();
}
