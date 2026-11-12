//! What the checks find out before anything is changed: a pipe name that a
//! process other than the service already holds.

use gt_platform::pipe_peer::PipePeer;
use gt_platform::token::LOCAL_SYSTEM_SID;
use gt_platform::{CLI_EXE_NAME, SERVICE_EXE_NAME};
use gt_svcctl::{StartType, State};

use super::super::env::PipeState;
use super::super::install::install;
use super::{failure, Machine, NEW_PID, OLD_PID, STRANGER};

fn served_by(owner: &str, pid: u32) -> PipeState {
    PipeState::Served(PipePeer { owner_sid: owner.to_owned(), server_pid: Some(pid) })
}

#[test]
fn a_first_install_stops_at_the_checks_when_another_program_serves_the_pipe() {
    // A 'gputuner-service --console' of this user's own, left running.
    let machine = Machine::new("earlypipe");
    let me = machine.token.as_ref().unwrap().user_sid.clone();
    *machine.hooks.pipe.borrow_mut() = Some(served_by(&me, 777));

    let (step, message, aftermath) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 1 (checks)");
    for part in [
        "is served by process 777 (C:\\Somewhere\\program-777.exe)",
        &format!("owned by {me}"),
        "End that process (a 'gputuner-service --console' left running, for example)",
        "Nothing was changed.",
    ] {
        assert!(message.contains(part), "{part:?} missing from: {message}");
    }
    assert!(aftermath.is_empty());
    // Asked and looked, and nothing else: no folder was made.
    assert_eq!(machine.events(), ["probe"]);
    assert!(machine.hooks.said.borrow().is_empty());
    assert!(!machine.program_dir.exists() && !machine.data_dir.exists());

    // A pipe that is there and cannot be looked at stops it the same way.
    *machine.hooks.pipe.borrow_mut() = Some(PipeState::InUse("Access is denied.".to_owned()));
    let (step, message, _) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 1 (checks)");
    assert!(message.contains("who serves it could not be read (Access is denied.)"), "{message}");
    assert!(!machine.program_dir.exists());
}

#[test]
fn an_upgrade_is_not_begun_while_another_process_holds_the_pipe_name() {
    // The service is stopped and something else has the name.
    let machine = Machine::new("earlypipe2").with_old_install(State::Stopped);
    *machine.hooks.pipe.borrow_mut() = Some(served_by(STRANGER, 777));
    let (step, message, _) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 1 (checks)");
    assert!(message.contains(STRANGER) && message.contains("Nothing was changed."), "{message}");
    // Not disabled, its failure actions not cleared, its programs as they were.
    assert_eq!(machine.events(), ["probe"]);
    let registration = machine.control.registration().unwrap();
    assert_eq!(registration.start_type, StartType::Automatic);
    assert_eq!(registration.failure_actions.unwrap().actions.len(), 3);
    assert_eq!(Machine::names_in(&machine.program_dir), [SERVICE_EXE_NAME, CLI_EXE_NAME]);

    // The service runs, and the pipe is served by another process than its
    // own: stopping the service would not free the name.
    let machine = Machine::new("earlypipe3").with_old_install(State::Running);
    *machine.hooks.pipe.borrow_mut() = Some(served_by(LOCAL_SYSTEM_SID, 777));
    let (step, _, _) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 1 (checks)");
    assert_eq!(machine.events(), ["probe"]);
    assert_eq!(machine.control.state(), Some(State::Running));
}

#[test]
fn the_services_own_pipe_and_a_pipe_nobody_can_name_yet_do_not_stop_the_checks() {
    // Served by the running service itself, as the fake pipe is unless a
    // test says otherwise: the ordinary upgrade.
    let machine = Machine::new("earlypipe4").with_old_install(State::Running);
    assert_eq!(
        super::super::env::Hooks::pipe(&machine.hooks),
        served_by(LOCAL_SYSTEM_SID, OLD_PID)
    );
    install(&machine.env()).unwrap();
    assert_eq!(machine.control.running_pid(), Some(NEW_PID));

    // The service runs and Windows does not name the pipe's server, or the
    // pipe cannot be looked at: nothing can be said yet, and step 4 decides
    // once the service has stopped.
    for (name, state) in [
        (
            "earlypipe5",
            PipeState::Served(PipePeer { owner_sid: STRANGER.into(), server_pid: None }),
        ),
        ("earlypipe6", PipeState::InUse("All pipe instances are busy.".to_owned())),
    ] {
        let machine = Machine::new(name).with_old_install(State::Running);
        *machine.hooks.pipe.borrow_mut() = Some(state);
        let (step, _, aftermath) = failure(install(&machine.env()).unwrap_err());
        assert_eq!(step, "Step 4 (stop the old service)", "{name}");
        // The old service was put back and runs again.
        assert_eq!(machine.control.state(), Some(State::Running), "{name}");
        assert!(aftermath.join("\n").contains("Put back: the failure actions"), "{aftermath:?}");
    }
}
