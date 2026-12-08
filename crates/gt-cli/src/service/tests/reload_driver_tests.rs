//! `gputuner service uninstall --reload-driver` and `--will-reload`.
//!
//! Against the fake machine: the service's answers come from
//! [`super::FakeWaysOut`] (`outlook`, `unloaded`), so the order of the
//! reload against the stop, the one line or the one warning, and that the
//! rest of uninstall is as without the option, are checked without a pipe.
//! The real implementation's reads and requests (`unload::outlook`,
//! `unload::unload`) are driven by the scripted service of the reload's
//! tests. Nothing here reaches a service, the registry or any hardware.

use gt_core::{OverrideState, OverrideStatus};
use gt_ipc::Method;
use gt_platform::WARNING_PREFIX;
use gt_svcctl::State;
use serde_json::{json, Value};

use super::super::reload_driver::{
    answer, will_reload, CANNOT_TELL, NOTHING_TO_RELOAD, RELOADED, WOULD_RELOAD,
};
use super::super::uninstall::{uninstall_reloading, uninstall_with};
use super::super::Report;
use super::{warnings, Machine, OLD_PID};
use crate::ceiling::reload::script::{reload_answer, under_way, Script};
use crate::ceiling::reload::unload::{outlook, unload, Outlook, Unloaded};
use crate::source::{CliError, Source};
use crate::tune::tests::{example, INTEL, NVIDIA, NVIDIA_LABEL};

/// The outlook of a machine whose driver holds values of this app's.
fn held() -> Outlook {
    Outlook::Reload {
        gpu: NVIDIA.to_owned(),
        label: NVIDIA_LABEL.to_owned(),
        status: OverrideStatus::OnTrial,
    }
}

/// The lines of `report` with the machine's folders replaced by names, so
/// that two machines' reports can be compared.
fn plain(machine: &Machine, report: &Report) -> Vec<String> {
    let programs = machine.program_dir.display().to_string();
    let data = machine.data_dir.display().to_string();
    report
        .lines
        .iter()
        .map(|line| line.replace(&programs, "<programs>").replace(&data, "<data>"))
        .collect()
}

/// Uninstall of an installed, running service without the option: the
/// report and the events, to compare with.
fn without_the_option(name: &str) -> (Vec<String>, Vec<String>) {
    let machine = Machine::new(name).with_old_install(State::Running);
    let report = uninstall_with(&machine.env(), false).unwrap();
    (plain(&machine, &report), machine.events())
}

/// The events without those of the reload's step.
fn without_reload_events(events: &[String]) -> Vec<String> {
    events
        .iter()
        .filter(|event| *event != "driver_outlook" && !event.starts_with("unload_driver("))
        .cloned()
        .collect()
}

fn position(events: &[String], event: &str) -> usize {
    events.iter().position(|e| e == event).unwrap_or_else(|| panic!("{event}: {events:?}"))
}

#[test]
fn with_values_held_the_reload_is_asked_before_the_stop_and_said_in_one_line() {
    let (expected, expected_events) = without_the_option("rdbase");
    let machine = Machine::new("rdheld").with_old_install(State::Running);
    *machine.ways_out.outlook.borrow_mut() = held();
    let report = uninstall_reloading(&machine.env(), false, true).unwrap();
    let events = machine.events();
    let unload = format!("unload_driver({NVIDIA})");
    // Asked while the service still runs: before it is disabled and stopped.
    assert!(position(&events, "driver_outlook") < position(&events, &unload));
    assert!(position(&events, &unload) < position(&events, "set_start_type(disabled)"));
    assert!(position(&events, &unload) < position(&events, "request_stop"));
    assert!(position(&events, &unload) < position(&events, &format!("wait_exit({OLD_PID})")));
    // The rest of uninstall is as without the option, the offline removal
    // of what is left in the key included.
    assert_eq!(without_reload_events(&events), expected_events);
    assert!(events.contains(&"remove_own_overrides(GPUTuner2)".to_owned()));
    let lines = plain(&machine, &report);
    assert!(warnings(&lines).is_empty(), "{lines:?}");
    assert_eq!(lines.iter().filter(|line| line.as_str() == RELOADED).count(), 1);
    let rest: Vec<String> = lines.into_iter().filter(|line| line != RELOADED).collect();
    assert_eq!(rest, expected);
    assert_eq!(
        RELOADED,
        "Reloaded the graphics driver: it holds none of GPUTuner's override values now."
    );
}

