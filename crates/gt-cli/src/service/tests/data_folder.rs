//! Step 3 of install when the data folder is in the way: an untrusted
//! folder is set aside, only good files from a trusted owner's folder are
//! carried over, and a folder that cannot be set aside stops the install
//! before the service is touched.

use std::os::windows::fs::OpenOptionsExt;

use gt_platform::secure_dir::{self, Kind, Trust};
use gt_platform::WARNING_PREFIX;
use gt_svcctl::State;

use super::super::install::install;
use super::super::{folders, Progress};
use super::{failure, Machine};

#[test]
fn an_untrusted_data_folder_is_set_aside_and_only_good_files_are_carried_over() {
    let machine = Machine::new("aside");
    // A data folder made the plain way and opened to Users: owned by a
    // trusted account, and not trusted. The files in it are still good,
    // except the settings file, which has a second name.
    std::fs::create_dir(&machine.data_dir).unwrap();
    Machine::let_users_write(&machine.data_dir);
    std::fs::write(machine.data_dir.join("baselines.json"), b"[{\"the\":\"record\"}]").unwrap();
    std::fs::write(machine.data_dir.join("settings.json"), b"{\"adapter_rating_mw\":330000}")
        .unwrap();
    std::fs::hard_link(
        machine.data_dir.join("settings.json"),
        machine.source_dir.join("settings-second-name.json"),
    )
    .unwrap();
    std::fs::write(machine.data_dir.join("service.log"), b"old log\n").unwrap();

    install(&machine.env()).unwrap();

    // The new folder passes the check and holds the baseline only.
    secure_dir::check_dir(&machine.data_dir, &machine.trust).unwrap();
    assert_eq!(Machine::names_in(&machine.data_dir), ["baselines.json"]);
    assert_eq!(
        std::fs::read(machine.data_dir.join("baselines.json")).unwrap(),
        b"[{\"the\":\"record\"}]"
    );
    secure_dir::check_file(&machine.data_dir.join("baselines.json"), &machine.trust).unwrap();
    // The old one is next to it under the promised name, complete.
    let parent = machine.data_dir.parent().unwrap();
    let seconds = machine.hooks.now_ms.get() / 1000;
    let prefix = format!("GPUTuner2.untrusted-{seconds}-");
    let aside: Vec<String> =
        Machine::names_in(parent).into_iter().filter(|name| name.starts_with(&prefix)).collect();
    assert_eq!(aside.len(), 1, "{:?}", Machine::names_in(parent));
    assert_eq!(aside[0].len(), prefix.len() + 16, "sixteen unpredictable digits: {aside:?}");
    assert_eq!(
        Machine::names_in(&parent.join(&aside[0])),
        ["baselines.json", "service.log", "settings.json"]
    );
    let said = machine.said();
    for part in [
        &format!("Set aside {}", machine.data_dir.display()),
        "it can be written by S-1-5-32-545",
        "Carried over baselines.json",
        "settings.json (it has 2 names",
    ] {
        assert!(said.contains(part), "{part:?} missing from:\n{said}");
    }
    assert!(!said.contains("Carried over settings.json"), "{said}");
    assert_eq!(machine.control.state(), Some(State::Running));
}

#[test]
fn a_file_in_the_place_of_the_data_folder_is_set_aside_and_nothing_is_carried_over() {
    let machine = Machine::new("asidefile");
    std::fs::write(&machine.data_dir, b"not a folder").unwrap();
    install(&machine.env()).unwrap();
    secure_dir::check_dir(&machine.data_dir, &machine.trust).unwrap();
    assert!(Machine::names_in(&machine.data_dir).is_empty());
    let said = machine.said();
    assert!(said.contains("it is not a plain directory"), "{said}");
    assert!(said.contains("Nothing was carried over"), "{said}");
}

#[test]
fn nothing_is_carried_over_from_a_folder_whose_owner_is_not_trusted() {
    // Under the machine's own rule this test's account is not a trusted
    // owner, so a folder it made stands for one a standard user made.
    let machine = Machine::new("asideowner");
    let aside = machine.data_dir.with_file_name("GPUTuner2.untrusted-1-0000000000000000");
    std::fs::create_dir(&aside).unwrap();
    std::fs::write(aside.join("baselines.json"), b"[\"forged\"]").unwrap();
    secure_dir::ensure_dir(&machine.data_dir, &machine.trust, Kind::Data).unwrap();
    let mut env = machine.env();
    env.trust = Trust::machine();
    let mut progress = Progress::new(env.hooks);
    let mut carried = Vec::new();
    folders::carry_over(&env, &aside, &machine.data_dir, &mut carried, &mut progress).unwrap();
    assert!(carried.is_empty());
    assert!(Machine::names_in(&machine.data_dir).is_empty());
    let said = machine.said();
    let me = machine.token.as_ref().unwrap().user_sid.clone();
    // The service's state stays behind: a warning.
    let refused = format!("{WARNING_PREFIX}Nothing was carried over from {}", aside.display());
    assert!(said.starts_with(&refused), "{said}");
    assert!(said.contains(&format!("it is owned by {me}")), "{said}");
}

#[test]
fn a_data_folder_that_cannot_be_set_aside_stops_install_after_three_attempts() {
    let machine = Machine::new("asidestuck").with_old_install(State::Running);
    Machine::let_users_write(&machine.data_dir);
    // Whoever made the folder keeps a file in it open: Windows then refuses
    // to rename the folder.
    std::fs::write(machine.data_dir.join("held.txt"), b"x").unwrap();
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(machine.data_dir.join("held.txt"))
        .unwrap();
    let (step, message, aftermath) = failure(install(&machine.env()).unwrap_err());
    drop(held);
    assert_eq!(step, "Step 3 (data folder)");
    let me = machine.token.as_ref().unwrap().user_sid.clone();
    for part in [
        "is still not trusted (it can be written by S-1-5-32-545",
        "after 3 attempts to set it aside (the last rename failed: it MoveFileExW failed",
        &format!("It is owned by {me}"),
        "a process of that account may be holding it open",
    ] {
        assert!(message.contains(part), "{part:?} missing from: {message}");
    }
    assert!(!message.to_lowercase().contains("repair"), "{message}");
    // Step 3 comes before the service is touched: nothing to put back.
    assert_eq!(aftermath.len(), 2, "{aftermath:?}");
    assert!(aftermath[0].starts_with("Install stopped before: step 4 (stop the old service)"));
    assert!(aftermath[1].contains("are as they were"), "{aftermath:?}");
    assert_eq!(machine.events(), ["probe"]);
    assert_eq!(machine.control.state(), Some(State::Running));
    assert_eq!(Machine::names_in(&machine.data_dir), ["held.txt"]);
    machine.old_build_is_still_installed();
}
