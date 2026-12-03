//! The watch's bookkeeping, without Windows: what each adapter's interface
//! is, whether its handle is held, and what each notice from Windows means.
//!
//! Every method decides under the watch's lock and returns the [`Step`]s to
//! take after the lock is let go: the handler is never called, and no
//! handle is closed, with the lock held.

use super::{AdapterEvent, WatchReport};

/// A Windows handle as a plain number, so that the state can be sent
/// between threads. Only the Windows glue turns it back into a handle.
pub(super) type RawHandle = isize;

/// What Windows said through the registration on one interface handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HandleNotice {
    /// The adapter is about to be stopped; Windows waits for the answer.
    QueryRemove,
    /// The stop announced by [`HandleNotice::QueryRemove`] did not happen.
    QueryRemoveFailed,
    /// The adapter is being removed.
    RemovePending,
    /// The adapter has been removed.
    RemoveComplete,
}

/// What Windows said through the registration on the interface class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ClassNotice {
    /// An interface with this path has arrived.
    Arrival(String),
    /// The interface with this path has gone.
    Removal(String),
}

/// One thing to do once the lock is let go, in the order given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Step {
    /// Call the handler.
    Tell(AdapterEvent, Option<String>),
    /// Close this handle to an interface.
    Close(RawHandle),
    /// Ask the worker to release the registration with this token.
    Release(u64),
    /// Ask the worker to hold this adapter's interface open again; after a
    /// stop that did not happen, `cancelled` is true and the worker then
    /// tells [`AdapterEvent::StopCancelled`].
    Reopen { adapter: usize, cancelled: bool },
}

/// The registration on one adapter's interface handle.
#[derive(Debug)]
struct Open {
    /// Names the registration; a notice that carries another token comes
    /// from a registration that has been replaced and is passed over.
    token: u64,
    /// The handle, until it is closed.
    handle: Option<RawHandle>,
    /// The worker is still registering for the handle: the end of the
    /// watch leaves the handle to the worker, which closes it when it is
    /// done, so that no handle is closed while Windows is being given it.
    registering: bool,
    /// The interface went while the worker was still registering: the
    /// worker closes the handle and releases the registration when it is
    /// done, for the same reason.
    gone: bool,
}

#[derive(Debug)]
struct Adapter {
    instance_id: String,
    /// The interface's path as last found or announced.
    path: Option<String>,
    open: Option<Open>,
    /// Why the interface is not held, when it could not be opened.
    late: Option<String>,
    /// [`AdapterEvent::Stopping`] was told for the stop now under way.
    stopping_told: bool,
    /// [`AdapterEvent::Gone`] was told for the removal now under way.
    gone_told: bool,
    /// How many times the class said the interface had gone. The worker is
    /// given the count when it comes to open the interface, and the handle
    /// it opened is refused when the count has moved by the time it is
    /// recorded ([`WatchState::begin_open`]): the interface went while it
    /// was being opened, when no handle was held for the removal to mark.
    removals: u64,
}

impl Adapter {
    fn held(&self) -> bool {
        self.open.as_ref().is_some_and(|o| o.handle.is_some())
    }
}

/// What the worker found when it came to hold an adapter's interface open
/// again.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Reopen {
    /// The interface is held already.
    Held,
    /// It is to be opened for this instance id; the stale registration with
    /// the token in `old`, if any, is to be released first. `removals` is
    /// handed back to [`WatchState::begin_open`].
    Open { instance_id: String, old: Option<u64>, removals: u64 },
}

/// Reason given while an adapter is between a stop and its return.
pub(super) const AWAY_REASON: &str =
    "Windows is stopping this display adapter or it is gone; its interface is opened again when it is back.";

/// The state behind one watch.
#[derive(Debug, Default)]
pub(super) struct WatchState {
    adapters: Vec<Adapter>,
    /// The watch has been dropped: the handler is not called any more.
    ended: bool,
    /// How many calls of the handler are running now.
    in_handler: usize,
}

/// Compares two device paths or instance ids without regard to letter case.
pub(super) fn same_text(a: &str, b: &str) -> bool {
    a.chars().flat_map(char::to_uppercase).eq(b.chars().flat_map(char::to_uppercase))
}

