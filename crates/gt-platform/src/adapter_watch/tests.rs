//! Tests without Windows: the filters as built, what each action means, the
//! matching of a path to an instance id, and the watch's state driven with
//! made-up notices.

use std::cell::RefCell;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use windows::Win32::Devices::DeviceAndDriverInstallation::*;

use super::os::{self, DISPLAY_ADAPTER_INTERFACE, SYMBOLIC_LINK_OFFSET};
use super::shared::{Shared, Work};
use super::state::{
    instance_id_from_interface_path, same_text, ClassNotice, HandleNotice, Reopen, Step,
    WatchState, AWAY_REASON,
};
use super::{AdapterEvent, WatchReport};

const ID: &str = r"PCI\VEN_10DE&DEV_2757&SUBSYS_138F1D05&REV_A1\4&A1310FF&0&0008";
const PATH: &str =
    r"\\?\PCI#VEN_10DE&DEV_2757&SUBSYS_138F1D05&REV_A1#4&a1310ff&0&0008#{5b45201d-f2f2-4f3b-85bb-30ff1f953599}";
const OTHER_PATH: &str = r"\\?\PCI#VEN_8086&DEV_A7A0#3&11583659&0&10#{5b45201d-f2f2-4f3b-85bb-30ff1f953599}";

fn id() -> Option<String> {
    Some(ID.to_owned())
}

/// A state with [`ID`] held open through registration `token` with handle 77.
fn held(token: u64) -> WatchState {
    let mut state = WatchState::new(&[ID.to_owned()]);
    assert!(state.begin_open(0, token, PATH.to_owned(), 77, 0));
    assert_eq!(state.finish_open(0, token), None);
    state
}

#[test]
fn the_filters_are_built_as_windows_expects() {
    let size = std::mem::size_of::<CM_NOTIFY_FILTER>();
    // Four DWORDs and the union, whose largest member is 200 UTF-16 units.
    assert_eq!(size, 16 + 400);
    let class = os::class_filter();
    assert_eq!(class.cbSize as usize, size);
    assert_eq!(class.Flags, 0);
    assert_eq!(class.Reserved, 0);
    assert_eq!(class.FilterType, CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE);
    // SAFETY: the class filter was built with this member.
    assert_eq!(unsafe { class.u.DeviceInterface.ClassGuid }, DISPLAY_ADAPTER_INTERFACE);
    assert_eq!(
        format!("{:?}", DISPLAY_ADAPTER_INTERFACE).to_ascii_uppercase(),
        "5B45201D-F2F2-4F3B-85BB-30FF1F953599"
    );
    let handle = os::handle_filter(0x1234);
    assert_eq!(handle.cbSize as usize, size);
    assert_eq!((handle.Flags, handle.Reserved), (0, 0));
    assert_eq!(handle.FilterType, CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE);
    // SAFETY: the handle filter was built with this member.
    assert_eq!(unsafe { handle.u.DeviceHandle.hTarget.0 } as isize, 0x1234);
}

#[test]
fn every_action_means_what_the_brief_says() {
    use HandleNotice::*;
    assert_eq!(os::handle_notice(CM_NOTIFY_ACTION_DEVICEQUERYREMOVE), Some(QueryRemove));
    assert_eq!(os::handle_notice(CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED), Some(QueryRemoveFailed));
    assert_eq!(os::handle_notice(CM_NOTIFY_ACTION_DEVICEREMOVEPENDING), Some(RemovePending));
    assert_eq!(os::handle_notice(CM_NOTIFY_ACTION_DEVICEREMOVECOMPLETE), Some(RemoveComplete));
    for other in [0, 1, 6, 7, 8, 9, 10, -1] {
        assert_eq!(os::handle_notice(CM_NOTIFY_ACTION(other)), None, "action {other}");
    }
    let p = || Some(PATH.to_owned());
    assert_eq!(
        os::class_notice(CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL, p()),
        Some(ClassNotice::Arrival(PATH.to_owned()))
    );
    assert_eq!(
        os::class_notice(CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL, p()),
        Some(ClassNotice::Removal(PATH.to_owned()))
    );
    assert_eq!(os::class_notice(CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL, None), None);
    for other in 2..=10 {
        assert_eq!(os::class_notice(CM_NOTIFY_ACTION(other), p()), None, "action {other}");
    }
}

