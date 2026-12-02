//! A watch over display adapters that a test drives by hand
//! ([`HandWatcher`]): it lists the adapters the test gives it, keeps the
//! handler of every watch it starts, and calls the newest when the test
//! fires an event. A restart of an adapter is recorded and answered as the
//! test says; nothing is restarted. Nothing here asks Windows anything.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use gt_platform::adapter_restart::RestartOutcome;

use gt_core::{BusLocation, PciIds};
use gt_platform::adapter_watch::{AdapterEvent, AdapterHandler, WatchReport};
use gt_platform::devices::DisplayAdapter;

use crate::adapters::{AdapterWatcher, RestartFailure, RunningWatch};

/// One running watch of a [`HandWatcher`]: dropping it ends it, and the
/// name of the thread that dropped it is recorded.
struct HandWatch {
    report: WatchReport,
    live: Arc<AtomicUsize>,
    dropped_on: Arc<Mutex<Vec<String>>>,
}

impl RunningWatch for HandWatch {
    fn report(&self) -> WatchReport {
        self.report.clone()
    }
}

impl Drop for HandWatch {
    fn drop(&mut self) {
        self.live.fetch_sub(1, Ordering::SeqCst);
        let name = std::thread::current().name().unwrap_or("unnamed").to_owned();
        self.dropped_on.lock().unwrap_or_else(PoisonError::into_inner).push(name);
    }
}

/// The adapter watch of the tests, shared with the test that drives it.
#[derive(Default)]
pub struct HandWatcher {
    present: Mutex<Vec<DisplayAdapter>>,
    /// Set: no watch can be started at all.
    refuses: AtomicBool,
    /// The adapters held open in every report; the others are late.
    late: Mutex<Vec<(String, String)>>,
    handler: Mutex<Option<Arc<AdapterHandler>>>,
    /// The instance ids every watch was started over, oldest first.
    started: Mutex<Vec<Vec<String>>>,
    live: Arc<AtomicUsize>,
    dropped_on: Arc<Mutex<Vec<String>>>,
    /// The instance ids whose interface is present; none unless the test
    /// says so.
    present_interfaces: Mutex<Vec<String>>,
    /// How many times the presence of an interface was asked about.
    asked: AtomicUsize,
    /// Every restart asked for, by instance id, oldest first.
    restarts: Mutex<Vec<String>>,
    /// The answers to the next restarts, in order; once they are used up,
    /// "restarted".
    answers: Mutex<VecDeque<Result<RestartOutcome, RestartFailure>>>,
    /// Set: a restart tells the newest watch's handler `Stopping` about
    /// the adapter first, on the restarting thread, as Windows does.
    stops_on_restart: AtomicBool,
    /// Set: every restart tells the handler `Stopping` first, whatever it
    /// then answers (a call that fails after Windows stopped the device).
    stops_on_any_restart: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A present display adapter with `instance_id` at the PCI bus location
/// `bus`.
pub fn adapter_at(instance_id: &str, bus: u8, pci: Option<PciIds>) -> DisplayAdapter {
    DisplayAdapter {
        instance_id: instance_id.to_owned(),
        pci,
        bus: Some(BusLocation { domain: 0, bus, device: 0, function: 0 }),
        description: None,
        driver_version: None,
        driver_date: None,
    }
}

impl HandWatcher {
    /// A watcher over these present adapters, which starts every watch.
    pub fn new(present: Vec<DisplayAdapter>) -> Arc<Self> {
        let watcher = Self::default();
        *lock(&watcher.present) = present;
        Arc::new(watcher)
    }

    /// A watcher that cannot start a watch at all.
    pub fn refusing() -> Arc<Self> {
        let watcher = Self::default();
        watcher.refuses.store(true, Ordering::SeqCst);
        Arc::new(watcher)
    }

    /// Makes later reports say that `id` is only told after the fact.
    pub fn make_late(&self, id: &str, why: &str) {
        lock(&self.late).push((id.to_owned(), why.to_owned()));
    }

