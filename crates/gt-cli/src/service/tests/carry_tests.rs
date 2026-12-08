//! Step 3 of install with a data folder that fails the trust check and
//! holds every kind of state file: what passes its own check arrives in the
//! new folder byte for byte, what does not is named and left, and what is
//! not state stays behind.
//!
//! A file a non-elevated program planted is owned by that program's
//! account. Making a file owned by another account takes privileges these
//! tests do not have, so a planted file is modelled, as in the other tests
//! of carrying over, by what else fails the same file check: a file that
//! another account may write (an entry of its own, or one it inherited
//! from the folder, as a file made in the folder by such a program gets),
//! a file with a second name, and a file over its cap.

use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;

use gt_core::{GpuId, PciIds};
use gt_engine::ceiling::files::{image_file_name, record_file_name};
use gt_engine::ceiling::journal::journal_file_name;
use gt_platform::secure_dir::{self, Kind};
use gt_platform::WARNING_PREFIX;
use gt_svcctl::{Clock, State};

use super::super::install::install;
use super::super::{folders, Progress};
use super::{warnings, Machine, OUTSIDER};

fn model(device_id: u16, full: bool) -> PciIds {
    PciIds {
        vendor_id: 0x10de,
        device_id,
        subsystem_vendor_id: full.then_some(0x1043),
        subsystem_device_id: full.then_some(0x1bd3),
        revision_id: full.then_some(0xa1),
    }
}

/// What a genuine file of `name` holds in these tests.
fn contents(name: &str) -> Vec<u8> {
    if name.ends_with(".rom") {
        (0..4096u32).map(|i| (i * 7 % 251) as u8).collect()
    } else {
        format!("{{\"genuine\":\"{name}\"}}").into_bytes()
    }
}

/// The folder the data folder was set aside as.
fn aside_of(machine: &Machine) -> PathBuf {
    let parent = machine.data_dir.parent().unwrap();
    let prefix = format!("GPUTuner2.untrusted-{}-", machine.hooks.now_ms.get() / 1000);
    let found: Vec<String> =
        Machine::names_in(parent).into_iter().filter(|name| name.starts_with(&prefix)).collect();
    assert_eq!(found.len(), 1, "{:?}", Machine::names_in(parent));
    parent.join(&found[0])
}

