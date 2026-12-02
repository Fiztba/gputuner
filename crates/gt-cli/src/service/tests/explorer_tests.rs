//! The sentence about File Explorer: said by `status`, `stage` and
//! `install` when the data or staging folder fails the trust check through
//! an allow entry for the caller's own account, and not for another cause.
//!
//! The tests' trust counts their real account as trusted, so the caller is
//! played by another account: the token says the command runs as
//! [`OUTSIDER`], and the folder gets the entry File Explorer would add for
//! that account (`(OI)(CI)` full control).

use gt_platform::secure_dir::{self, Kind};
use gt_svcctl::State;

use super::super::install::install;
use super::super::stage::stage;
use super::super::status::{status, Judged};
use super::super::status_json::to_json;
use super::super::status_text::to_text;
use super::{Machine, OUTSIDER};

/// What File Explorer adds for the account `sid`.
fn explorer_entry(sid: &str) -> String {
    format!("*{sid}:(OI)(CI)F")
}

/// The same machine, seen by a caller whose own account is [`OUTSIDER`].
fn as_stranger(mut machine: Machine) -> Machine {
    machine.token.as_mut().unwrap().user_sid = OUTSIDER.to_owned();
    machine
}

fn staging_of(machine: &Machine) -> std::path::PathBuf {
    let mut name = machine.program_dir.file_name().unwrap().to_os_string();
    name.push("-staged");
    machine.program_dir.with_file_name(name)
}

const EXPLORER: &str = "File Explorer adds one when an administrator opens the folder and chooses \
                        Continue";

#[test]
fn status_names_explorer_for_the_callers_own_entry_and_nothing_for_another_cause() {
    let machine = as_stranger(Machine::new("explorerstatus"));
    secure_dir::ensure_dir(&machine.data_dir, &machine.trust, Kind::Data).unwrap();
    let staging = staging_of(&machine);
    secure_dir::ensure_dir(&staging, &machine.trust, Kind::Data).unwrap();
    Machine::grant(&machine.data_dir, &explorer_entry(OUTSIDER));
    Machine::grant(&staging, &explorer_entry(OUTSIDER));

    let report = status(&machine.env());
    assert!(matches!(report.data_folder.check, Judged::Fails(_)), "{:?}", report.data_folder);
    let own = format!("That entry is for your own account ({OUTSIDER}): {EXPLORER}");
    let data = report.data_folder.likely_cause.clone().unwrap();
    assert!(data.starts_with(&own), "{data}");
    assert!(
        data.ends_with(
            "'gputuner service install' from an administrator terminal puts it right: it sets the \
             folder aside, makes a new one and carries the service's files over."
        ),
        "{data}"
    );
    let staged = report.staging_folder.likely_cause.clone().unwrap();
    assert!(staged.starts_with(&own), "{staged}");
    assert!(
        staged.ends_with(
            "'gputuner service stage' from an administrator terminal puts it right: it sets the \
             folder aside and makes a new one."
        ),
        "{staged}"
    );
    let text = to_text(&report);
    assert!(text.contains(&format!("\n  {data}\n")), "{text}");
    assert!(text.contains(&format!("\n  {staged}\n")), "{text}");
    let json = to_json(&report);
    assert_eq!(json["data_folder"]["likely_cause"], data.as_str());
    assert_eq!(json["staging_folder"]["likely_cause"], staged.as_str());
    assert_eq!(json["program_folder"]["likely_cause"], serde_json::Value::Null);

    // Another account's entry beside the caller's, and the caller's entry
    // seen by another caller: no sentence.
    Machine::let_users_write(&machine.data_dir);
    let mut other = machine.env();
    other.token.as_mut().unwrap().user_sid = super::STRANGER.to_owned();
    let report = status(&machine.env());
    assert!(matches!(report.data_folder.check, Judged::Fails(_)));
    assert_eq!(report.data_folder.likely_cause, None);
    let report = status(&other);
    assert_eq!(report.staging_folder.likely_cause, None);
    assert!(matches!(report.staging_folder.check, Judged::Fails(_)));
    assert!(!to_text(&report).contains("File Explorer"));
}

#[test]
fn stage_names_explorer_when_it_sets_the_callers_folder_aside() {
    let machine = as_stranger(Machine::new("explorerstage"));
    let staging = staging_of(&machine);
    secure_dir::ensure_dir(&staging, &machine.trust, Kind::Data).unwrap();
    Machine::grant(&staging, &explorer_entry(OUTSIDER));
    let staged = stage(&machine.env()).unwrap();
    assert_eq!(staged.set_aside.len(), 1);
    secure_dir::check_dir(&staging, &machine.trust).unwrap();
    let said = machine.said();
    let expected = format!(
        "Set aside {} as {}: it can be written by {OUTSIDER} (rights 0x001f01ff). That entry is \
         for your own account ({OUTSIDER}): {EXPLORER}, and setting the folder aside, as stage \
         does, puts that right. Stage reads and uses nothing in it, and an administrator may \
         delete it.",
        staging.display(),
        staged.set_aside[0].display()
    );
    assert!(said.contains(&expected), "{expected:?} missing from:\n{said}");
}

#[test]
fn install_names_explorer_for_the_callers_own_entry_and_not_for_users() {
    let machine = as_stranger(Machine::new("explorerinstall"));
    secure_dir::ensure_dir(&machine.data_dir, &machine.trust, Kind::Data).unwrap();
    secure_dir::write_file(&machine.data_dir, "baselines.json", &machine.trust, Kind::Data, b"[1]")
        .unwrap();
    Machine::grant(&machine.data_dir, &explorer_entry(OUTSIDER));
    install(&machine.env()).unwrap();
    assert_eq!(machine.control.state(), Some(State::Running));
    let said = machine.said();
    for part in [
        format!(
            "it can be written by {OUTSIDER} (rights 0x001f01ff). That entry is for your own \
             account"
        ),
        format!("{EXPLORER}, and setting the folder aside, as install does, puts that right."),
        "Carried over baselines.json from".to_owned(),
    ] {
        assert!(said.contains(&part), "{part:?} missing from:\n{said}");
    }
    assert_eq!(std::fs::read(machine.data_dir.join("baselines.json")).unwrap(), b"[1]");

    // The same caller, with the data folder opened to Users instead.
    let machine = as_stranger(Machine::new("explorerusers"));
    secure_dir::ensure_dir(&machine.data_dir, &machine.trust, Kind::Data).unwrap();
    Machine::let_users_write(&machine.data_dir);
    install(&machine.env()).unwrap();
    let said = machine.said();
    assert!(said.contains("it can be written by S-1-5-32-545"), "{said}");
    assert!(!said.contains("File Explorer"), "{said}");
}
