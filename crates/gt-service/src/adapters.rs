//! The watch over the display adapters of the engine in use
//! (`docs/ARCHITECTURE.md`, "The adapter goes away and comes back").
//!
//! A process that calls a vendor library while the graphics driver is
//! being taken down can end inside that library. So the service asks
//! Windows to be told about the display adapters behind the engine's GPUs:
//!
//! - [`AdapterEvent::Stopping`]: Windows is about to stop an adapter and
//!   waits for the answer. The engine in use is closed there and then,
//!   inside the handler, within [`CLOSE_LIMIT`], and so is an engine a
//!   discovery has just built and nobody has taken into use yet. Then the
//!   handler returns, whatever happened: Windows is never kept waiting
//!   longer, and the removal is never refused.
//! - [`AdapterEvent::Gone`] with the engine not yet closed (no warning
//!   came, because the adapter's interface could not be held open): it is
//!   closed now, and the log says it was told too late. With the engine
//!   closed at the warning but a backend left open (a call in flight did
//!   not end in time), that backend is asked again now.
//! - [`AdapterEvent::Arrived`] and [`AdapterEvent::StopCancelled`]: the
//!   supervisor is woken to run discovery at once ([`Adapters::take_wake`]).
//!   After an arrival, what the new engine decides from the platform
//!   controller waits until [`SETTLE_AFTER_ARRIVAL`] after it.
//!
//! The watch itself is behind a seam of the service's own
//! ([`AdapterWatcher`]), so that tests hand the service the events and no
//! test needs Windows to send one. Nothing here stops, starts or configures
//! a device, and nothing is written anywhere but the log.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use gt_engine::{CloseReport, Engine, EngineCloser};
use gt_platform::adapter_watch::{AdapterEvent, AdapterHandler};

use crate::log;
use crate::slot::EngineSlot;

mod reloads;
mod seam;

pub use reloads::Reloading;
pub use seam::{
    adapter_of, adapters_of, report_lines, AdapterWatcher, PlatformWatcher, RestartFailure,
    RunningWatch,
};

/// How long the handler of [`AdapterEvent::Stopping`] waits, at most, for
/// the backends to close: the contract's three seconds.
pub const CLOSE_LIMIT: Duration = Duration::from_secs(3);
/// How long after an adapter's interface has arrived the new engine waits
/// before it decides anything from what it reads (the contract's record:
/// the enforced limit reads the default for about 2.4 s).
pub const SETTLE_AFTER_ARRIVAL: Duration = Duration::from_secs(3);

/// The name of an adapter in a sentence.
fn named(id: Option<&str>) -> String {
    id.map_or_else(|| "a display adapter".to_owned(), |id| format!("the display adapter {id}"))
}

/// A wake-up of the supervisor: run discovery now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Woken {
    /// When an adapter's interface arrived, if that is why: what the next
    /// engine decides from the platform controller waits until
    /// [`SETTLE_AFTER_ARRIVAL`] after it.
    pub arrived: Option<Instant>,
}

#[derive(Default)]
struct Wake {
    asked: bool,
    arrived: Option<Instant>,
}

/// The engines discoveries have built and nobody has taken into use yet.
#[derive(Default)]
struct Fresh {
    /// Discoveries inside `start` (opening the libraries) now.
    starting: usize,
    closers: Vec<EngineCloser>,
    /// How many times an adapter was closed for, so far.
    closes: u64,
}

/// A discovery that is starting its engine ([`Adapters::begin_start`]).
pub struct Starting {
    adapters: Arc<Adapters>,
    begun: u64,
    ended: bool,
}

impl Starting {
    /// The engine has started (`engine`), or failed to (`None`): see
    /// [`Adapters::end_start`]. Returns the line for the log when the
    /// engine had to be closed at once.
    pub fn end(mut self, engine: Option<&Engine>) -> Option<String> {
        self.ended = true;
        self.adapters.end_start(engine, self.begun)
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        if !self.ended {
            self.adapters.end_one(None, self.begun);
        }
    }
}

