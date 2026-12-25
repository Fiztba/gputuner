//! The waits around a stop and a start: a service that is found already
//! stopping, a pipe name that is let go of a moment after "stopped", a start
//! Windows refuses while the old process is still ending, and a connection
//! the service drops while install waits for hardware discovery.

use std::time::Duration;

use gt_platform::pipe_peer::PipePeer;
use gt_platform::token::LOCAL_SYSTEM_SID;
use gt_svcctl::{Clock, State};

use super::super::env::PipeState;
use super::super::install::install;
use super::super::startstop::{start, stop};
use super::{failure, Machine, OnStop, NEW_PID, OLD_PID, STRANGER};

/// The pipe as the old service's process still holds it.
fn old_service_pipe() -> PipeState {
    PipeState::Served(PipePeer {
        owner_sid: LOCAL_SYSTEM_SID.to_owned(),
        server_pid: Some(OLD_PID),
    })
}

#[test]
fn a_service_found_stopping_is_waited_for_and_its_pipe_gets_a_moment_to_go() {
    // Something else told the service to stop just before install ran.
    // Windows does not vouch for the process id of a stopping service, so
    // its process cannot be watched; the pipe name is watched instead.
    let machine = Machine::new("foundstopping").with_old_install(State::StopPending);
    machine.control.stops_after(3);
    *machine.hooks.pipe.borrow_mut() = Some(old_service_pipe());
    machine.hooks.pipe_looks_left.set(Some(2));

    install(&machine.env()).unwrap();

    let events = machine.events();
    assert!(!events.contains(&"request_stop".to_owned()), "it was stopping already: {events:?}");
    assert!(!events.iter().any(|e| e.starts_with("wait_exit")), "{events:?}");
    assert!(
        machine.hooks.opened.borrow().is_empty(),
        "a process id that may be stale is not opened"
    );
    let said = machine.said();
    assert!(
        said.contains("is registered and stop pending, process id 1000 as last reported"),
        "{said}"
    );
    assert!(said.contains("The old service has stopped; the pipe name is free."), "{said}");
    assert_eq!(machine.control.running_pid(), Some(NEW_PID));
}

#[test]
fn a_pipe_still_served_after_stopped_is_waited_for_five_seconds_and_no_longer() {
    let machine = Machine::new("pipestays").with_old_install(State::StopPending);
    machine.control.stops_after(3);
    *machine.hooks.pipe.borrow_mut() = Some(old_service_pipe());

    let (step, message, _) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 4 (stop the old service)");
    for part in [
        "The old service has stopped.",
        "is served by process 1000 (C:\\Somewhere\\program-1000.exe) and owned by SYSTEM (S-1-5-18)",
        "install stops here",
    ] {
        assert!(message.contains(part), "{part:?} missing from: {message}");
    }
    // Two pauses until "stopped", then the five seconds for the pipe; the
    // start that is put back afterwards does not wait on this clock.
    assert!(!machine.events().contains(&"create_or_rewrite".to_owned()));

    // The same when the process could not be opened: it gets the moment.
    let machine = Machine::new("pipestays2").with_old_install(State::Running);
    machine.hooks.process_opens.set(false);
    *machine.hooks.pipe.borrow_mut() = Some(old_service_pipe());
    machine.hooks.pipe_looks_left.set(Some(4));
    install(&machine.env()).unwrap();
    assert!(machine
        .said()
        .contains("Stopped the old service (process id 1000); the pipe name is free."));
}

#[test]
fn the_wait_for_the_pipe_is_measured_and_another_process_is_not_waited_for() {
    // Measured on the step alone, through `stop`'s own functions.
    use super::super::stop::{pipe_must_be_free, stop_and_wait};

    let machine = Machine::new("pipewait").with_old_install(State::StopPending);
    machine.control.stops_after(3);
    *machine.hooks.pipe.borrow_mut() = Some(old_service_pipe());
    let env = machine.env();
    let stopped = stop_and_wait(&env).unwrap();
    assert!(stopped.was_active && !stopped.exit_seen);
    assert_eq!(stopped.process_id, None);
    assert_eq!(machine.clock.now(), Duration::from_millis(500));
    assert_eq!(stopped.time_left, Duration::from_millis(29_500));
    pipe_must_be_free(&env, &stopped).unwrap_err();
    assert_eq!(
        machine.clock.now(),
        Duration::from_millis(5_500),
        "five seconds, in quarter seconds"
    );

    // What is left of the step's thirty seconds is the upper bound.
    let short = super::super::stop::Stopped { time_left: Duration::from_millis(600), ..stopped };
    let before = machine.clock.now();
    pipe_must_be_free(&env, &short).unwrap_err();
    assert_eq!(machine.clock.now() - before, Duration::from_millis(600));

    // A pipe known to be served by another process than the one that was
    // stopped is reported at once: waiting cures nothing.
    let machine = Machine::new("pipeother").with_old_install(State::Running);
    machine.hooks.process_opens.set(false);
    let squatter = PipePeer { owner_sid: STRANGER.to_owned(), server_pid: Some(777) };
    *machine.hooks.pipe.borrow_mut() = Some(PipeState::Served(squatter));
    let env = machine.env();
    let stopped = stop_and_wait(&env).unwrap();
    assert_eq!((stopped.process_id, stopped.exit_seen), (Some(OLD_PID), false));
    let before = machine.clock.now();
    let message = pipe_must_be_free(&env, &stopped).unwrap_err();
    assert_eq!(machine.clock.now(), before, "no wait");
    assert!(message.contains("served by process 777"), "{message}");

    // A service that was not running leaves nothing to wait for either.
    let machine = Machine::new("pipeidle").with_old_install(State::Stopped);
    *machine.hooks.pipe.borrow_mut() = Some(old_service_pipe());
    let env = machine.env();
    let stopped = stop_and_wait(&env).unwrap();
    assert!(!stopped.was_active);
    pipe_must_be_free(&env, &stopped).unwrap_err();
    assert_eq!(machine.clock.now(), Duration::ZERO);
}

