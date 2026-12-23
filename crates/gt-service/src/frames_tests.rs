use std::sync::atomic::Ordering;

use super::*;
use crate::testing::{wait_for, HandFrames};

const PID: u32 = 4_242;

fn measuring() -> (Arc<HandFrames>, Arc<Frames>) {
    let hand = HandFrames::new();
    let frames = Frames::new(Arc::clone(&hand));
    (hand, frames)
}

#[test]
fn nothing_is_traced_until_somebody_asks_and_soon_after_the_last_leaves() {
    let (hand, frames) = measuring();
    assert_eq!(hand.started.load(Ordering::SeqCst), 0);
    assert_eq!(frames.ask(1, PID, 0, 0).unwrap(), (NewFrames::default(), 0));
    wait_for("the trace", || hand.runs());
    hand.present(PID, 0, 10_000, 4);
    hand.present(PID + 4, 0, 1_000, 400);
    let (new, _) = frames.ask(1, PID, 0, 0).unwrap();
    assert_eq!(new.frames_us, [10_000; 3], "of the program asked about alone");
    // A second client of the same program has every frame as well.
    frames.ask(2, PID, 0, 0).unwrap();
    frames.leave(1);
    hand.present(PID, 40_000, 5_000, 2);
    assert_eq!(frames.ask(2, PID, 0, 0).unwrap().0.frames_us, [5_000]);
    assert!(hand.runs());
    frames.leave(2);
    wait_for("the trace to end", || !hand.runs());
    // And it can begin again.
    frames.ask(3, PID, 0, 0).unwrap();
    wait_for("the next trace", || hand.runs());
    assert_eq!(hand.started.load(Ordering::SeqCst), 2);
    frames.stop(Duration::from_secs(5));
    assert!(!hand.runs(), "a service that stops leaves none behind");
    assert!(frames.ask(3, PID, 0, 0).is_err());
    assert_eq!(hand.ended.load(Ordering::SeqCst), 2);
}

#[test]
fn a_client_that_turns_to_another_program_begins_afresh() {
    let (hand, frames) = measuring();
    frames.ask(1, PID, 0, 0).unwrap();
    wait_for("the trace", || hand.runs());
    hand.present(PID, 0, 10_000, 10);
    assert_eq!(frames.ask(1, PID, 0, 0).unwrap().0.frames_us.len(), 9);
    assert_eq!(frames.ask(1, PID + 4, 1, 9).unwrap().0, NewFrames::default());
    assert_eq!(hand.started.load(Ordering::SeqCst), 1);
    frames.stop(Duration::from_secs(5));
}

#[test]
fn a_client_that_stops_asking_is_not_waited_for() {
    let (hand, frames) = measuring();
    frames.ask(1, PID, 0, 0).unwrap();
    wait_for("the trace", || hand.runs());
    let long_ago = Instant::now().checked_sub(LEASE).expect("the machine runs for longer");
    frames.0.state().watches[0].asked = long_ago;
    wait_for("the trace to end", || !hand.runs());
}

#[test]
fn a_trace_that_cannot_start_is_said_with_its_reason() {
    let (hand, frames) = measuring();
    *hand.refuse.lock().unwrap() = Some("every session is taken (frames test)".into());
    let _ = frames.ask(1, PID, 0, 0);
    wait_for("the reason", || frames.ask(1, PID, 0, 0).is_err());
    let why = frames.ask(1, PID, 0, 0).unwrap_err();
    assert!(why.contains("every session is taken"), "{why}");
    let said = crate::log::capture::containing("frames test");
    assert_eq!(said.len(), 1, "{said:?}");
    frames.stop(Duration::from_secs(5));
}

#[test]
fn a_trace_another_program_ended_is_started_again() {
    let (hand, frames) = measuring();
    hand.lost.store(7, Ordering::SeqCst);
    frames.ask(1, PID, 0, 0).unwrap();
    wait_for("the count of lost events", || frames.ask(1, PID, 0, 0).unwrap().1 == 7);
    hand.cut.store(1, Ordering::SeqCst);
    wait_for("the second trace", || hand.started.load(Ordering::SeqCst) == 2 && hand.runs());
    frames.stop(Duration::from_secs(5));
}