#[test]
fn values_that_are_only_written_are_removed_and_a_removal_that_finds_nothing_held_says_nothing() {
    let (expected, expected_events) = without_the_option("rdwbase");
    let machine = Machine::new("rdwritten").with_old_install(State::Running);
    *machine.ways_out.outlook.borrow_mut() = Outlook::RemovalDecides { gpu: NVIDIA.to_owned() };
    *machine.ways_out.unloaded.borrow_mut() = Unloaded::NothingHeld;
    let report = uninstall_reloading(&machine.env(), true, true).unwrap();
    let events = machine.events();
    let unload = format!("unload_driver({NVIDIA})");
    assert!(position(&events, &unload) < position(&events, "request_stop"));
    assert_eq!(without_reload_events(&events), expected_events);
    assert_eq!(plain(&machine, &report), expected);
}

#[test]
fn with_nothing_held_nothing_is_reloaded_and_nothing_is_said() {
    let (expected, expected_events) = without_the_option("rdnbase");
    let machine = Machine::new("rdnothing").with_old_install(State::Running);
    let report = uninstall_reloading(&machine.env(), false, true).unwrap();
    let events = machine.events();
    assert!(events.contains(&"driver_outlook".to_owned()));
    assert!(!events.iter().any(|event| event.starts_with("unload_driver(")), "{events:?}");
    assert_eq!(without_reload_events(&events), expected_events);
    assert_eq!(plain(&machine, &report), expected);
}

/// Uninstall with the option where the service's answers are `outlook`
/// and `unloaded`: it completes as usual, with exactly one warning, which
/// is returned (its lines joined) with the report's other lines.
fn one_warning(name: &str, outlook: Outlook, unloaded: Unloaded) -> (String, Vec<String>) {
    let (expected, _) = without_the_option(&format!("{name}base"));
    let machine = Machine::new(name).with_old_install(State::Running);
    *machine.ways_out.outlook.borrow_mut() = outlook;
    *machine.ways_out.unloaded.borrow_mut() = unloaded;
    let report = uninstall_reloading(&machine.env(), false, true).unwrap();
    let lines = plain(&machine, &report);
    let found = warnings(&lines);
    assert_eq!(found.len(), 1, "{lines:?}");
    let warning = found[0].join("\n");
    assert!(warning.starts_with(WARNING_PREFIX), "{warning}");
    assert!(warning.contains("until Windows restarts"), "{warning}");
    // Said before the stop, and nothing else of uninstall changed: the
    // warning is the report's first line, then the usual ones.
    assert_eq!(lines[..found[0].len()], found[0][..]);
    assert_eq!(lines[found[0].len()..], expected[..]);
    // The service was not removed or stopped any differently.
    assert!(machine.control.registration().is_none());
    (warning, machine.events())
}

#[test]
fn a_service_that_does_not_answer_is_a_warning_and_uninstall_goes_on() {
    let why = "the GPUTuner service is not running";
    let cannot = Outlook::Cannot { why: why.to_owned(), held: false };
    let (warning, events) = one_warning("rdnoanswer", cannot, Unloaded::Reloaded);
    assert_eq!(
        warning,
        format!(
            "{WARNING_PREFIX}The graphics driver was not reloaded: {why}. If it holds GPUTuner's \
             override values, it holds them until Windows restarts."
        )
    );
    assert!(!events.iter().any(|event| event.starts_with("unload_driver(")), "{events:?}");
}

#[test]
fn a_reload_that_cannot_be_done_where_values_are_held_says_they_are_held_until_the_restart() {
    let why = "this machine has 2 NVIDIA GPUs, and the service reloads the graphics driver only \
               where there is exactly one";
    let cannot = Outlook::Cannot { why: why.to_owned(), held: true };
    let (warning, events) = one_warning("rdtwo", cannot, Unloaded::Reloaded);
    assert_eq!(
        warning,
        format!(
            "{WARNING_PREFIX}The graphics driver was not reloaded: {why}. It holds GPUTuner's \
             override values until Windows restarts."
        )
    );
    assert!(!events.iter().any(|event| event.starts_with("unload_driver(")), "{events:?}");
}

