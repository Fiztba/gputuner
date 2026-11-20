//! Tests with Windows, read-only: they register for notifications and try
//! to open interfaces (unelevated, that is refused), and change nothing.

use std::sync::{mpsc, Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use super::shared::{Shared, Work};
use super::{AdapterHandler, AdapterWatch};

fn quiet() -> AdapterHandler {
    Box::new(|_, _| {})
}

/// Drops the watch and waits (at most `limit`) until nothing is left of
/// its shared part: every context freed and the worker ended.
fn drop_and_see_it_gone(watch: AdapterWatch, limit: Duration) {
    let weak: Weak<Shared> = Arc::downgrade(watch.shared());
    drop(watch);
    let until = Instant::now() + limit;
    while weak.upgrade().is_some() {
        assert!(Instant::now() < until, "the watch left something behind");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_watch_with_no_adapters_starts_and_ends() {
    let (watch, report) = AdapterWatch::start(&[], quiet()).unwrap();
    assert_eq!(report, super::WatchReport::default());
    assert_eq!(watch.report(), report);
    // With no call of the handler running, the drop waits for the worker.
    let weak = Arc::downgrade(watch.shared());
    drop(watch);
    assert!(weak.upgrade().is_none());
}

#[test]
fn a_made_up_adapter_is_watched_late_with_a_reason() {
    let id = r"PCI\VEN_FFFF&DEV_FFFF\0&made&up&0".to_owned();
    let (watch, report) = AdapterWatch::start(std::slice::from_ref(&id), quiet()).unwrap();
    assert!(report.warned.is_empty());
    assert_eq!(report.late.len(), 1);
    assert_eq!(report.late[0].0, id);
    assert!(!report.late[0].1.is_empty());
    assert_eq!(watch.report(), report);
    drop_and_see_it_gone(watch, Duration::from_secs(5));
}

#[test]
fn a_watch_on_the_present_adapters_starts_and_ends() {
    let ids: Vec<String> = crate::devices::enumerate_display_adapters()
        .unwrap()
        .into_iter()
        .map(|a| a.instance_id)
        .collect();
    let (watch, report) = AdapterWatch::start(&ids, quiet()).unwrap();
    // Whatever was held or not: every adapter is in the report once.
    assert_eq!(report.warned.len() + report.late.len(), ids.len());
    for (_, reason) in &report.late {
        assert!(!reason.is_empty());
    }
    drop_and_see_it_gone(watch, Duration::from_secs(5));
}

#[test]
fn starting_and_ending_many_times_leaves_nothing_and_does_not_hang() {
    let mut ids: Vec<String> = crate::devices::enumerate_display_adapters()
        .unwrap()
        .into_iter()
        .map(|a| a.instance_id)
        .collect();
    ids.push(r"PCI\VEN_FFFF&DEV_FFFF\0&made&up&1".to_owned());
    let began = Instant::now();
    for _ in 0..50 {
        let (watch, _) = AdapterWatch::start(&ids, quiet()).unwrap();
        drop_and_see_it_gone(watch, Duration::from_secs(5));
    }
    assert!(began.elapsed() < Duration::from_secs(60));
}

#[test]
fn a_drop_does_not_wait_on_a_handler_that_waits_on_the_dropper() {
    let (entered_tx, entered) = mpsc::channel::<()>();
    let (release, released) = mpsc::channel::<()>();
    let entered_tx = Mutex::new(entered_tx);
    let released = Mutex::new(released);
    let handler: AdapterHandler = Box::new(move |_, _| {
        let _ = entered_tx.lock().unwrap().send(());
        let _ = released.lock().unwrap().recv_timeout(Duration::from_secs(10));
    });
    let id = r"PCI\VEN_FFFF&DEV_FFFF\0&made&up&2".to_owned();
    let (watch, _) = AdapterWatch::start(&[id], handler).unwrap();
    // A stop that did not happen, as a callback would hand it on: the worker
    // tries to open the interface again and then tells the handler.
    watch.shared().queue(Work::Reopen { adapter: 0, cancelled: true });
    entered.recv_timeout(Duration::from_secs(5)).expect("the handler was called");
    let weak = Arc::downgrade(watch.shared());
    let began = Instant::now();
    drop(watch);
    assert!(began.elapsed() < Duration::from_secs(2), "the drop waited on the handler");
    // The handler can go on now, and the worker then finishes by itself.
    release.send(()).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while weak.upgrade().is_some() {
        assert!(Instant::now() < until, "the worker did not finish after the handler returned");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_made_up_adapter_has_no_interface_present() {
    assert!(!super::interface_present(r"PCI\VEN_FFFF&DEV_FFFF\0&made&up&0"));
    assert!(!super::interface_present(""));
}

#[test]
fn asking_about_the_present_adapters_answers_without_failing() {
    let adapters = crate::devices::enumerate_display_adapters().unwrap();
    for adapter in adapters {
        // Whatever it answers (a basic display adapter may have none): it
        // answers, and opens nothing.
        let _ = super::interface_present(&adapter.instance_id);
    }
}
