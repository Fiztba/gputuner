//! Uninstall's put-back of a CPU cap left in the power plan, against the
//! fake machine: settled and said, nothing said without an entry, and each
//! way it does not finish (a write Windows refuses, a journal that was set
//! aside, a data folder that cannot be read) on each of uninstall's three
//! paths: a registered service is put back and uninstall fails; with no
//! service registered, or one marked for deletion, uninstall fails before
//! anything more is removed. Every message gives the way out by hand and
//! promises no service that is not there. The power plan is never touched:
//! the fake [`super::FakeWaysOut`] answers.

use gt_platform::WARNING_PREFIX;
use gt_svcctl::{StartType, State, SvcError};

use super::super::cpu_cap_left::{self, Service};
use super::super::env::{CapFailure, CapPutBack};
use super::super::safe_mode;
use super::super::uninstall::uninstall;
use super::{failure, warnings, Machine, OLD_PID};
use crate::ceiling::offline::Removal;

const PLAN: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";

const PUT_BACK: &str = "a run of the service left a cap behind (written for S-1-5-21-1-2-3-1001), \
                        and it was put back by uninstall: the cap of 3000 MHz was put back in the \
                        power plan 381b4222-f694-41f0-9685-ff5bb260df2e: 3000 MHz -> no cap";

const NOT_PUT_BACK: &str = "a run of the service left a cap of 3000 MHz behind in the power plan \
                            381b4222-f694-41f0-9685-ff5bb260df2e, and it could not be put back by \
                            uninstall: Windows refused";

fn settled(line: &str) -> CapPutBack {
    CapPutBack { lines: vec![line.to_owned()], failure: None }
}

fn not_settled(line: &str, failure: CapFailure) -> CapPutBack {
    CapPutBack { lines: vec![line.to_owned()], failure: Some(failure) }
}

/// The three ways the cap is not settled, each with the engine's line.
fn the_three_failures() -> Vec<(&'static str, CapPutBack)> {
    vec![
        ("refused", not_settled(NOT_PUT_BACK, CapFailure::NotPutBack { plan: PLAN.to_owned() })),
        (
            "setaside",
            not_settled(
                "the cap's journal cannot be used (it is not valid JSON); it was set aside as \
                 cpu-cap-journal.json.corrupt, and what it recorded is not known",
                CapFailure::SetAside {
                    aside: "cpu-cap-journal.json.corrupt".to_owned(),
                    why: "it is not valid JSON".to_owned(),
                },
            ),
        ),
        (
            "unreadable",
            not_settled(
                "the cap's journal cannot be used: the data folder is not trusted",
                CapFailure::Unreadable { why: "the data folder is not trusted".to_owned() },
            ),
        ),
    ]
}

fn position(events: &[String], event: &str) -> usize {
    events.iter().position(|e| e == event).unwrap_or_else(|| panic!("{event}: {events:?}"))
}

/// The way out by hand for `plan` (as `powercfg` takes it), with the
/// engine's setting ids written out here, so that a change of them shows.
fn commands(plan: &str) -> String {
    let subgroup = "54533251-82be-4824-96c1-47b60b740d00";
    let mut lines = Vec::new();
    for setting in [
        "75b0ae3f-bce0-45a7-8c89-c9611c25e100",
        "75b0ae3f-bce0-45a7-8c89-c9611c25e101",
        "75b0ae3f-bce0-45a7-8c89-c9611c25e102",
    ] {
        lines.push(format!("  powercfg /setacvalueindex {plan} {subgroup} {setting} 0"));
        lines.push(format!("  powercfg /setdcvalueindex {plan} {subgroup} {setting} 0"));
    }
    lines.push("  powercfg /setactive SCHEME_CURRENT".to_owned());
    lines.join("\n")
}

fn way_out_head(which: &str) -> String {
    format!(
        "To take the cap out by hand instead, run these from an administrator terminal. They set \
         \"Maximum processor frequency\" of each group of cores in {which} to 0, which means no \
         limit, on mains and on battery (also where somebody else had set a limit), and have \
         Windows take the plan again; a line for a setting this Windows does not have fails and \
         can be ignored:"
    )
}