#[test]
fn every_state_file_that_passes_is_carried_byte_for_byte_and_the_others_are_named_and_left() {
    let machine = Machine::new("carryall");
    let dir = machine.data_dir.clone();
    secure_dir::ensure_dir(&dir, &machine.trust, Kind::Data).unwrap();
    let write = |name: &str, bytes: &[u8]| {
        secure_dir::write_file(&dir, name, &machine.trust, Kind::Data, bytes).unwrap();
    };

    // Genuine: written as the service writes them, each with a protected
    // list of its own.
    let override_a = journal_file_name(&GpuId::new("pci-10de-2860-0100"));
    let image_a = image_file_name(&model(0x2860, true));
    let record_a = record_file_name(&model(0x2860, true));
    let genuine: Vec<String> = [
        "baselines.json",
        "settings.json",
        "tuning-journal.json",
        "confirmed-writes.json",
        "start-apply.json",
        "budget.json",
    ]
    .iter()
    .map(|name| (*name).to_owned())
    .chain([override_a, image_a, record_a])
    .collect();
    for name in &genuine {
        write(name, &contents(name));
    }

    // Fail their own check, each in its own way.
    write("profiles.json", &contents("profiles.json"));
    Machine::grant(&dir.join("profiles.json"), &format!("*{OUTSIDER}:M"));
    let override_b = journal_file_name(&GpuId::new("pci-10de-2204-0000"));
    write(&override_b, &contents(&override_b));
    std::fs::hard_link(dir.join(&override_b), machine.source_dir.join("second-name.json")).unwrap();
    let record_b = record_file_name(&model(0x2204, false));
    write(&record_b, &vec![b' '; 16 * 1024 + 1]);

    // The folder gets another account's entry that every new file in it
    // inherits, as File Explorer's does; the files above keep their lists.
    Machine::grant(&dir, &format!("*{OUTSIDER}:(OI)(CI)F"));
    // Made in the folder the plain way since: it inherits that entry.
    std::fs::write(dir.join("cpu-cap-journal.json"), contents("cpu-cap-journal.json")).unwrap();

    // Not state.
    let not_state = [
        "firmware-10DE-1111-xxxx-xxxx-xx.rom",
        "override-a b.json",
        "saved-overrides-1794000000123.json",
        "service.log",
        "service.log.1",
        "settings.json.corrupt",
        "settings.json.tmp",
    ];
    for name in not_state {
        std::fs::write(dir.join(name), b"not state").unwrap();
    }
    std::fs::create_dir(dir.join("ceiling")).unwrap();
    std::fs::create_dir(dir.join("proofs.json")).unwrap();
    let before = Machine::names_in(&dir);

    install(&machine.env()).unwrap();
    assert_eq!(machine.control.state(), Some(State::Running));

    // The new folder: every genuine file, byte for byte, passing the file
    // check, and nothing else.
    secure_dir::check_dir(&dir, &machine.trust).unwrap();
    let mut expected = genuine.clone();
    expected.sort();
    assert_eq!(Machine::names_in(&dir), expected);
    for name in &genuine {
        assert_eq!(std::fs::read(dir.join(name)).unwrap(), contents(name), "{name}");
        secure_dir::check_file(&dir.join(name), &machine.trust).unwrap();
    }

    // The folder set aside holds what it held, untouched.
    let aside = aside_of(&machine);
    assert_eq!(Machine::names_in(&aside), before);
    for name in &genuine {
        assert_eq!(std::fs::read(aside.join(name)).unwrap(), contents(name), "{name}");
    }

    let said = machine.said();
    let shown = |name: &str| aside.join(name).display().to_string();
    let mut parts: Vec<String> = genuine
        .iter()
        .map(|name| format!("Carried over {name} from {}.", aside.display()))
        .collect();
    parts.extend([
        format!(
            "Set aside {} as {}: it can be written by {OUTSIDER}",
            dir.display(),
            aside.display()
        ),
        // A state file that is not carried over is a warning: the service
        // starts without it.
        format!(
            "\n{WARNING_PREFIX}Not carried over: {} (it can be written by {OUTSIDER}",
            shown("profiles.json")
        ),
        format!(
            "\n{WARNING_PREFIX}Not carried over: {} (it can be written by {OUTSIDER}",
            shown("cpu-cap-journal.json")
        ),
        format!("\n{WARNING_PREFIX}Not carried over: {} (it has 2 names", shown(&override_b)),
        format!(
            "\n{WARNING_PREFIX}Not carried over: {} (it is larger than the 16384 bytes accepted).",
            shown(&record_b)
        ),
        format!(
            "Left in {}, because the service does not keep its state in them: ceiling, \
             firmware-10DE-1111-xxxx-xxxx-xx.rom, override-a b.json, proofs.json, \
             saved-overrides-1794000000123.json, service.log, service.log.1, \
             settings.json.corrupt, settings.json.tmp.",
            aside.display()
        ),
    ]);
    for part in &parts {
        assert!(said.contains(part.as_str()), "{part:?} missing from:\n{said}");
    }
    for name in ["profiles.json", "cpu-cap-journal.json", &override_b, &record_b] {
        assert!(!said.contains(&format!("Carried over {name} ")), "{name}: {said}");
    }
    // Those four are the only warnings: what was carried, setting the
    // folder aside and what is not state are what install intends.
    let found = warnings(&machine.hooks.said.borrow());
    assert_eq!(found.len(), 4, "{found:#?}");
    // Another account's entry is not the caller's: no word of Explorer.
    assert!(!said.contains("File Explorer"), "{said}");
    // The baseline is carried first, as before.
    let first = said.find("Carried over ").unwrap();
    assert!(said[first..].starts_with("Carried over baselines.json"), "{said}");
}