fn event_bytes(filter_type: i32, link: &str, nul: bool) -> Vec<u8> {
    let mut bytes = vec![0u8; SYMBOLIC_LINK_OFFSET];
    bytes[..4].copy_from_slice(&filter_type.to_le_bytes());
    for unit in link.encode_utf16().chain(nul.then_some(0)) {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

#[test]
fn the_interface_path_is_read_from_the_event_data() {
    // FilterType, Reserved, then the class GUID before the link.
    assert_eq!(SYMBOLIC_LINK_OFFSET, 4 + 4 + 16);
    assert_eq!(os::symbolic_link(&event_bytes(0, PATH, true)), Some(PATH.to_owned()));
    // Never past the end, even without a NUL.
    assert_eq!(os::symbolic_link(&event_bytes(0, "AB", false)), Some("AB".to_owned()));
    let mut odd = event_bytes(0, "AB", false);
    odd.push(0x43);
    assert_eq!(os::symbolic_link(&odd), Some("AB".to_owned()));
    assert_eq!(os::symbolic_link(&event_bytes(1, PATH, true)), None);
    assert_eq!(os::symbolic_link(&event_bytes(0, "", true)), None);
    assert_eq!(os::symbolic_link(&[0, 0]), None);
    assert_eq!(os::symbolic_link(&[0u8; 10]), None);
    assert_eq!(os::symbolic_link(&[]), None);
}

#[test]
fn a_path_is_matched_to_its_instance_id_without_regard_to_case() {
    assert_eq!(
        instance_id_from_interface_path(PATH).as_deref(),
        Some(r"PCI\VEN_10DE&DEV_2757&SUBSYS_138F1D05&REV_A1\4&a1310ff&0&0008")
    );
    assert_eq!(
        instance_id_from_interface_path(r"\??\ROOT#BASICDISPLAY#0000#{5b45201d-f2f2-4f3b-85bb-30ff1f953599}\ref")
            .as_deref(),
        Some(r"ROOT\BASICDISPLAY\0000")
    );
    assert_eq!(instance_id_from_interface_path(r"C:\Windows"), None);
    assert_eq!(instance_id_from_interface_path(r"\\?\#{guid}"), None);
    assert!(same_text("pci#Ven_10de", "PCI#VEN_10DE"));
    assert!(!same_text("PCI#VEN_10DE", "PCI#VEN_10DF"));

    let mut state = WatchState::new(&[ID.to_owned(), r"PCI\VEN_8086&DEV_A7A0\3&11583659&0&10".to_owned()]);
    // By the instance id inside the path, before any path is known.
    assert_eq!(state.find(&PATH.to_ascii_lowercase()), Some(0));
    assert_eq!(state.find(OTHER_PATH), Some(1));
    assert_eq!(state.find(r"\\?\PCI#VEN_1002&DEV_73DF#1#{5b45201d-f2f2-4f3b-85bb-30ff1f953599}"), None);
    // By the known path, whatever its form.
    assert!(state.begin_open(0, 5, r"\\?\SOMETHING#ELSE".to_owned(), 1, 0));
    assert_eq!(state.find(r"\\?\something#else"), Some(0));
}

#[test]
fn the_same_id_is_watched_once() {
    let state = WatchState::new(&[ID.to_owned(), ID.to_ascii_lowercase()]);
    assert_eq!(state.instance_ids(), vec![ID.to_owned()]);
}

#[test]
fn a_stop_that_is_asked_first_tells_stopping_then_gone_once() {
    let mut state = held(3);
    assert_eq!(state.report(), WatchReport { warned: vec![ID.to_owned()], late: vec![] });
    assert_eq!(
        state.on_handle(0, 3, HandleNotice::QueryRemove),
        vec![Step::Tell(AdapterEvent::Stopping, id()), Step::Close(77)]
    );
    assert_eq!(state.report().late, vec![(ID.to_owned(), AWAY_REASON.to_owned())]);
    // Asked twice: the handle is gone already.
    assert_eq!(state.on_handle(0, 3, HandleNotice::QueryRemove), vec![]);
    // Stopping was told: pending and complete only release the registration.
    assert_eq!(state.on_handle(0, 3, HandleNotice::RemovePending), vec![Step::Release(3)]);
    assert_eq!(state.on_handle(0, 3, HandleNotice::RemoveComplete), vec![Step::Release(3)]);
    state.released(3);
    // The class says it went: one Gone; said again, nothing.
    assert_eq!(
        state.on_class(ClassNotice::Removal(PATH.to_owned())),
        vec![Step::Tell(AdapterEvent::Gone, id())]
    );
    assert_eq!(state.on_class(ClassNotice::Removal(PATH.to_owned())), vec![]);
    assert_eq!(state.report().late, vec![(ID.to_owned(), AWAY_REASON.to_owned())]);
    // Back, with the path in another case: Arrived, and the worker opens it.
    assert_eq!(
        state.on_class(ClassNotice::Arrival(PATH.to_ascii_uppercase())),
        vec![Step::Tell(AdapterEvent::Arrived, id()), Step::Reopen { adapter: 0, cancelled: false }]
    );
    // Two removals were said, the second only counted.
    let open = Reopen::Open { instance_id: ID.to_owned(), old: None, removals: 2 };
    assert_eq!(state.prepare_reopen(0), Some(open));
    assert!(state.begin_open(0, 4, PATH.to_owned(), 78, 2));
    assert_eq!(state.finish_open(0, 4), None);
    // A notice of the old registration is passed over.
    assert_eq!(state.on_handle(0, 3, HandleNotice::QueryRemove), vec![]);
    // The next removal is told again.
    assert_eq!(state.on_handle(0, 4, HandleNotice::QueryRemove).len(), 2);
    assert_eq!(state.on_class(ClassNotice::Removal(PATH.to_owned())).len(), 1);
}

#[test]
fn a_removal_without_asking_tells_gone_once_whichever_comes_first() {
    // The handle first, then the class.
    let mut state = held(3);
    assert_eq!(
        state.on_handle(0, 3, HandleNotice::RemoveComplete),
        vec![Step::Close(77), Step::Tell(AdapterEvent::Gone, id()), Step::Release(3)]
    );
    assert_eq!(state.on_handle(0, 3, HandleNotice::RemovePending), vec![Step::Release(3)]);
    assert_eq!(state.on_class(ClassNotice::Removal(PATH.to_owned())), vec![]);

    // The class first, then the handle.
    let mut state = held(3);
    assert_eq!(
        state.on_class(ClassNotice::Removal(PATH.to_owned())),
        vec![Step::Close(77), Step::Release(3), Step::Tell(AdapterEvent::Gone, id())]
    );
    assert_eq!(state.on_handle(0, 3, HandleNotice::RemoveComplete), vec![Step::Release(3)]);

    // Watched only after the fact: the class alone tells it, once.
    let mut state = WatchState::new(&[ID.to_owned()]);
    state.not_opened(0, "access is denied.".to_owned());
    assert_eq!(
        state.on_class(ClassNotice::Removal(PATH.to_owned())),
        vec![Step::Tell(AdapterEvent::Gone, id())]
    );
    assert_eq!(state.on_class(ClassNotice::Removal(PATH.to_owned())), vec![]);
    assert_eq!(state.report().late, vec![(ID.to_owned(), "access is denied.".to_owned())]);
}

/// The interface goes while the worker is still giving its handle to
/// Windows: the handle is not closed under the worker (until 2026-12-02
/// it was, and the registration could be made with a closed handle or
/// with a number that named something else by then). The worker closes
/// it and releases the registration when it is done.
#[test]
fn a_removal_while_the_handle_is_being_registered_leaves_the_handle_to_the_worker() {
    let mut state = WatchState::new(&[ID.to_owned()]);
    assert!(state.begin_open(0, 5, PATH.to_owned(), 77, 0));
    assert!(!state.gone_meanwhile(0, 5));
    // No close and no release now: only the telling.
    assert_eq!(
        state.on_class(ClassNotice::Removal(PATH.to_owned())),
        vec![Step::Tell(AdapterEvent::Gone, id())]
    );
    assert_eq!(state.on_class(ClassNotice::Removal(PATH.to_owned())), vec![], "told once");
    // The worker is done: it gets the handle to close, and is told to
    // release the registration.
    assert!(state.gone_meanwhile(0, 5));
    assert_eq!(state.finish_open(0, 5), Some(77));
    assert!(state.gone_meanwhile(0, 5));
    state.released(5);
    assert!(!state.gone_meanwhile(0, 5), "nothing is held any more");
    assert_eq!(state.finish_open(0, 5), None);
}

/// Brief P47-P, finding 10: the interface goes after the worker opened it
/// and before the worker recorded the handle. No handle was held at that
/// moment, so nothing marked the adapter; the worker then installed a
/// handle to the interface that had gone, the next arrival found the
/// adapter held and opened nothing, and the next stop was never announced.
#[test]
fn a_removal_while_the_interface_is_being_opened_makes_the_next_arrival_open_it_again() {
    let mut state = WatchState::new(&[ID.to_owned()]);
    assert_eq!(state.removals(0), 0);
    let prepared = state.prepare_reopen(0);
    assert_eq!(prepared, Some(Reopen::Open { instance_id: ID.to_owned(), old: None, removals: 0 }));
    // The worker has opened the interface; Windows says it has gone.
    assert_eq!(
        state.on_class(ClassNotice::Removal(PATH.to_owned())),
        vec![Step::Tell(AdapterEvent::Gone, id())]
    );
    assert_eq!(state.removals(0), 1);
    // The worker comes to record its handle: refused, and it closes it.
    assert!(!state.begin_open(0, 5, PATH.to_owned(), 77, 0));
    assert_eq!(state.finish_open(0, 5), None, "nothing was recorded");
    assert!(state.report().warned.is_empty());
    assert_eq!(state.report().late, vec![(ID.to_owned(), AWAY_REASON.to_owned())]);
    // Back: the interface is opened again, and this time held.
    assert_eq!(
        state.on_class(ClassNotice::Arrival(PATH.to_owned())),
        vec![Step::Tell(AdapterEvent::Arrived, id()), Step::Reopen { adapter: 0, cancelled: false }]
    );
    assert_eq!(
        state.prepare_reopen(0),
        Some(Reopen::Open { instance_id: ID.to_owned(), old: None, removals: 1 })
    );
    assert!(state.begin_open(0, 6, PATH.to_owned(), 78, 1));
    assert_eq!(state.finish_open(0, 6), None);
    assert_eq!(state.report().warned, vec![ID.to_owned()]);
    // So the next stop is announced.
    assert_eq!(
        state.on_handle(0, 6, HandleNotice::QueryRemove),
        vec![Step::Tell(AdapterEvent::Stopping, id()), Step::Close(78)]
    );
}

#[test]
fn a_stop_that_did_not_happen_is_cancelled_after_the_reopen() {
    let mut state = held(3);
    state.on_handle(0, 3, HandleNotice::QueryRemove);
    assert_eq!(
        state.on_handle(0, 3, HandleNotice::QueryRemoveFailed),
        vec![Step::Reopen { adapter: 0, cancelled: true }]
    );
    // The worker releases the old registration and opens a new one.
    let open = Reopen::Open { instance_id: ID.to_owned(), old: Some(3), removals: 0 };
    assert_eq!(state.prepare_reopen(0), Some(open));
    assert!(state.begin_open(0, 9, PATH.to_owned(), 80, 0));
    assert_eq!(state.finish_open(0, 9), None);
    assert_eq!(state.cancelled(0), vec![Step::Tell(AdapterEvent::StopCancelled, id())]);
    assert_eq!(state.report().warned, vec![ID.to_owned()]);
    // Held already: nothing to open.
    assert_eq!(state.prepare_reopen(0), Some(Reopen::Held));
    // A failed query on a handle that was never closed cancels only what was told.
    assert_eq!(state.on_handle(0, 9, HandleNotice::QueryRemoveFailed), vec![]);
}

#[test]
fn adapters_the_watch_does_not_know_are_told_without_an_id() {
    let mut state = WatchState::new(&[ID.to_owned()]);
    assert_eq!(
        state.on_class(ClassNotice::Removal(OTHER_PATH.to_owned())),
        vec![Step::Tell(AdapterEvent::Gone, None)]
    );
    assert_eq!(
        state.on_class(ClassNotice::Arrival(OTHER_PATH.to_owned())),
        vec![Step::Tell(AdapterEvent::Arrived, None)]
    );
    assert_eq!(state.on_handle(5, 1, HandleNotice::QueryRemove), vec![]);
}

#[test]
fn a_failed_registration_closes_the_handle_and_says_why() {
    let mut state = WatchState::new(&[ID.to_owned()]);
    assert!(state.begin_open(0, 2, PATH.to_owned(), 77, 0));
    assert_eq!(state.open_failed(0, 2, "no registration.".to_owned()), Some(77));
    assert_eq!(state.report().late, vec![(ID.to_owned(), "no registration.".to_owned())]);
}

#[test]
fn the_end_closes_every_handle_but_one_being_registered() {
    let mut state = WatchState::new(&[ID.to_owned(), "B".to_owned(), "C".to_owned()]);
    assert!(state.begin_open(0, 1, PATH.to_owned(), 10, 0));
    assert_eq!(state.finish_open(0, 1), None);
    assert!(state.begin_open(1, 2, "b".to_owned(), 20, 0));
    assert!(state.enter_handler());
    let (handles, in_handler) = state.end();
    assert_eq!((handles, in_handler), (vec![10], 1));
    // The worker finishes the registration and closes that handle itself.
    assert_eq!(state.finish_open(1, 2), Some(20));
    assert!(!state.begin_open(2, 3, "c".to_owned(), 30, 0));
    assert!(!state.enter_handler());
    assert_eq!(state.prepare_reopen(0), None);
    state.leave_handler();
    assert_eq!(state.end().1, 0);
}

thread_local! {
    static CLOSED: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) };
}