/// Checks what every message of a cap not settled says, whatever the path:
/// the way out with its commands, and, without a service, nothing of one.
fn says_the_way_out(message: &str, service: Service) {
    assert!(message.contains("\nTo take the cap out by hand instead"), "{message}");
    assert!(message.contains("to 0, which means no limit"), "{message}");
    assert!(message.contains("  powercfg /setdcvalueindex "), "{message}");
    assert!(message.contains("\n  powercfg /setactive SCHEME_CURRENT\n"), "{message}");
    assert!(message.contains("run 'gputuner service uninstall' again"), "{message}");
    if service != Service::PutBack {
        for promise in ["next start", "service puts", "service settles", "service tries", "put back as it was"] {
            assert!(!message.contains(promise), "{promise}: {message}");
        }
    }
}

#[test]
fn an_open_entry_is_settled_after_the_stop_and_before_the_registration_is_deleted() {
    let machine = Machine::new("capback").with_old_install(State::Running);
    *machine.ways_out.cap.borrow_mut() = settled(PUT_BACK);
    let report = uninstall(&machine.env()).unwrap();
    let events = machine.events();
    let put_back = position(&events, "put_back_cpu_cap(GPUTuner2)");
    assert!(position(&events, "request_stop") < put_back, "{events:?}");
    assert!(position(&events, &format!("wait_exit({OLD_PID})")) < put_back, "{events:?}");
    assert!(position(&events, "remove_own_overrides(GPUTuner2)") < put_back, "{events:?}");
    assert!(put_back < position(&events, "delete"), "{events:?}");
    let line = format!("CPU cap in the power plan: {PUT_BACK}");
    assert_eq!(report.lines.iter().filter(|said| **said == line).count(), 1, "{:#?}", report.lines);
    let said = machine.said();
    assert!(said.contains("The GPUTuner service is removed; the installed programs are gone."));
    assert!(!said.contains("may still be in the power plan"), "{said}");
    assert!(machine.control.registration().is_none());
    // A cap put back is what uninstall intends: no warning.
    assert_eq!(warnings(&report.lines), Vec::<Vec<String>>::new());
}

#[test]
fn a_put_back_whose_journal_could_not_be_rewritten_is_complete_and_uninstall_goes_on() {
    // The engine reports two lines and no failure: the plan was read back
    // without the cap; the entry is closed by the next run.
    let machine = Machine::new("capnorewrite").with_old_install(State::Running);
    *machine.ways_out.cap.borrow_mut() = CapPutBack {
        lines: vec![
            PUT_BACK.to_owned(),
            "the cap's journal could not be written after its entry was closed".to_owned(),
        ],
        failure: None,
    };
    let report = uninstall(&machine.env()).unwrap();
    assert!(machine.control.registration().is_none());
    assert!(!machine.program_dir.exists());
    // The put-back is progress; the journal that was not rewritten is the
    // one warning.
    assert!(report.lines.contains(&format!("CPU cap in the power plan: {PUT_BACK}")));
    assert_eq!(
        warnings(&report.lines),
        [[format!(
            "{WARNING_PREFIX}CPU cap in the power plan: the cap's journal could not be written \
             after its entry was closed"
        )]]
    );
}

#[test]
fn nothing_is_said_when_there_is_no_journal_or_no_open_entry() {
    let machine = Machine::new("capnone").with_old_install(State::Running);
    uninstall(&machine.env()).unwrap();
    assert!(machine.events().contains(&"put_back_cpu_cap(GPUTuner2)".to_owned()));
    let said = machine.said();
    assert!(!said.contains("CPU cap"), "{said}");
}

#[test]
fn a_cap_not_settled_while_the_service_is_registered_puts_the_service_back() {
    for (name, cap) in the_three_failures() {
        let machine = Machine::new(&format!("capreg{name}")).with_old_install(State::Running);
        *machine.ways_out.cap.borrow_mut() = cap.clone();
        let (step, message, aftermath) = failure(uninstall(&machine.env()).unwrap_err());
        let failure = cap.failure.as_ref().unwrap();
        assert_eq!(step, cpu_cap_left::STEP, "{name}");
        assert_eq!(message, cpu_cap_left::message(failure, &machine.data_dir, Service::PutBack));
        says_the_way_out(&message, Service::PutBack);
        assert!(message.contains("So the service was not removed: it was put back as it was"), "{message}");
        // Said before the outcome is known, and it reports what went wrong.
        let line = format!("{WARNING_PREFIX}CPU cap in the power plan: {}", cap.lines[0]);
        assert!(machine.hooks.said.borrow().contains(&line), "{}", machine.said());
        let events = machine.events();
        assert!(!events.contains(&"delete".to_owned()), "{name}: {events:?}");
        assert!(!events.contains(&"unregister_for_safe_mode".to_owned()), "{name}: {events:?}");
        // Put back as install puts it back: starts with Windows, and runs.
        let registration = machine.control.registration().unwrap();
        assert_eq!(registration.start_type, StartType::Automatic, "{name}");
        assert_eq!(machine.control.state(), Some(State::Running), "{name}");
        assert!(aftermath.iter().any(|line| line == "Started the service program that is in place."));
        machine.old_build_is_still_installed();
    }
}

