//! The lock file after a power failure, and a carried-over file whose write
//! collides with the old service's own.

use std::cell::RefCell;
use std::fs::File;
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::Duration;

use gt_platform::secure_dir::{self, Kind};
use gt_platform::{CLI_EXE_NAME, SERVICE_EXE_NAME};
use gt_svcctl::{Clock, State};

use super::super::env::LOCK_FILE_NAME;
use super::super::install::install;
use super::super::startstop::stop;
use super::super::{folders, Progress};
use super::{FakeClock, Machine};

#[test]
fn a_lock_file_left_by_a_power_failure_is_removed_and_taken_anew() {
    // Windows deletes the lock when its handle closes. After a power
    // failure no handle was closed, and the file is still there.
    let machine = Machine::new("stalelock").with_old_install(State::Running);
    let path = machine.program_dir.join(LOCK_FILE_NAME);
    std::fs::write(&path, b"").unwrap();
    let env = machine.env();

    let lock = folders::take_lock(&env, &machine.program_dir).unwrap();
    // It is a lock again: nobody else gets in, and it cannot be removed.
    assert!(folders::take_lock(&env, &machine.program_dir).is_err());
    assert!(std::fs::remove_file(&path).is_err());
    drop(lock);
    assert!(!path.exists());

    // Every action gets past such a leftover.
    std::fs::write(&path, b"").unwrap();
    stop(&env).unwrap();
    assert!(!path.exists());
    std::fs::write(&path, b"").unwrap();
    install(&env).unwrap();
    assert_eq!(Machine::names_in(&machine.program_dir), [SERVICE_EXE_NAME, CLI_EXE_NAME]);
}

/// The folder a data folder was set aside as, holding a baseline file, and
/// the new data folder next to it.
fn set_aside_with_baseline(machine: &Machine) -> PathBuf {
    let aside = machine.data_dir.with_file_name("GPUTuner2.untrusted-1-0000000000000000");
    assert!(secure_dir::create_protected_dir(&aside, &machine.trust, Kind::Data).unwrap());
    std::fs::write(aside.join("baselines.json"), b"[\"the record\"]").unwrap();
    secure_dir::ensure_dir(&machine.data_dir, &machine.trust, Kind::Data).unwrap();
    aside
}

/// Holds the temporary file a write of `baselines.json` goes through, the
/// way a service that is writing its own baseline at that moment does.
fn hold_temporary_file(machine: &Machine) -> File {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(machine.data_dir.join("baselines.json.tmp"))
        .unwrap()
}

/// A clock whose first pause lets go of a file, as when the other writer
/// has finished by the time the write is tried again.
struct ReleasingClock {
    inner: FakeClock,
    held: RefCell<Option<File>>,
}

impl Clock for ReleasingClock {
    fn now(&self) -> Duration {
        self.inner.now()
    }

    fn sleep(&self, duration: Duration) {
        self.held.borrow_mut().take();
        self.inner.sleep(duration);
    }
}

#[test]
fn a_carried_over_file_whose_write_collides_is_written_again_after_a_pause() {
    let machine = Machine::new("carryretry");
    let aside = set_aside_with_baseline(&machine);
    let clock = ReleasingClock {
        inner: FakeClock::default(),
        held: RefCell::new(Some(hold_temporary_file(&machine))),
    };
    let mut env = machine.env();
    env.clock = &clock;
    let mut progress = Progress::new(env.hooks);
    let mut carried = Vec::new();
    folders::carry_over(&env, &aside, &machine.data_dir, &mut carried, &mut progress).unwrap();
    assert_eq!(carried, ["baselines.json"]);
    assert_eq!(clock.now(), Duration::from_millis(250), "one pause, then the write went through");
    assert_eq!(Machine::names_in(&machine.data_dir), ["baselines.json"]);
    assert_eq!(
        std::fs::read(machine.data_dir.join("baselines.json")).unwrap(),
        b"[\"the record\"]"
    );
    secure_dir::check_file(&machine.data_dir.join("baselines.json"), &machine.trust).unwrap();
    assert!(machine.said().contains("Carried over baselines.json"), "{}", machine.said());
}

#[test]
fn a_carried_over_file_that_cannot_be_written_stops_install_and_says_where_it_still_is() {
    let machine = Machine::new("carryfails");
    let aside = set_aside_with_baseline(&machine);
    let held = hold_temporary_file(&machine);
    let env = machine.env();
    let mut progress = Progress::new(env.hooks);
    let mut carried = Vec::new();
    let message = folders::carry_over(&env, &aside, &machine.data_dir, &mut carried, &mut progress)
        .unwrap_err();
    drop(held);
    assert!(carried.is_empty());
    assert_eq!(machine.clock.now(), Duration::from_millis(500), "three tries, two pauses");
    for part in [
        "baselines.json from",
        &aside.display().to_string(),
        "could not be written to the new data folder",
        "The file is still in the folder that was set aside",
        "copy it into the data folder from an administrator terminal",
    ] {
        assert!(message.contains(part), "{part:?} missing from: {message}");
    }
    // The record itself was not touched.
    assert_eq!(std::fs::read(aside.join("baselines.json")).unwrap(), b"[\"the record\"]");
}
