//! When the service removes itself, on folders under the system temp
//! directory. Nothing is started, and no service is touched.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use gt_platform::SERVICE_EXE_NAME;

use super::*;
use crate::testing::temp_dir;

/// A program folder with the service program and `others` in it.
fn folder(name: &str, others: &[&str]) -> (PathBuf, PathBuf) {
    let dir = temp_dir(name);
    std::fs::create_dir_all(&dir).unwrap();
    for file in others.iter().chain(&[SERVICE_EXE_NAME]) {
        std::fs::write(dir.join(file), b"x").unwrap();
    }
    let own = dir.join(SERVICE_EXE_NAME);
    (dir, own)
}

#[test]
fn any_one_of_the_three_programs_is_enough_to_stay() {
    assert_eq!(PEOPLES_PROGRAMS, ["gputuner-window.exe", "gputuner.exe", "gputuner-remove.exe"]);
    for name in PEOPLES_PROGRAMS {
        let (dir, own) = folder("left-behind-one", &[name]);
        assert_eq!(look_in(&dir, &own), Found::Here, "{name}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn the_service_program_alone_or_with_files_nobody_starts_is_left_behind() {
    for others in [&[][..], &["gputuner-load.exe", "gputuner-overlay.exe", "license.txt"][..]] {
        let (dir, own) = folder("left-behind-alone", others);
        assert_eq!(look_in(&dir, &own), Found::Gone, "{others:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_program_that_runs_from_elsewhere_never_counts_as_left_behind() {
    // A build started from its own folder, whatever the program folder holds.
    let (dir, _) = folder("left-behind-installed", &[]);
    let (other, own) = folder("left-behind-elsewhere", &[]);
    assert_eq!(look_in(&dir, &own), Found::CannotTell);
    // A program folder that is not there, or a file without a folder.
    assert_eq!(look_in(&dir.join("none"), &own), Found::CannotTell);
    assert_eq!(look_in(&dir, Path::new("")), Found::CannotTell);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&other);
}

#[test]
fn two_looks_in_a_row_are_needed_and_a_failed_removal_waits_for_two_more() {
    let mut decision = Decision::default();
    let looks = [
        (Found::Gone, false),
        (Found::Here, false),
        (Found::Gone, false),
        (Found::CannotTell, false),
        (Found::Gone, false),
        (Found::Gone, true),
        (Found::Gone, false),
        (Found::Gone, true),
    ];
    for (at, (found, due)) in looks.into_iter().enumerate() {
        assert_eq!(decision.take(found), due, "look {at}");
    }
    assert_eq!(LOOK_EVERY, Duration::from_secs(600));
}

#[test]
fn the_watch_removes_once_it_is_due_and_ends_with_the_service() {
    let stop = Stop::new();
    let looks = Cell::new(0);
    let removals = Cell::new(0);
    let look = || {
        looks.set(looks.get() + 1);
        Found::Gone
    };
    let remove = || {
        removals.set(removals.get() + 1);
        stop.request();
    };
    watch(&stop, Duration::from_millis(1), look, remove);
    assert_eq!((looks.get(), removals.get()), (2, 1));

    // A service that stops first looks at nothing.
    let stop = Stop::new();
    stop.request();
    watch(&stop, Duration::ZERO, || panic!("looked"), || panic!("removed"));
}

#[test]
fn the_removal_looks_again_and_touches_nothing_where_a_program_is_there() {
    for found in [Found::Here, Found::CannotTell] {
        let said = RefCell::new(Vec::new());
        let code = remove(found, |_| panic!("uninstalled"), &|line| said.borrow_mut().push(line.to_owned()));
        assert_eq!(code, 1);
        assert_eq!(
            *said.borrow(),
            ["nothing was removed: GPUTuner's other programs are there, or it cannot be told"]
        );
    }
}

#[test]
fn uninstalls_lines_and_exit_code_go_to_the_log() {
    let said = RefCell::new(Vec::new());
    let uninstall = |say: &dyn Fn(&str)| {
        say("The service has stopped.");
        3
    };
    assert_eq!(remove(Found::Gone, uninstall, &|line| said.borrow_mut().push(line.to_owned())), 3);
    assert_eq!(*said.borrow(), ["removal: The service has stopped.", "removal: ended with exit code 3"]);
}