#[test]
fn a_refusal_values_still_held_and_a_timeout_are_each_one_warning_with_the_reason() {
    let reasons = [
        "the service refused the removal of the values because this process does not hold its \
         override level: access denied",
        "the service did not carry out the reload (the service refused it: not_available)",
        "after the reload the service reports the override as removal_pending",
        "the reload did not end within 90 s (the service's pipe is not there yet)",
        "Windows answered that it cannot restart the display adapter now and needs a restart of \
         Windows",
    ];
    for (n, why) in reasons.iter().enumerate() {
        let (warning, events) =
            one_warning(&format!("rdnot{n}"), held(), Unloaded::NotDone { why: (*why).to_owned() });
        assert_eq!(
            warning,
            format!(
                "{WARNING_PREFIX}The graphics driver did not let go of GPUTuner's override \
                 values: {why}. It holds them until Windows restarts."
            )
        );
        assert!(events.contains(&format!("unload_driver({NVIDIA})")), "{events:?}");
    }
}

#[test]
fn with_no_service_registered_the_reload_is_still_asked_for_and_its_absence_is_a_warning() {
    let machine = Machine::new("rdunreg");
    *machine.ways_out.outlook.borrow_mut() =
        Outlook::Cannot { why: "the GPUTuner service is not running".to_owned(), held: false };
    let report = uninstall_reloading(&machine.env(), false, true).unwrap();
    let found = warnings(&report.lines);
    assert_eq!(found.len(), 1, "{:?}", report.lines);
    assert!(found[0][0].contains("the GPUTuner service is not running"));
    assert_eq!(report.lines[1], "The service GPUTuner2Service is not registered.");
}

#[test]
fn without_the_option_the_service_is_never_asked() {
    let machine = Machine::new("rdnever").with_old_install(State::Running);
    *machine.ways_out.outlook.borrow_mut() = held();
    uninstall_with(&machine.env(), true).unwrap();
    let events = machine.events();
    assert_eq!(without_reload_events(&events), events);
}

#[test]
fn will_reload_answers_by_its_exit_code_and_changes_nothing() {
    let cases = [
        (held(), WOULD_RELOAD, format!(
            "Uninstall would reload the graphics driver now: it holds GPUTuner's override values \
             on {NVIDIA_LABEL} (on_trial)."
        )),
        (Outlook::Nothing, NOTHING_TO_RELOAD, "Uninstall has nothing to reload: the graphics \
            driver holds none of GPUTuner's override values.".to_owned()),
        (
            Outlook::Cannot { why: "the GPUTuner service is not running".to_owned(), held: false },
            CANNOT_TELL,
            "Uninstall cannot reload the graphics driver now: the GPUTuner service is not running."
                .to_owned(),
        ),
        (Outlook::RemovalDecides { gpu: NVIDIA.to_owned() }, CANNOT_TELL, format!(
            "Uninstall cannot tell now whether it would reload the graphics driver: GPUTuner's \
             override values are written to the driver key of {NVIDIA} (written), and whether \
             the driver has loaded them is known only once they are removed."
        )),
    ];
    for (n, (outlook, code, line)) in cases.into_iter().enumerate() {
        // An installed, running service, read by a terminal without rights.
        let machine =
            Machine::new(&format!("rdwill{n}")).with_old_install(State::Running).without_rights();
        *machine.ways_out.outlook.borrow_mut() = outlook;
        assert_eq!(will_reload(&machine.env()), (code, line));
        // Only the read: no write, stop, delete or reload, and nothing said.
        assert_eq!(machine.events(), ["driver_outlook"]);
        assert!(machine.hooks.said.borrow().is_empty());
        assert!(machine.control.registration().is_some());
        assert!(machine.program_dir.exists());
    }
    assert_eq!((WOULD_RELOAD, NOTHING_TO_RELOAD, CANNOT_TELL), (0, 1, 2));
    assert_eq!(answer(&Outlook::safe_mode()).0, CANNOT_TELL);
}

// The real implementation, against the scripted service.

/// The wire example's state with `status`, a reload under way or not.
fn state(status: OverrideStatus, under: bool) -> OverrideState {
    let mut state = under_way();
    state.status = status;
    if !under {
        state.reload_begun_at_unix_s = None;
    }
    if status == OverrideStatus::None {
        state.own = None;
        state.key_values.clear();
    }
    state
}

/// The wire example's `get_system`: an NVIDIA GPU and an Intel one.
fn system() -> Value {
    example("get_system.response.json")["result"].clone()
}

/// [`system`] with the Intel GPU made a second NVIDIA one.
fn two_nvidia() -> Value {
    let mut system = system();
    system["gpus"][1]["identity"]["vendor"] = json!("nvidia");
    system
}

/// `outlook` on `script`'s connection, outside Safe Mode.
fn read(script: &Script) -> Outlook {
    let source = script.source();
    outlook(false, move || Ok(Box::new(source) as Box<dyn Source>))
}