/// What the handler of the watch and the supervisor share.
pub struct Adapters {
    watcher: Arc<dyn AdapterWatcher>,
    close_limit: Duration,
    wake: Mutex<Wake>,
    woken: Condvar,
    fresh: Mutex<Fresh>,
    started: Condvar,
    /// The instance ids the watch in force was started over.
    watched: Mutex<Vec<String>>,
    /// The adapters the engine in use was closed for, and when the newest
    /// close was: what the supervisor looks at when no notice comes that
    /// they are back ([`Adapters::back_without_notice`]).
    closed_for: Mutex<(Vec<String>, Option<Instant>)>,
    /// The restarts of an adapter that this app asked for and Windows has
    /// answered, each waiting for an engine with its GPU
    /// ([`Adapters::reload_answered`]).
    reloads: Mutex<Vec<Reloading>>,
    /// The restarts this app asked Windows for whose evidence the watch
    /// looks out for ([`Adapters::arm_restart`]): whether the adapter is
    /// known to have restarted.
    armed: Mutex<Vec<reloads::Armed>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Adapters {
    /// The shared state of a watch from `watcher`, whose handler gives the
    /// backends `close_limit` to close ([`CLOSE_LIMIT`] in the service).
    pub fn new(watcher: Arc<dyn AdapterWatcher>, close_limit: Duration) -> Arc<Self> {
        Arc::new(Self {
            watcher,
            close_limit,
            wake: Mutex::new(Wake::default()),
            woken: Condvar::new(),
            fresh: Mutex::new(Fresh::default()),
            started: Condvar::new(),
            watched: Mutex::new(Vec::new()),
            closed_for: Mutex::new((Vec::new(), None)),
            reloads: Mutex::new(Vec::new()),
            armed: Mutex::new(Vec::new()),
        })
    }

    /// Asks the supervisor to run discovery now. A discovery asked for
    /// while one runs is run once more after it.
    pub fn wake(&self, arrived: Option<Instant>) {
        let mut wake = lock(&self.wake);
        wake.asked = true;
        if arrived.is_some() {
            wake.arrived = arrived;
        }
        self.woken.notify_all();
    }

    /// Waits at most `limit` for a wake-up and takes it. `None` when none
    /// came.
    pub fn take_wake(&self, limit: Duration) -> Option<Woken> {
        let wake = lock(&self.wake);
        let (mut wake, _) = self
            .woken
            .wait_timeout_while(wake, limit, |wake| !wake.asked)
            .unwrap_or_else(PoisonError::into_inner);
        if !wake.asked {
            return None;
        }
        wake.asked = false;
        Some(Woken { arrived: wake.arrived.take() })
    }

    /// Called by a discovery before it starts an engine. While the token
    /// lives, a handler of [`AdapterEvent::Stopping`] waits (within its
    /// limit) for the engine, to close it as well; [`Starting::end`] hands
    /// it over. A token dropped without that (a start that panicked) waits
    /// for nothing any more.
    pub fn begin_start(self: &Arc<Self>) -> Starting {
        let mut fresh = lock(&self.fresh);
        fresh.starting += 1;
        Starting { adapters: Arc::clone(self), begun: fresh.closes, ended: false }
    }

    /// Ends one start: the engine, when there is one, is known to the
    /// handler from now on. Returns whether an adapter was closed for while
    /// it started.
    fn end_one(&self, engine: Option<&Engine>, begun: u64) -> bool {
        let mut fresh = lock(&self.fresh);
        fresh.starting = fresh.starting.saturating_sub(1);
        if let Some(engine) = engine {
            fresh.closers.push(engine.closer());
        }
        self.started.notify_all();
        fresh.closes != begun
    }

    /// Called by a discovery once its engine has started (`engine`), or
    /// failed to (`None`). The engine is known from now on to the handler,
    /// which closes it with the engine in use. When an adapter was closed
    /// for while it started, its libraries may have been opened with the
    /// driver going: it is closed at once, and the line for the log
    /// returned.
    fn end_start(&self, engine: Option<&Engine>, begun: u64) -> Option<String> {
        let late = self.end_one(engine, begun);
        let engine = engine.filter(|_| late)?;
        let report = engine.close_hardware(self.close_limit);
        Some(format!(
            "adapter watch: a display adapter was stopped while a hardware discovery started its \
             engine, so that engine was closed at once ({}); the next discovery brings one that \
             can be used",
            report.summary()
        ))
    }

    /// Forgets `engine` as one nobody has taken into use: it is in the slot
    /// now, or was let go of.
    pub fn forget(&self, engine: &Engine) {
        lock(&self.fresh).closers.retain(|closer| !closer.closes(engine));
    }

    /// Closes, within `limit`, every engine a discovery has built and nobody
    /// has taken into use, after waiting for a discovery that is opening
    /// the libraries this moment. Returns what each closing came to.
    fn close_fresh(&self, limit: Duration) -> Vec<CloseReport> {
        let begun = Instant::now();
        let closers = {
            let fresh = lock(&self.fresh);
            let (fresh, _) = self
                .started
                .wait_timeout_while(fresh, limit, |fresh| fresh.starting > 0)
                .unwrap_or_else(PoisonError::into_inner);
            fresh.closers.clone()
        };
        // An engine whose close left a backend open is closed again.
        let open = closers.into_iter().filter(|closer| !closer.every_backend_closed());
        open.map(|closer| closer.close_within(limit.saturating_sub(begun.elapsed()))).collect()
    }

    /// How many times an engine was closed for an adapter so far.
    pub fn closes(&self) -> u64 {
        lock(&self.fresh).closes
    }

    /// Marks that an adapter is closed for, so that an engine whose start
    /// is under way is closed when it is done, and remembers which adapter
    /// it was: the one named, or every adapter of the watch in force when
    /// Windows' notice names none.
    pub(crate) fn count_close(&self, id: Option<&str>) {
        lock(&self.fresh).closes += 1;
        let ids = match id {
            Some(id) => vec![id.to_owned()],
            None => lock(&self.watched).clone(),
        };
        let mut closed_for = lock(&self.closed_for);
        for id in ids {
            if !closed_for.0.iter().any(|known| known.eq_ignore_ascii_case(&id)) {
                closed_for.0.push(id);
            }
        }
        closed_for.1 = Some(Instant::now());
    }

    /// When the engine was last closed for an adapter, if it was.
    pub fn last_close(&self) -> Option<Instant> {
        lock(&self.closed_for).1
    }

    /// The adapters the engine was closed for, when the interface of every
    /// one of them is present now: they are back, although no notice said
    /// so. `None` while one of them is still gone, or when it is not known
    /// which adapters they were. Asks Windows only whether an interface is
    /// present ([`AdapterWatcher::interface_present`]): nothing is opened,
    /// and no vendor library is called.
    pub fn back_without_notice(&self) -> Option<Vec<String>> {
        let ids = lock(&self.closed_for).0.clone();
        if ids.is_empty() {
            return None;
        }
        ids.iter().all(|id| self.watcher.interface_present(id)).then_some(ids)
    }

    /// The PCI display adapters that are there, with their driver's
    /// interface, and are none of `engine`'s GPUs: a graphics driver that
    /// came up after the discovery that found them, or an adapter this app
    /// cannot read. None when the present adapters cannot be listed, or a
    /// GPU of the engine matches no single one of them, because nothing can
    /// be concluded then. Asks Windows only: no vendor library is called.
    pub fn unknown_to(&self, engine: &Engine) -> Vec<String> {
        let Ok(present) = self.watcher.present() else { return Vec::new() };
        let Ok(known) = adapters_of(&engine.system().gpus, &present) else { return Vec::new() };
        let is_known = |id: &str| known.iter().any(|known| known.eq_ignore_ascii_case(id));
        let unknown = present.into_iter().filter(|a| a.pci.is_some() && !is_known(&a.instance_id));
        let ids = unknown.map(|adapter| adapter.instance_id);
        ids.filter(|id| self.watcher.interface_present(id)).collect()
    }

    /// Whether `id` is an adapter of the watch in force; an event that
    /// names none is taken to be about one.
    fn is_watched(&self, id: Option<&str>) -> bool {
        let Some(id) = id else { return true };
        let watched = lock(&self.watched);
        watched.is_empty() || watched.iter().any(|known| known.eq_ignore_ascii_case(id))
    }

    /// The handler of the watch, for the engines `slot` holds.
    fn handler(self: &Arc<Self>, slot: &Arc<EngineSlot>) -> AdapterHandler {
        let (adapters, slot) = (Arc::clone(self), Arc::clone(slot));
        Box::new(move |event: AdapterEvent, id: Option<&str>| {
            // Windows' own thread: nothing may unwind into it.
            let handled = catch_unwind(AssertUnwindSafe(|| adapters.on_event(&slot, event, id)));
            if handled.is_err() {
                log::line("adapter watch: handling an event panicked, which is logged above");
            }
        })
    }

    /// What the service does about one event.
    pub fn on_event(&self, slot: &EngineSlot, event: AdapterEvent, id: Option<&str>) {
        let adapter = named(id);
        // First, and in memory only: evidence that a restart this app asked
        // for happened.
        if let Some(id) = id {
            self.saw(event, id);
        }
        match event {
            AdapterEvent::Stopping => self.stopping(slot, id, &adapter),
            AdapterEvent::Gone if !self.is_watched(id) => log::line(&format!(
                "adapter watch: {adapter} has gone; the engine in use has no GPU behind it, so \
                 nothing is done"
            )),
            AdapterEvent::Gone => self.gone(slot, id, &adapter),
            AdapterEvent::StopCancelled => {
                log::line(&format!(
                    "adapter watch: Windows did not stop {adapter} after all; hardware discovery \
                     runs now, so that an engine that was closed is replaced"
                ));
                self.wake(None);
            }
            AdapterEvent::Arrived => {
                log::line(&format!(
                    "adapter watch: {adapter} is there; hardware discovery runs now, and what the \
                     engine it brings decides from what it reads waits until {} s after this \
                     arrival",
                    SETTLE_AFTER_ARRIVAL.as_secs()
                ));
                self.wake(Some(Instant::now()));
            }
        }
    }

    /// Windows is about to stop an adapter and waits: everything is closed
    /// within the limit, and the handler returns whatever happened.
    fn stopping(&self, slot: &EngineSlot, id: Option<&str>, adapter: &str) {
        let begun = Instant::now();
        self.count_close(id);
        // Only the closer is kept: the engine is not let go of here.
        let in_use = slot.get().map(|engine| engine.closer());
        let line = match in_use {
            None => format!(
                "adapter watch: Windows is about to stop {adapter} and waits for the service; no \
                 engine is in use yet, so there was nothing to close"
            ),
            Some(closer) => {
                let report = closer.close_within(self.close_limit);
                let survive = if report.complete() {
                    String::new()
                } else {
                    format!(
                        "; a call in flight did not end within {} s, so the service may not \
                         survive this restart",
                        self.close_limit.as_secs_f64()
                    )
                };
                format!(
                    "adapter watch: Windows is about to stop {adapter} and waits for the service; \
                     the engine in use was closed ({}){survive}",
                    report.summary()
                )
            }
        };
        log::line(&line);
        self.close_the_fresh(begun);
        log::line(&format!(
            "adapter watch: the service has answered Windows about {adapter} after {} ms, and \
             refuses nothing",
            begun.elapsed().as_millis()
        ));
    }

    /// An adapter has gone. With no warning before, the engine is closed
    /// now: too late to be sure. After a warning whose close left a backend
    /// open (not in time), that backend is asked again now.
    fn gone(&self, slot: &EngineSlot, id: Option<&str>, adapter: &str) {
        let begun = Instant::now();
        let in_use = slot.get().map(|engine| engine.closer());
        match in_use {
            Some(closer) if !closer.is_closed() => {
                self.count_close(id);
                let report = closer.close_within(self.close_limit);
                log::line(&format!(
                    "adapter watch: {adapter} has gone, and Windows did not warn the service \
                     before: the engine in use was closed only now, too late to be sure that no \
                     vendor call was made while the driver went ({})",
                    report.summary()
                ));
                self.close_the_fresh(begun);
            }
            Some(closer) if !closer.every_backend_closed() => {
                let report = closer.close_within(self.close_limit);
                log::line(&format!(
                    "adapter watch: {adapter} has gone; the engine in use was asked to close \
                     before it went, but not everything had closed, so it was closed again now \
                     ({})",
                    report.summary()
                ));
                self.close_the_fresh(begun);
            }
            Some(_) => log::line(&format!(
                "adapter watch: {adapter} has gone; the engine in use was closed before it went"
            )),
            None => log::line(&format!(
                "adapter watch: {adapter} has gone; no engine is in use yet"
            )),
        }
    }

    /// Closes the engines nobody has taken into use, with what is left of
    /// the limit counted from `begun`, and logs each.
    pub(crate) fn close_the_fresh(&self, begun: Instant) {
        for report in self.close_fresh(self.close_limit.saturating_sub(begun.elapsed())) {
            log::line(&format!(
                "adapter watch: an engine a hardware discovery had just started was closed as \
                 well ({})",
                report.summary()
            ));
        }
    }

    /// Starts the watch over the display adapters of `engine`, which has
    /// just been taken into use, and replaces `running` with it: the new
    /// watch first, so that no event falls between the two, then the old
    /// one is dropped, here, on the caller's thread (the supervisor's),
    /// never on the handler's. Every step is logged. A watch that cannot be
    /// started is a line in the log, and the old one is ended all the same:
    /// it watches the adapters of an engine that is gone.
    ///
    /// `closes` is how many closes for an adapter there had been
    /// ([`Adapters::closes`]) before `engine` was put into the slot. What
    /// the engine before it was closed for is done with, unless an adapter
    /// was closed for since (a `Stopping` notice that came between, which
    /// closed this engine too): that is not forgotten, so that the
    /// supervisor still looks for the adapter's return (brief P46-F,
    /// finding 4).
    pub fn watch_engine(
        self: &Arc<Self>,
        slot: &Arc<EngineSlot>,
        engine: &Engine,
        running: &mut Option<Box<dyn RunningWatch>>,
        closes: u64,
    ) {
        let gpus = &engine.system().gpus;
        let ids = match self.watcher.present() {
            Ok(present) => match adapters_of(gpus, &present) {
                Ok(ids) => {
                    log::line(&format!(
                        "adapter watch: watching the display adapters of the engine's GPUs: {}",
                        ids.join(", ")
                    ));
                    ids
                }
                Err(why) => {
                    let all: Vec<String> = present.into_iter().map(|a| a.instance_id).collect();
                    log::line(&format!(
                        "adapter watch: {why}, so every present display adapter is watched: {}",
                        if all.is_empty() { "none is present".to_owned() } else { all.join(", ") }
                    ));
                    all
                }
            },
            Err(error) => {
                log::line(&format!(
                    "adapter watch: the present display adapters could not be listed ({error}), \
                     so only the display adapter class is watched, after the fact"
                ));
                Vec::new()
            }
        };
        // An engine of its own: whatever the one before was closed for is
        // done with, unless an adapter was closed for since this engine was
        // taken. A close counts itself before it names its adapter here, so
        // a close that this does not see adds its adapter afterwards.
        {
            let mut closed_for = lock(&self.closed_for);
            if self.closes() == closes && !engine.is_closed() {
                *closed_for = (Vec::new(), None);
            } else {
                log::line(
                    "adapter watch: a display adapter was closed for while the engine was taken \
                     into use; its return is still looked for",
                );
            }
        }
        let started = self.watcher.start(&ids, self.handler(slot));
        let old = running.take();
        match started {
            Ok((watch, report)) => {
                *lock(&self.watched) = ids;
                for line in report_lines(&report) {
                    log::line(&line);
                }
                *running = Some(watch);
            }
            Err(error) => {
                lock(&self.watched).clear();
                log::line(&format!(
                    "adapter watch: the watch over the display adapters could not be started \
                     ({error}); the service runs without it, and may not survive a restart of a \
                     display adapter"
                ));
            }
        }
        drop(old);
    }
}

#[cfg(test)]
mod tests;