/// The device instance id inside a device interface path:
/// `\\?\PCI#VEN_10DE&DEV_2757#4&a1310ff&0&0008#{guid}` is
/// `PCI\VEN_10DE&DEV_2757\4&a1310ff&0&0008`. `None` when the path does not
/// have that form.
pub(super) fn instance_id_from_interface_path(path: &str) -> Option<String> {
    let rest = path.strip_prefix(r"\\?\").or_else(|| path.strip_prefix(r"\??\"))?;
    let end = rest.rfind("#{")?;
    let device = &rest[..end];
    if device.is_empty() {
        return None;
    }
    Some(device.replace('#', r"\"))
}

impl WatchState {
    /// A state for these instance ids, each once (letter case aside), none
    /// of them held yet.
    pub(super) fn new(instance_ids: &[String]) -> Self {
        let mut adapters: Vec<Adapter> = Vec::new();
        for id in instance_ids {
            if adapters.iter().any(|a| same_text(&a.instance_id, id)) {
                continue;
            }
            adapters.push(Adapter {
                instance_id: id.clone(),
                path: None,
                open: None,
                late: None,
                stopping_told: false,
                gone_told: false,
                removals: 0,
            });
        }
        Self { adapters, ended: false, in_handler: 0 }
    }

    /// The instance ids, by index.
    pub(super) fn instance_ids(&self) -> Vec<String> {
        self.adapters.iter().map(|a| a.instance_id.clone()).collect()
    }

    /// The adapter whose interface has this path: by the path last known,
    /// else by the instance id inside the path.
    pub(super) fn find(&self, path: &str) -> Option<usize> {
        let known = self
            .adapters
            .iter()
            .position(|a| a.path.as_deref().is_some_and(|p| same_text(p, path)));
        known.or_else(|| {
            let id = instance_id_from_interface_path(path)?;
            self.adapters.iter().position(|a| same_text(&a.instance_id, &id))
        })
    }

    /// What a notice through the registration `token` of `adapter` means.
    pub(super) fn on_handle(&mut self, adapter: usize, token: u64, notice: HandleNotice) -> Vec<Step> {
        let Some(a) = self.adapters.get_mut(adapter) else { return Vec::new() };
        let Some(open) = a.open.as_mut().filter(|o| o.token == token) else {
            // A registration that has been replaced: what it says is old.
            return Vec::new();
        };
        let id = Some(a.instance_id.clone());
        match notice {
            HandleNotice::QueryRemove => match open.handle.take() {
                // The handler first, while Windows waits; then the handle
                // goes, so that nothing of this watch holds the device.
                Some(handle) => {
                    a.stopping_told = true;
                    vec![Step::Tell(AdapterEvent::Stopping, id), Step::Close(handle)]
                }
                None => Vec::new(),
            },
            HandleNotice::QueryRemoveFailed => {
                if open.handle.is_some() {
                    // Never closed for this stop: nothing to open again, and
                    // nothing to cancel unless the handler heard of the stop.
                    if std::mem::take(&mut a.stopping_told) {
                        vec![Step::Tell(AdapterEvent::StopCancelled, id)]
                    } else {
                        Vec::new()
                    }
                } else {
                    vec![Step::Reopen { adapter, cancelled: true }]
                }
            }
            HandleNotice::RemovePending | HandleNotice::RemoveComplete => {
                let mut steps = Vec::new();
                if let Some(handle) = open.handle.take() {
                    steps.push(Step::Close(handle));
                }
                if !a.stopping_told && !a.gone_told {
                    a.gone_told = true;
                    steps.push(Step::Tell(AdapterEvent::Gone, id));
                }
                steps.push(Step::Release(token));
                steps
            }
        }
    }

    /// What a notice through the class registration means.
    pub(super) fn on_class(&mut self, notice: ClassNotice) -> Vec<Step> {
        match notice {
            ClassNotice::Removal(path) => {
                let Some(index) = self.find(&path) else {
                    return vec![Step::Tell(AdapterEvent::Gone, None)];
                };
                let a = &mut self.adapters[index];
                // A handle the worker has opened and not recorded yet is
                // refused for this (brief P47-P, finding 10).
                a.removals = a.removals.wrapping_add(1);
                let mut steps = Vec::new();
                if let Some(open) = a.open.as_mut().filter(|open| open.registering) {
                    // The worker is giving this handle to Windows at this
                    // moment. Closed here, the registration could be made
                    // with a closed handle, or with a number that names
                    // something else by then (until 2026-12-02 it was
                    // closed here). The worker gives it up when it is done.
                    open.gone = true;
                } else if let Some(open) = a.open.as_mut() {
                    // Windows should have said so through the handle; a
                    // handle still open to an interface that has gone is
                    // given up all the same.
                    if let Some(handle) = open.handle.take() {
                        steps.push(Step::Close(handle));
                        steps.push(Step::Release(open.token));
                    }
                }
                if !a.gone_told {
                    a.gone_told = true;
                    steps.push(Step::Tell(AdapterEvent::Gone, Some(a.instance_id.clone())));
                }
                steps
            }
            ClassNotice::Arrival(path) => {
                let Some(index) = self.find(&path) else {
                    return vec![Step::Tell(AdapterEvent::Arrived, None)];
                };
                let a = &mut self.adapters[index];
                a.path = Some(path);
                a.gone_told = false;
                a.stopping_told = false;
                let mut steps = vec![Step::Tell(AdapterEvent::Arrived, Some(a.instance_id.clone()))];
                if !a.held() {
                    steps.push(Step::Reopen { adapter: index, cancelled: false });
                }
                steps
            }
        }
    }

    /// The worker comes to hold `adapter`'s interface open again. `None`
    /// once the watch has ended (or for an index it does not have).
    pub(super) fn prepare_reopen(&mut self, adapter: usize) -> Option<Reopen> {
        if self.ended {
            return None;
        }
        let a = self.adapters.get_mut(adapter)?;
        if a.held() {
            return Some(Reopen::Held);
        }
        let old = a.open.take().map(|o| o.token);
        Some(Reopen::Open { instance_id: a.instance_id.clone(), old, removals: a.removals })
    }

    /// How many times the interface of `adapter` has gone so far, for a
    /// first opening that does not go through [`WatchState::prepare_reopen`].
    pub(super) fn removals(&self, adapter: usize) -> u64 {
        self.adapters.get(adapter).map_or(0, |a| a.removals)
    }

    /// The interface of `adapter` has been opened at `path`, and the worker
    /// is about to register for the handle with `token`. `removals` is the
    /// count the worker was given before it looked for the interface. False
    /// once the watch has ended, or when the interface has gone since then
    /// (the handle may name the interface that went): the caller then closes
    /// the handle itself, and the adapter is not held, so that its next
    /// arrival opens it again.
    pub(super) fn begin_open(
        &mut self,
        adapter: usize,
        token: u64,
        path: String,
        handle: RawHandle,
        removals: u64,
    ) -> bool {
        if self.ended {
            return false;
        }
        let Some(a) = self.adapters.get_mut(adapter) else { return false };
        if a.removals != removals {
            return false;
        }
        a.path = Some(path);
        a.open = Some(Open { token, handle: Some(handle), registering: true, gone: false });
        a.late = None;
        true
    }

    /// The registration for `token` is in place. Returns the handle to
    /// close when the watch ended in the meantime, or the interface went
    /// ([`WatchState::gone_meanwhile`] then says that the registration is
    /// to be released too).
    pub(super) fn finish_open(&mut self, adapter: usize, token: u64) -> Option<RawHandle> {
        let ended = self.ended;
        let open = self.adapters.get_mut(adapter)?.open.as_mut().filter(|o| o.token == token)?;
        open.registering = false;
        if ended || open.gone {
            open.handle.take()
        } else {
            None
        }
    }

    /// Whether the interface of `adapter` went while the registration
    /// `token` was being made: the worker then releases that registration
    /// once it has closed the handle [`WatchState::finish_open`] gave it.
    pub(super) fn gone_meanwhile(&self, adapter: usize, token: u64) -> bool {
        let open = self.adapters.get(adapter).and_then(|a| a.open.as_ref());
        open.is_some_and(|open| open.token == token && open.gone)
    }

    /// The registration for `token` could not be made. Returns the handle
    /// to close; the adapter is watched after the fact, for `reason`.
    pub(super) fn open_failed(&mut self, adapter: usize, token: u64, reason: String) -> Option<RawHandle> {
        let a = self.adapters.get_mut(adapter)?;
        let handle = match a.open.take() {
            Some(open) if open.token == token => open.handle,
            other => {
                a.open = other;
                None
            }
        };
        a.late = Some(reason);
        handle
    }

    /// The interface of `adapter` could not be found or opened.
    pub(super) fn not_opened(&mut self, adapter: usize, reason: String) {
        if let Some(a) = self.adapters.get_mut(adapter) {
            a.late = Some(reason);
        }
    }

    /// The worker has released the registration with `token`.
    pub(super) fn released(&mut self, token: u64) {
        for a in &mut self.adapters {
            if a.open.as_ref().is_some_and(|o| o.token == token && o.handle.is_none()) {
                a.open = None;
            }
        }
    }

    /// After a stop that did not happen: what to tell.
    pub(super) fn cancelled(&mut self, adapter: usize) -> Vec<Step> {
        match self.adapters.get_mut(adapter) {
            Some(a) => {
                a.stopping_told = false;
                vec![Step::Tell(AdapterEvent::StopCancelled, Some(a.instance_id.clone()))]
            }
            None => Vec::new(),
        }
    }

    /// A call of the handler is about to begin. False once the watch has
    /// ended: the handler is not called.
    pub(super) fn enter_handler(&mut self) -> bool {
        if self.ended {
            return false;
        }
        self.in_handler += 1;
        true
    }

    /// A call of the handler has ended.
    pub(super) fn leave_handler(&mut self) {
        self.in_handler = self.in_handler.saturating_sub(1);
    }

    /// Ends the watch. Returns the handles to close now (every one held,
    /// but those the worker is still registering for) and how many calls of
    /// the handler are running.
    pub(super) fn end(&mut self) -> (Vec<RawHandle>, usize) {
        self.ended = true;
        let handles = self
            .adapters
            .iter_mut()
            .filter_map(|a| a.open.as_mut().filter(|o| !o.registering).and_then(|o| o.handle.take()))
            .collect();
        (handles, self.in_handler)
    }

    /// What is held now.
    pub(super) fn report(&self) -> WatchReport {
        let mut report = WatchReport::default();
        for a in &self.adapters {
            if a.held() {
                report.warned.push(a.instance_id.clone());
            } else {
                let reason = match (&a.late, &a.open) {
                    (Some(reason), _) => reason.clone(),
                    (None, Some(_)) => AWAY_REASON.to_owned(),
                    (None, None) if a.gone_told || a.stopping_told => AWAY_REASON.to_owned(),
                    (None, None) => "its interface has not been opened yet.".to_owned(),
                };
                report.late.push((a.instance_id.clone(), reason));
            }
        }
        report
    }
}