    /// Hands the newest watch's handler `event` about `id`, on the calling
    /// thread, as Windows calls it on one of its own. False when no watch
    /// was ever started.
    pub fn fire(&self, event: AdapterEvent, id: Option<&str>) -> bool {
        let handler = lock(&self.handler).clone();
        let Some(handler) = handler else { return false };
        handler(event, id);
        true
    }

    /// The instance ids of every watch started so far, oldest first.
    pub fn started(&self) -> Vec<Vec<String>> {
        lock(&self.started).clone()
    }

    /// How many watches are running.
    pub fn live(&self) -> usize {
        self.live.load(Ordering::SeqCst)
    }

    /// Says whether the interface of `id` is present from now on.
    pub fn set_interface(&self, id: &str, present: bool) {
        let mut ids = lock(&self.present_interfaces);
        ids.retain(|known| known != id);
        if present {
            ids.push(id.to_owned());
        }
    }

    /// How many times the presence of an interface was asked about.
    pub fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    /// The threads that dropped a watch, oldest first.
    pub fn dropped_on(&self) -> Vec<String> {
        lock(&self.dropped_on).clone()
    }

    /// Says what the next restart answers, after those said before.
    pub fn answer_restart(&self, answer: Result<RestartOutcome, RestartFailure>) {
        lock(&self.answers).push_back(answer);
    }

    /// Every restart asked for, by instance id, oldest first.
    pub fn restarts(&self) -> Vec<String> {
        lock(&self.restarts).clone()
    }

    /// Makes every later restart tell the newest watch's handler that the
    /// adapter is about to stop, before it answers.
    pub fn stop_on_restart(&self, stops: bool) {
        self.stops_on_restart.store(stops, Ordering::SeqCst);
    }

    /// Makes every later restart tell the newest watch's handler that the
    /// adapter is about to stop, whatever the restart then answers.
    pub fn stop_on_any_restart(&self, stops: bool) {
        self.stops_on_any_restart.store(stops, Ordering::SeqCst);
    }
}

impl AdapterWatcher for HandWatcher {
    fn present(&self) -> Result<Vec<DisplayAdapter>, String> {
        Ok(lock(&self.present).clone())
    }

    fn start(
        &self,
        instance_ids: &[String],
        handler: AdapterHandler,
    ) -> Result<(Box<dyn RunningWatch>, WatchReport), String> {
        if self.refuses.load(Ordering::SeqCst) {
            return Err("the display adapter class could not be registered for (a test)".into());
        }
        lock(&self.started).push(instance_ids.to_vec());
        *lock(&self.handler) = Some(Arc::new(handler));
        let late = lock(&self.late).clone();
        let warned = instance_ids
            .iter()
            .filter(|id| !late.iter().any(|(late, _)| late == *id))
            .cloned()
            .collect();
        let late = late.into_iter().filter(|(id, _)| instance_ids.contains(id)).collect();
        let report = WatchReport { warned, late };
        self.live.fetch_add(1, Ordering::SeqCst);
        let watch = HandWatch {
            report: report.clone(),
            live: Arc::clone(&self.live),
            dropped_on: Arc::clone(&self.dropped_on),
        };
        Ok((Box::new(watch), report))
    }

    fn interface_present(&self, instance_id: &str) -> bool {
        self.asked.fetch_add(1, Ordering::SeqCst);
        lock(&self.present_interfaces).iter().any(|id| id == instance_id)
    }

    fn restart(&self, instance_id: &str) -> Result<RestartOutcome, RestartFailure> {
        lock(&self.restarts).push(instance_id.to_owned());
        let answer = lock(&self.answers).pop_front().unwrap_or(Ok(RestartOutcome::Restarted));
        let restarted = matches!(answer, Ok(RestartOutcome::Restarted));
        let any = self.stops_on_any_restart.load(Ordering::SeqCst);
        if any || (restarted && self.stops_on_restart.load(Ordering::SeqCst)) {
            self.fire(AdapterEvent::Stopping, Some(instance_id));
        }
        answer
    }
}