fn record_close(handle: isize) {
    CLOSED.with(|c| c.borrow_mut().push(handle));
}

fn closed() -> Vec<isize> {
    CLOSED.with(|c| c.borrow_mut().drain(..).collect())
}

#[test]
fn a_handler_that_panics_does_not_stop_the_answer_to_windows() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&calls);
    let handler: super::AdapterHandler = Box::new(move |event, id| {
        seen.lock().unwrap().push((event, id.map(str::to_owned)));
        panic!("a handler that panics");
    });
    let (work, jobs) = mpsc::channel();
    let shared = Shared::new(held(3), handler, work, record_close);

    // Query remove: the handler panics, the handle is closed all the same.
    shared.on_handle(0, 3, HandleNotice::QueryRemove);
    assert_eq!(closed(), vec![77]);
    shared.on_handle(0, 3, HandleNotice::RemovePending);
    assert_eq!(jobs.try_recv(), Ok(Work::Release(3)));
    // It is called again for the next event, and nothing counts it as running.
    shared.on_class(ClassNotice::Removal(PATH.to_owned()));
    shared.on_class(ClassNotice::Arrival(PATH.to_owned()));
    assert_eq!(jobs.try_recv(), Ok(Work::Reopen { adapter: 0, cancelled: false }));
    assert_eq!(
        *calls.lock().unwrap(),
        vec![
            (AdapterEvent::Stopping, id()),
            (AdapterEvent::Gone, id()),
            (AdapterEvent::Arrived, id()),
        ]
    );
    assert_eq!(shared.lock().end().1, 0);
    // Once ended, the handler is not called.
    shared.on_class(ClassNotice::Removal(PATH.to_owned()));
    assert_eq!(calls.lock().unwrap().len(), 3);
}