#[test]
fn a_start_windows_refuses_while_the_old_process_ends_is_tried_again() {
    // "Stopped" was reported, the old process is not gone yet, and Windows
    // answers "already running" to a start. That passes in a moment.
    let machine = Machine::new("startrefused").with_old_install(State::Running);
    machine.hooks.process_opens.set(false);
    machine.control.start_refusals.set(3);
    install(&machine.env()).unwrap();
    let starts = machine.events().iter().filter(|e| e.starts_with("start(")).count();
    assert_eq!(starts, 4, "{:?}", machine.events());
    assert_eq!(machine.control.running_pid(), Some(NEW_PID));

    // It does not pass: five seconds, then a plain message, and the state.
    let machine = Machine::new("startrefused2").with_old_install(State::Stopped);
    machine.control.start_refusals.set(u32::MAX);
    let (step, message, aftermath) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 7 (start and verify)");
    assert!(message.contains("Windows will not start the service yet"), "{message}");
    assert!(message.contains("Nothing ends that process for you"), "{message}");
    assert!(aftermath.join("\n").contains("The service is now stopped"), "{aftermath:?}");

    // `service start` waits the same way and says the same.
    let machine = Machine::new("startrefused3").with_old_install(State::Stopped);
    machine.control.start_refusals.set(2);
    start(&machine.env()).unwrap();
    assert_eq!(machine.events(), ["start", "start", "start"]);
    let machine = Machine::new("startrefused4").with_old_install(State::Stopped);
    machine.control.start_refusals.set(u32::MAX);
    let (_, message, _) = failure(start(&machine.env()).unwrap_err());
    assert!(message.contains("Windows will not start the service yet"), "{message}");
    assert_eq!(machine.clock.now(), Duration::from_secs(5));

    // A service that is starting by itself is not started twice: it is
    // waited for.
    let machine = Machine::new("startpending").with_old_install(State::StartPending);
    machine.control.on_start.set(super::OnStart::Hangs);
    let (_, message, _) = failure(start(&machine.env()).unwrap_err());
    assert_eq!(machine.events(), ["start"]);
    assert!(message.contains("did not reach \"running\" within 60 s"), "{message}");
}

#[test]
fn a_connection_the_service_drops_during_discovery_is_made_again_with_the_same_checks() {
    // The service disconnects its clients when a repeated discovery found
    // more; install connects again, checks the pipe again and asks again.
    let machine = Machine::new("dropped");
    machine.hooks.drops.set(2);
    install(&machine.env()).unwrap();
    assert_eq!(
        machine.events(),
        [
            "probe",
            "create_or_rewrite",
            "register_for_safe_mode",
            "start",
            "connect",
            "hello",
            "connect",
            "connect",
            "gpus",
            "set_failure_actions(3 steps)",
            "write_installed_apps_entry",
        ]
    );

    // A service that keeps dropping the connection fails step 7 at the
    // limit, with the last problem named.
    let machine = Machine::new("dropsforever");
    machine.hooks.drops.set(u32::MAX);
    let (step, message, _) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 7 (start and verify)");
    assert!(message.contains("did not finish finding the hardware within 60 s"), "{message}");
    assert!(message.contains("last problem: the service closed the connection"), "{message}");
    assert!(!machine.events().iter().any(|e| e.starts_with("set_failure_actions")));
}

#[test]
fn stop_waits_out_a_service_that_is_already_stopping_or_still_starting() {
    let machine = Machine::new("stopstopping").with_old_install(State::StopPending);
    machine.control.stops_after(2);
    stop(&machine.env()).unwrap();
    assert!(machine.events().is_empty(), "no second stop request: {:?}", machine.events());
    assert!(machine.said().contains("The GPUTuner service is stopped."), "{}", machine.said());

    // A service that never leaves "stop pending" on its own.
    let machine = Machine::new("stopstuck").with_old_install(State::StopPending);
    let (_, message, _) = failure(stop(&machine.env()).unwrap_err());
    assert!(message.contains("did not stop within 30 s; it is stop pending"), "{message}");
    assert_eq!(machine.clock.now(), Duration::from_secs(30));

    // A stop request the service does not act on: asked once, then the
    // limit, and the process id that Windows vouches for.
    let machine = Machine::new("stopignored").with_old_install(State::Running);
    machine.control.on_stop.set(OnStop::Never);
    let (_, message, _) = failure(stop(&machine.env()).unwrap_err());
    assert_eq!(machine.events(), ["request_stop"]);
    assert!(
        message.contains(&format!("stop pending, process id {OLD_PID} as last reported")),
        "{message}"
    );
}