/// Only reads were sent.
fn only_reads(script: &Script) {
    for (_, method) in script.methods() {
        assert!(matches!(method, Method::GetSystem | Method::GetOverride), "{method:?}");
    }
}

#[test]
fn the_outlook_reads_only_the_nvidia_gpu_and_maps_each_status() {
    use OverrideStatus as S;
    let gpu = NVIDIA.to_owned();
    let reload =
        |status| Outlook::Reload { gpu: gpu.clone(), label: NVIDIA_LABEL.to_owned(), status };
    let expected = [
        (S::OnTrial, Some(reload(S::OnTrial))),
        (S::Kept, Some(reload(S::Kept))),
        (S::RemovalPending, Some(reload(S::RemovalPending))),
        (S::None, Some(Outlook::Nothing)),
        (S::Written, Some(Outlook::RemovalDecides { gpu: gpu.clone() })),
        (S::Unknown, None),
        (S::Ineffective, None),
        (S::Unexpected, None),
        (S::RemovedAtStart, None),
        (S::IdentityChanged, None),
        (S::RemovedInSafeMode, None),
        (S::RemovedExternally, None),
        (S::ReloadFailed, None),
    ];
    for (status, wanted) in expected {
        let script = Script::default();
        script.answer(Method::GetSystem, system());
        script.state(&state(status, false));
        let got = read(&script);
        assert!(script.done(), "{status:?}");
        only_reads(&script);
        // The Intel GPU is not asked about.
        let asked: Vec<Value> = script.0.borrow().calls.iter().map(|(_, _, p)| p.clone()).collect();
        assert!(!asked.contains(&json!({ "gpu": INTEL })), "{asked:?}");
        match wanted {
            Some(wanted) => assert_eq!(got, wanted, "{status:?}"),
            None => {
                assert!(matches!(got, Outlook::Cannot { held: false, .. }), "{status:?}: {got:?}")
            }
        }
    }
}

#[test]
fn the_outlook_cannot_tell_a_reload_under_way_safe_mode_no_service_or_a_failed_read() {
    let script = Script::default();
    script.answer(Method::GetSystem, system());
    script.state(&state(OverrideStatus::RemovalPending, true));
    let Outlook::Cannot { why, held: false } = read(&script) else { panic!() };
    let begun = format!("a reload of the graphics driver on {NVIDIA_LABEL}, begun at ");
    assert!(why.starts_with(&begun), "{why}");
    assert!(why.ends_with(", is still under way"), "{why}");

    // Safe Mode connects to nothing.
    let got = outlook(true, || panic!("Safe Mode connected"));
    assert_eq!(got, Outlook::safe_mode());

    let got = outlook(false, || Err(CliError::ServiceNotRunning));
    assert_eq!(
        got,
        Outlook::Cannot { why: "the GPUTuner service is not running".to_owned(), held: false }
    );

    let script = Script::default();
    script.refuse(Method::GetSystem, "starting", "still finding the hardware");
    let Outlook::Cannot { why, .. } = read(&script) else { panic!() };
    assert!(why.starts_with("the service did not say which GPUs there are ("), "{why}");

    let script = Script::default();
    script.answer(Method::GetSystem, system());
    script.refuse(Method::GetOverride, "internal", "the journal could not be read");
    let Outlook::Cannot { why, .. } = read(&script) else { panic!() };
    let not_given = format!("the service did not give the override's state on {NVIDIA_LABEL} (");
    assert!(why.starts_with(&not_given), "{why}");

    let script = Script::default();
    let mut none = system();
    none["gpus"].as_array_mut().unwrap().remove(0);
    script.answer(Method::GetSystem, none);
    let Outlook::Cannot { why, .. } = read(&script) else { panic!() };
    assert_eq!(
        why,
        "the service finds no NVIDIA GPU, so it cannot say what the graphics driver holds"
    );
}

#[test]
fn two_nvidia_gpus_cannot_be_reloaded_unless_neither_holds_anything() {
    let script = Script::default();
    script.answer(Method::GetSystem, two_nvidia());
    script.state(&state(OverrideStatus::None, false));
    script.state(&state(OverrideStatus::OnTrial, false));
    assert_eq!(
        read(&script),
        Outlook::Cannot {
            why: "this machine has 2 NVIDIA GPUs, and the service reloads the graphics driver \
                  only where there is exactly one"
                .to_owned(),
            held: true,
        }
    );
    let script = Script::default();
    script.answer(Method::GetSystem, two_nvidia());
    script.state(&state(OverrideStatus::None, false));
    script.state(&state(OverrideStatus::None, false));
    assert_eq!(read(&script), Outlook::Nothing);
    assert!(script.done());
}