/// A machine with an install whose service is not registered, or is marked
/// for deletion (`marked`).
fn without_a_service(name: &str, marked: bool) -> Machine {
    let machine = Machine::new(name).with_old_install(State::Stopped);
    if marked {
        *machine.control.probe.borrow_mut() = Err(SvcError::MarkedForDeletion);
    } else {
        *machine.control.service.borrow_mut() = None;
    }
    machine
}

#[test]
fn a_cap_not_settled_with_no_service_to_put_back_stops_uninstall_before_anything_more_goes() {
    for (marked, service) in [(false, Service::NotRegistered), (true, Service::Marked)] {
        for (name, cap) in the_three_failures() {
            let machine = without_a_service(&format!("capnone{marked}{name}"), marked);
            *machine.ways_out.cap.borrow_mut() = cap.clone();
            let (step, message, aftermath) = failure(uninstall(&machine.env()).unwrap_err());
            let failure = cap.failure.as_ref().unwrap();
            assert_eq!(step, cpu_cap_left::STEP, "{name}");
            assert_eq!(message, cpu_cap_left::message(failure, &machine.data_dir, service));
            says_the_way_out(&message, service);
            assert!(message.contains("uninstall stopped here and removed nothing more"), "{message}");
            assert!(aftermath.is_empty(), "{aftermath:?}");
            // Nothing more was removed: the programs, the Safe Mode
            // registration, the entry and the registration stay.
            let events = machine.events();
            assert!(events.contains(&"put_back_cpu_cap(GPUTuner2)".to_owned()), "{events:?}");
            for gone in ["delete", "unregister_for_safe_mode", "remove_installed_apps_entry"] {
                assert!(!events.contains(&gone.to_owned()), "{name} {gone}: {events:?}");
            }
            assert_eq!(machine.ways_out.registered.get(), Some(true));
            assert!(machine.at_restart.registered.borrow().is_empty());
            machine.old_build_is_still_installed();
            assert_eq!(machine.control.registration().is_some(), marked, "{name}");
            let said = machine.said();
            assert!(!said.contains("The GPUTuner service is removed"), "{said}");
        }
    }
}

#[test]
fn once_the_cap_is_settled_the_next_uninstall_goes_on() {
    for marked in [false, true] {
        let machine = without_a_service(&format!("capagain{marked}"), marked);
        *machine.ways_out.cap.borrow_mut() =
            not_settled(NOT_PUT_BACK, CapFailure::NotPutBack { plan: PLAN.to_owned() });
        uninstall(&machine.env()).unwrap_err();
        // The plan was put right by hand: the next run closes the entry.
        *machine.ways_out.cap.borrow_mut() = settled(PUT_BACK);
        uninstall(&machine.env()).unwrap();
        assert!(!machine.program_dir.exists());
        assert_eq!(machine.ways_out.registered.get(), Some(false));
        assert!(machine.events().contains(&"unregister_for_safe_mode".to_owned()));
    }
}