#[test]
fn a_per_gpu_file_that_cannot_be_written_to_the_new_folder_stops_install_with_the_sentence() {
    let machine = Machine::new("carrystops");
    let name = journal_file_name(&GpuId::new("pci-10de-2860-0100"));
    let aside = machine.data_dir.with_file_name("GPUTuner2.untrusted-1-0000000000000000");
    secure_dir::ensure_dir(&aside, &machine.trust, Kind::Data).unwrap();
    secure_dir::write_file(&aside, &name, &machine.trust, Kind::Data, b"{\"journal\":1}").unwrap();
    secure_dir::ensure_dir(&machine.data_dir, &machine.trust, Kind::Data).unwrap();
    // The old service holds the temporary file the write goes through, the
    // whole time.
    let held = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(machine.data_dir.join(format!("{name}.tmp")))
        .unwrap();
    let env = machine.env();
    let mut progress = Progress::new(env.hooks);
    let mut carried = Vec::new();
    let message = folders::carry_over(&env, &aside, &machine.data_dir, &mut carried, &mut progress)
        .unwrap_err();
    drop(held);
    assert!(carried.is_empty());
    assert_eq!(machine.clock.now(), std::time::Duration::from_millis(500), "three tries");
    for part in [
        format!("{name} from {}", aside.display()),
        "could not be written to the new data folder".to_owned(),
        "The file is still in the folder that was set aside".to_owned(),
        "copy it into the data folder from an administrator terminal".to_owned(),
    ] {
        assert!(message.contains(&part), "{part:?} missing from: {message}");
    }
    assert_eq!(std::fs::read(aside.join(&name)).unwrap(), b"{\"journal\":1}");
}

/// With a service registered, a data folder that fails the trust check is
/// set aside before that service is stopped, and its files are carried
/// over only after: a running service writes the same files into the new
/// folder, and what it wrote is newer and is not replaced.
#[test]
fn over_a_running_service_the_files_are_carried_over_only_after_the_stop() {
    let machine = Machine::new("carrylate").with_old_install(State::Running);
    let dir = machine.data_dir.clone();
    let journal = contents("tuning-journal.json");
    for name in ["tuning-journal.json", "profiles.json"] {
        secure_dir::write_file(&dir, name, &machine.trust, Kind::Data, &contents(name)).unwrap();
    }
    Machine::grant(&dir, &format!("*{OUTSIDER}:(OI)(CI)F"));
    // The old service, as it stops, writes what it holds in memory into
    // the folder it finds: the new one.
    let (new_dir, trust) = (dir.clone(), machine.trust.clone());
    *machine.control.during_stop.borrow_mut() = Some(Box::new(move || {
        secure_dir::write_file(&new_dir, "profiles.json", &trust, Kind::Data, b"{\"newer\":true}").unwrap();
    }));

    install(&machine.env()).unwrap();

    let said = machine.hooks.said.borrow().clone();
    let at = |part: &str| {
        said.iter().position(|line| line.contains(part)).unwrap_or_else(|| panic!("{part:?} not said: {said:?}"))
    };
    let aside = at("Set aside ");
    let waits = at("The service's files are carried over from what was set aside once the old service has stopped");
    let stopped = at("Stopped the old service");
    let carried = at("Carried over tuning-journal.json");
    assert!(aside < waits && waits < stopped && stopped < carried, "{said:?}");
    secure_dir::check_dir(&dir, &machine.trust).unwrap();
    assert_eq!(std::fs::read(dir.join("tuning-journal.json")).unwrap(), journal, "carried over");
    // What the service wrote as it stopped is newer, and stays.
    assert_eq!(std::fs::read(dir.join("profiles.json")).unwrap(), b"{\"newer\":true}");
    let kept = at("the new data folder already holds profiles.json: the service wrote it after the folder was set aside");
    assert!(stopped < kept, "{said:?}");
    assert_eq!(machine.control.state(), Some(State::Running));
}