/// `unload` on `script`, with the script as the world.
fn unload_on(script: &Script) -> Unloaded {
    let source = script.source();
    let mut world = script.clone();
    unload(move || Ok(Box::new(source) as Box<dyn Source>), &mut world, NVIDIA)
}

fn removed(state: &OverrideState) -> Value {
    json!({ "state": state, "left": [] })
}

#[test]
fn unload_removes_reloads_and_waits_as_override_remove_now_does() {
    let script = Script::default();
    script.answer(Method::RemoveOverride, removed(&state(OverrideStatus::RemovalPending, false)));
    script.answer(
        Method::ReloadDriver,
        reload_answer(&state(OverrideStatus::RemovalPending, true), "restarting"),
    );
    // The service drops the connection when the adapter is back; the wait
    // reads the end on a new one.
    script.disconnect(Method::GetOverride).connects().state(&state(OverrideStatus::None, false));
    assert_eq!(unload_on(&script), Unloaded::Reloaded);
    assert!(script.done());
    let gpu = json!({ "gpu": NVIDIA });
    let log = script.0.borrow();
    assert_eq!(log.calls[0], (0, Method::RemoveOverride, gpu.clone()));
    assert_eq!(log.calls[1], (0, Method::ReloadDriver, gpu));
    // The wait's note is the world's to show or not.
    assert_eq!(log.notes.len(), 1);
}

#[test]
fn unload_reloads_nothing_where_the_removal_finds_nothing_held() {
    let script = Script::default();
    script.answer(Method::RemoveOverride, removed(&state(OverrideStatus::None, false)));
    assert_eq!(unload_on(&script), Unloaded::NothingHeld);
    assert_eq!(script.sent(Method::ReloadDriver), Vec::<usize>::new());
}

#[test]
fn unload_says_why_where_the_driver_may_still_hold_the_values() {
    let not_done = |script: &Script| match unload_on(script) {
        Unloaded::NotDone { why } => why,
        other => panic!("{other:?}"),
    };

    let script = Script::default();
    script.answer(Method::RemoveOverride, removed(&state(OverrideStatus::OnTrial, false)));
    assert_eq!(not_done(&script), "the service deleted none of the values (on_trial)");

    let script = Script::default();
    script.refuse(Method::RemoveOverride, "access_denied", "this account does not hold override");
    assert_eq!(
        not_done(&script),
        "the service refused the removal of the values because this process does not hold its \
         override level: this account does not hold override"
    );

    let script = Script::default();
    script.answer(Method::RemoveOverride, removed(&state(OverrideStatus::RemovalPending, false)));
    script.refuse(Method::ReloadDriver, "not_available", "not exactly one NVIDIA GPU answers");
    let why = not_done(&script);
    assert!(why.starts_with("the service did not carry out the reload ("), "{why}");
    assert!(why.contains("not exactly one NVIDIA GPU answers"), "{why}");

    let script = Script::default();
    script.answer(Method::RemoveOverride, removed(&state(OverrideStatus::RemovalPending, false)));
    script.answer(
        Method::ReloadDriver,
        reload_answer(&state(OverrideStatus::RemovalPending, false), "windows_restart_needed"),
    );
    assert!(not_done(&script).starts_with("Windows answered that it cannot restart"));

    let script = Script::default();
    script.answer(Method::RemoveOverride, removed(&state(OverrideStatus::RemovalPending, false)));
    script.answer(
        Method::ReloadDriver,
        reload_answer(&state(OverrideStatus::RemovalPending, true), "restarting"),
    );
    script.state(&state(OverrideStatus::ReloadFailed, false));
    assert_eq!(
        not_done(&script),
        "after the reload the service reports the override as reload_failed"
    );

    // Ninety seconds of a pipe that is not there.
    let script = Script::default();
    script.answer(Method::RemoveOverride, removed(&state(OverrideStatus::RemovalPending, false)));
    script.answer(
        Method::ReloadDriver,
        reload_answer(&state(OverrideStatus::RemovalPending, true), "restarting"),
    );
    script.disconnect(Method::GetOverride).no_pipe(89);
    assert_eq!(
        not_done(&script),
        "the reload did not end within 90 s (the service's pipe is not there yet)"
    );
    assert!(script.done());

    let got = unload(|| Err(CliError::ServiceNotRunning), &mut Script::default(), NVIDIA);
    assert_eq!(got, Unloaded::NotDone { why: "the GPUTuner service is not running".to_owned() });
}