#[test]
fn the_messages_of_a_write_windows_refused_read_in_full() {
    let failure = CapFailure::NotPutBack { plan: PLAN.to_owned() };
    let machine = Machine::new("captext");
    let cause = format!(
        "Windows did not let GPUTuner's CPU cap be put back in the power plan {PLAN} (see above), \
         so a cap of GPUTuner's may still be in that plan."
    );
    let way_out = format!(
        "{}\n{}\nAfter that the plan no longer holds what GPUTuner wrote, and the next 'gputuner \
         service uninstall' closes the record and goes on.",
        way_out_head(&format!("the power plan {PLAN}")),
        commands(PLAN)
    );
    assert_eq!(
        cpu_cap_left::message(&failure, &machine.data_dir, Service::NotRegistered),
        format!(
            "{cause} So uninstall stopped here and removed nothing more: no service is installed \
             that could put the cap back, and GPUTuner is not shown as removed while a cap of its \
             own may be left. Once the cause is put right, run 'gputuner service uninstall' \
             again.\n{way_out}"
        )
    );
    assert_eq!(
        cpu_cap_left::message(&failure, &machine.data_dir, Service::Marked),
        format!(
            "{cause} So uninstall stopped here and removed nothing more: the service is marked for \
             deletion and cannot be put back, and GPUTuner is not shown as removed while a cap of \
             its own may be left. Once the cause is put right, run 'gputuner service uninstall' \
             again.\n{way_out}"
        )
    );
    assert_eq!(
        cpu_cap_left::message(&failure, &machine.data_dir, Service::PutBack),
        format!(
            "{cause} So the service was not removed: it was put back as it was, and uninstall \
             stopped here. While it is installed the service puts the cap back at its next start; \
             after that start, run 'gputuner service uninstall' again.\n{way_out}"
        )
    );
}

#[test]
fn the_messages_of_a_journal_set_aside_read_in_full() {
    let failure = CapFailure::SetAside {
        aside: "cpu-cap-journal.json.corrupt".to_owned(),
        why: "it is not valid JSON".to_owned(),
    };
    let machine = Machine::new("captext2");
    let cause = format!(
        "The record of GPUTuner's CPU cap, {}, could not be read (it is not valid JSON), so it was \
         set aside as cpu-cap-journal.json.corrupt in the same folder. A cap of GPUTuner's may \
         still be in the power plan, and what the plan held before it is not known.",
        machine.data_dir.join("cpu-cap-journal.json").display()
    );
    let way_out = format!(
        "{}\n{}\nAfter that no cap of GPUTuner's is left in the plan.",
        way_out_head("the active power plan"),
        commands("SCHEME_CURRENT")
    );
    assert_eq!(
        cpu_cap_left::message(&failure, &machine.data_dir, Service::NotRegistered),
        format!(
            "{cause} So uninstall stopped here and removed nothing more: no service is installed \
             that could put the cap back, and GPUTuner is not shown as removed while a cap of its \
             own may be left. Then run 'gputuner service uninstall' again: it finds no record and \
             goes on.\n{way_out}"
        )
    );
    assert_eq!(
        cpu_cap_left::message(&failure, &machine.data_dir, Service::PutBack),
        format!(
            "{cause} So the service was not removed: it was put back as it was, and uninstall \
             stopped here. Then run 'gputuner service uninstall' again: it finds no record and \
             goes on.\n{way_out}"
        )
    );
    // A data folder that fails its check: the cause is named.
    let failure = CapFailure::Unreadable { why: "it can be written by BUILTIN\\Users".to_owned() };
    let message = cpu_cap_left::message(&failure, &machine.data_dir, Service::NotRegistered);
    assert!(
        message.starts_with(&format!(
            "The record of GPUTuner's CPU cap in {} could not be read (it can be written by \
             BUILTIN\\Users), so a cap of GPUTuner's may still be in the power plan.",
            machine.data_dir.display()
        )),
        "{message}"
    );
    assert!(message.contains("An administrator has to put that cause right; then run"), "{message}");
}

#[test]
fn override_values_and_a_cap_left_while_the_service_is_registered_make_one_message() {
    for (name, cap) in the_three_failures() {
        let machine = Machine::new(&format!("capboth{name}")).with_old_install(State::Running);
        *machine.ways_out.cap.borrow_mut() = cap.clone();
        *machine.ways_out.removal.borrow_mut() =
            Removal { lines: vec!["Not deleted: romOverride01.".to_owned()], restart_needed: false, complete: false };
        let (step, message, _) = failure(uninstall(&machine.env()).unwrap_err());
        let failure = cap.failure.as_ref().unwrap();
        assert_eq!(step, safe_mode::STEP_REMOVAL);
        assert!(message.starts_with("GPUTuner's override values were not all removed"), "{message}");
        assert!(message.contains(&cpu_cap_left::cause(failure, &machine.data_dir)), "{message}");
        assert!(message.contains("shows what is in the keys.\nTo take the cap out by hand"), "{message}");
        assert!(message.ends_with(&cpu_cap_left::way_out(failure)), "{message}");
        says_the_way_out(&message, Service::PutBack);
        assert!(machine.control.registration().is_some());
        assert!(!machine.events().contains(&"delete".to_owned()));
    }
}
