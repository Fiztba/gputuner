//! `status` in every state, as text and as JSON, and one live test that
//! queries the real service control manager and changes nothing.

use gt_platform::pipe_peer::PipePeer;
use gt_platform::secure_dir;
use gt_platform::{CLI_EXE_NAME, REMOVE_EXE_NAME, SERVICE_EXE_NAME, SERVICE_LOG_NAME, SERVICE_NAME};
use gt_svcctl::{ServiceControl, StartType, State, Status, SvcError};
use serde_json::{json, Value};

use super::super::env::PipeState;
use super::super::install::install;
use super::super::status::{status, Judged, Server, ServiceView};
use super::super::status_json::to_json;
use super::super::status_text::to_text;
use super::super::text::LogTail;
use super::{Machine, NEW_PID, OLD_PID, STRANGER};

#[test]
fn nothing_installed_is_reported_as_such_and_nothing_is_asked_to_change() {
    let machine = Machine::new("statusnone").without_rights();
    let report = status(&machine.env());
    assert_eq!(report.service, ServiceView::NotInstalled);
    assert_eq!(report.pipe.state, PipeState::Free);
    assert_eq!(report.program_folder.check, Judged::Missing);
    assert_eq!(report.data_folder.check, Judged::Missing);
    assert!(report.programs.iter().all(|program| program.check == Judged::Missing));
    assert_eq!(report.log, LogTail::Missing);
    assert!(!report.administrator_rights);
    // Status needs no rights, and no call that changes anything was made.
    assert!(machine.events().is_empty(), "{:?}", machine.events());
    assert!(!machine.program_dir.exists() && !machine.data_dir.exists());

    let text = to_text(&report);
    let expected = format!(
        "GPUTuner service status\n\
         Service GPUTuner2Service: not installed\n  \
         To install it, run 'gputuner service install' from an administrator terminal.\n\
         Safe Mode: not registered\n\
         Pipe \\\\.\\pipe\\GPUTuner2.Service: nothing serves it\n\
         Program folder {}: does not exist\n  \
         gputuner-service.exe: not there\n  \
         gputuner.exe: not there\n  \
         gputuner-remove.exe: not there\n  \
         gputuner-load.exe: not there\n  \
         gputuner-overlay.exe: not there\n  \
         gputuner-window.exe: no window is installed (not a fault: a build may come without \
         one)\n  \
         the window's libraries: none installed (not a fault: only a window that carries .NET \
         has them)\n\
         Start menu shortcut {}: not there\n\
         Installed apps entry {}: not there\n\
         Staging folder {}-staged: none (only 'gputuner service stage' makes one)\n\
         Data folder {}: does not exist\n\
         Service log (service.log): none yet\n",
        machine.program_dir.display(),
        machine.start_menu.dir.join("GPUTuner.lnk").display(),
        super::FAKE_ENTRY_KEY,
        machine.program_dir.display(),
        machine.data_dir.display()
    );
    assert_eq!(text, expected);

    let json = to_json(&report);
    assert_eq!(json["service_name"], SERVICE_NAME);
    assert_eq!(json["installed"], json!(false));
    assert_eq!(json["registration"], Value::Null);
    assert_eq!(json["state"], Value::Null);
    assert_eq!(json["differences"], json!([]));
    assert_eq!(json["registered_for_safe_mode"], json!(false));
    assert_eq!(json["safe_mode_problem"], Value::Null);
    assert_eq!(json["administrator_rights"], json!(false));
    assert_eq!(json["pipe"]["in_use"], json!(false));
    assert_eq!(json["pipe"]["name"], r"\\.\pipe\GPUTuner2.Service");
    assert_eq!(json["program_folder"]["exists"], json!(false));
    assert_eq!(json["program_folder"]["path"], machine.program_dir.display().to_string());
    assert_eq!(json["data_folder"]["exists"], json!(false));
    assert_eq!(json["staging_folder"]["exists"], json!(false));
    assert_eq!(
        json["staging_folder"]["path"],
        format!("{}-staged", machine.program_dir.display())
    );
    assert_eq!(json["programs"][0]["name"], SERVICE_EXE_NAME);
    assert_eq!(json["programs"][1]["exists"], json!(false));
    assert_eq!(json["programs"][2]["name"], REMOVE_EXE_NAME);
    assert_eq!(json["programs"][2]["exists"], json!(false));
    assert_eq!(json["programs"][2]["optional"], json!(false));
    assert_eq!(json["programs"].as_array().unwrap().len(), 6);
    assert_eq!(json["installed_apps_entry"]["key"], super::FAKE_ENTRY_KEY);
    assert_eq!(json["installed_apps_entry"]["exists"], json!(false));
    assert_eq!(json["installed_apps_entry"]["as_install_writes"], Value::Null);
    assert_eq!(json["installed_apps_entry"]["differences"], json!([]));
    assert_eq!(json["installed_apps_entry"]["problem"], Value::Null);
    assert_eq!(json["log"]["exists"], json!(false));
}

/// Every key of a JSON value, at any depth.
fn keys(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, inner) in map {
                out.push(key.clone());
                keys(inner, out);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| keys(item, out)),
        _ => {}
    }
}

#[test]
fn a_finished_install_is_reported_as_running_and_as_install_writes_it() {
    let machine = Machine::new("statusok");
    install(&machine.env()).unwrap();
    // The app's own writer takes a control character out, so the line is
    // put into the file past it: this is a log something else wrote into.
    secure_dir::append_line(&machine.data_dir, SERVICE_LOG_NAME, &machine.trust, 256 * 1024, "x").unwrap();
    std::fs::write(
        machine.data_dir.join(SERVICE_LOG_NAME),
        "2026-11-11T10:00:00Z gputuner-service started \u{7}(version 9.9.9)\n",
    )
    .unwrap();
    machine.events.borrow_mut().clear();

    let report = status(&machine.env());
    assert!(machine.events().is_empty(), "status changed something: {:?}", machine.events());
    match &report.service {
        ServiceView::Installed { status, differences, registration } => {
            assert_eq!(status.state, State::Running);
            assert_eq!(status.process_id, Some(NEW_PID));
            assert_eq!(differences, &Vec::<String>::new());
            assert_eq!(registration.start_type, StartType::Automatic);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(report.pipe.served_by, Some(Server::Service));
    assert_eq!(report.pipe.owner_trusted, Some(true));
    assert_eq!(report.program_folder.check, Judged::Passes);
    assert_eq!(report.data_folder.check, Judged::Passes);
    // The five programs pass; this build had no window, which is no fault.
    assert!(report.programs[..5].iter().all(|program| program.check == Judged::Passes));
    assert_eq!(report.programs[2].name, REMOVE_EXE_NAME);
    assert!(!report.programs[2].optional);
    assert_eq!(report.programs[5].check, Judged::Missing);
    assert!(report.programs[5].optional);
    assert!(report.administrator_rights);

    let text = to_text(&report);
    for part in [
        "Service GPUTuner2Service: installed (shown by Windows as \"GPUTuner Service\")\n",
        &format!("  state: running, process id {NEW_PID}\n"),
        "  start type: automatic\n",
        &format!("  program: \"{}\"\n", machine.program_dir.join(SERVICE_EXE_NAME).display()),
        "  account: LocalSystem\n",
        "  type: own process\n",
        "  failure actions: restart after 5 s, then restart after 30 s, then restart after 300 s; \
         the count starts again after 86400 s without a failure; also when the service stops \
         itself with an error\n",
        "  registration: as install writes it\n",
        &format!("served by process {NEW_PID} (C:\\Somewhere\\program-{NEW_PID}.exe)\n"),
        "  owner: SYSTEM (S-1-5-18)\n",
        "  that process is the installed service\n",
        ": passes the trust check\n  gputuner-service.exe: passes the file check\n  \
         gputuner.exe: passes the file check\n  gputuner-remove.exe: passes the file check\n",
        &format!("Installed apps entry {}: there, as install writes it\n", super::FAKE_ENTRY_KEY),
        "Service log (service.log), its end:\n  2026-11-11T10:00:00Z gputuner-service started \
         ?(version 9.9.9)\n",
    ] {
        assert!(text.contains(part), "{part:?} missing from:\n{text}");
    }
    assert!(!text.contains('\u{7}'));

    let json = to_json(&report);
    assert_eq!(json["installed"], json!(true));
    assert_eq!(json["state"]["state"], "running");
    assert_eq!(json["state"]["process_id"], json!(NEW_PID));
    assert_eq!(json["state"]["exit_code"], "0 (no error)");
    assert_eq!(json["registration"]["start_type"], "automatic");
    assert_eq!(json["registration"]["account"], "LocalSystem");
    assert_eq!(json["registration"]["failure_actions"]["reset_period_s"], json!(86_400));
    assert_eq!(json["registration"]["failure_actions"]["actions"][2], "restart after 300 s");
    assert_eq!(json["registration"]["failure_actions"]["on_error_stop"], json!(true));
    assert_eq!(json["differences"], json!([]));
    assert_eq!(json["pipe"]["server_process_id"], json!(NEW_PID));
    assert_eq!(json["pipe"]["owner_sid"], "S-1-5-18");
    assert_eq!(json["pipe"]["served_by_service"], json!(true));
    assert_eq!(json["program_folder"]["passes_trust_check"], json!(true));
    assert_eq!(json["programs"][0]["passes_file_check"], json!(true));
    assert_eq!(json["programs"][2]["name"], REMOVE_EXE_NAME);
    assert_eq!(json["programs"][2]["passes_file_check"], json!(true));
    assert_eq!(json["installed_apps_entry"]["exists"], json!(true));
    assert_eq!(json["installed_apps_entry"]["as_install_writes"], json!(true));
    assert_eq!(json["log"]["tail"].as_array().unwrap().len(), 1);
    // One object, every name in snake_case.
    let mut names = Vec::new();
    keys(&json, &mut names);
    assert!(names.len() > 40, "{names:?}");
    for name in names {
        let snake = name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        assert!(snake, "{name} is not snake_case");
    }
}

#[test]
fn a_stopped_service_shows_its_exit_code_by_name_and_every_difference() {
    let machine = Machine::new("statusdiff").with_old_install(State::Stopped);
    {
        let mut service = machine.control.service.borrow_mut();
        let (registration, state) = service.as_mut().unwrap();
        registration.binary_path = r"C:\Users\someone\Downloads\gputuner-service.exe".to_owned();
        registration.account = r".\someone".to_owned();
        registration.start_type = StartType::Disabled;
        registration.failure_actions = Some(gt_svcctl::FailureActions::none());
        *state = Status { win32_exit_code: 1066, service_exit_code: 5, ..*state };
    }
    let report = status(&machine.env());
    let text = to_text(&report);
    for part in [
        "  state: stopped; it last ended with service exit code 5 (the sampler stalled)\n",
        "  start type: disabled\n",
        "  failure actions: none\n",
        "  registration: DIFFERS from what install writes:\n",
        r"    - The program path is C:\Users\someone\Downloads\gputuner-service.exe; install writes",
        r"    - The service runs as .\someone; install writes LocalSystem.",
        "    - The start type is disabled; install writes automatic.",
        "    - The failure actions are: none; install writes: restart after 5 s, then restart \
         after 30 s, then restart after 300 s.",
        "    - The failure actions do not apply when the service stops itself with an error",
        "'gputuner service install' from an administrator terminal rewrites it.",
        "nothing serves it",
    ] {
        assert!(text.contains(part), "{part:?} missing from:\n{text}");
    }
    let json = to_json(&report);
    assert_eq!(json["state"]["state"], "stopped");
    assert_eq!(json["state"]["process_id"], Value::Null);
    assert_eq!(json["state"]["win32_exit_code"], json!(1066));
    assert_eq!(json["state"]["service_exit_code"], json!(5));
    assert_eq!(json["state"]["exit_code"], "service exit code 5 (the sampler stalled)");
    assert_eq!(json["registration"]["start_type"], "disabled");
    assert_eq!(json["differences"].as_array().unwrap().len(), 6, "{}", json["differences"]);

    // The other states are named too.
    for (state, word, shown) in [
        (State::StartPending, "start_pending", "start pending, process id 1000 as last reported"),
        (State::StopPending, "stop_pending", "stop pending, process id 1000 as last reported"),
        (State::Paused, "paused", "paused, process id 1000"),
        (State::Other(9), "unknown", "in the unknown state 9, process id 1000 as last reported"),
    ] {
        machine.control.service.borrow_mut().as_mut().unwrap().1 =
            super::status(state, Some(OLD_PID));
        let report = status(&machine.env());
        assert!(to_text(&report).contains(&format!("  state: {shown}\n")), "{}", to_text(&report));
        assert_eq!(to_json(&report)["state"]["state"], word);
    }
}

#[test]
fn a_pipe_served_by_another_process_is_named_with_its_owner() {
    // The service is stopped and something else holds the name.
    let machine = Machine::new("statuspipe").with_old_install(State::Stopped);
    let squatter = PipePeer { owner_sid: STRANGER.to_owned(), server_pid: Some(777) };
    *machine.hooks.pipe.borrow_mut() = Some(PipeState::Served(squatter));
    let report = status(&machine.env());
    assert_eq!(report.pipe.owner_trusted, Some(false));
    assert_eq!(report.pipe.served_by, Some(Server::ServiceStopped));
    let text = to_text(&report);
    for part in [
        "served by process 777 (C:\\Somewhere\\program-777.exe)\n",
        &format!("  owner: {STRANGER} - NOT SYSTEM, Administrators or your own account"),
        "  the installed service is not running: another program serves the pipe\n",
    ] {
        assert!(text.contains(part), "{part:?} missing from:\n{text}");
    }
    let json = to_json(&report);
    assert_eq!(json["pipe"]["in_use"], json!(true));
    assert_eq!(json["pipe"]["owner_trusted"], json!(false));
    assert_eq!(json["pipe"]["server_process_id"], json!(777));
    assert_eq!(json["pipe"]["served_by_service"], json!(false));

    // The service runs, and the pipe is served by a different process.
    let machine = Machine::new("statuspipe2").with_old_install(State::Running);
    let me = machine.token.as_ref().unwrap().user_sid.clone();
    let console = PipePeer { owner_sid: me, server_pid: Some(777) };
    *machine.hooks.pipe.borrow_mut() = Some(PipeState::Served(console.clone()));
    // The machine's caller is an elevated administrator: a pipe of its own
    // account is one that a program without elevation could have put
    // there, and is not trusted.
    let report = status(&machine.env());
    assert_eq!(report.pipe.owner_trusted, Some(false), "an elevated caller trusts no pipe of its own account");
    assert_eq!(report.pipe.owner_is_caller, Some(true));
    assert_eq!(report.pipe.served_by, Some(Server::NotTheService));
    let text = to_text(&report);
    assert!(text.contains("that process is NOT the installed service's process"), "{text}");
    let own = machine.token.as_ref().unwrap().user_sid.clone();
    assert!(
        text.contains(&format!(
            "  owner: {own} (your own account) - NOT trusted from an elevated terminal, where only \
             SYSTEM and Administrators are: this command line refuses the pipe\n"
        )),
        "{text}"
    );
    assert_eq!(to_json(&report)["pipe"]["owner_is_this_account"], json!(true));
    assert_eq!(to_json(&report)["pipe"]["owner_trusted"], json!(false));
    // The same pipe seen without elevation: this user's own development
    // service, and trusted.
    let mut machine = machine;
    machine.token.as_mut().unwrap().is_elevated = false;
    let report = status(&machine.env());
    assert_eq!(report.pipe.owner_trusted, Some(true), "this user's own development service");
    let text = to_text(&report);
    assert!(text.contains(&format!("  owner: {own} (your own account)\n")), "{text}");

    // While the service is starting Windows does not vouch for its process
    // id, so nothing is claimed either way.
    machine.control.service.borrow_mut().as_mut().unwrap().1 =
        super::status(State::StartPending, Some(777));
    let report = status(&machine.env());
    assert_eq!(report.pipe.served_by, Some(Server::Unknown));
    assert!(to_text(&report).contains("could not be found out"), "{}", to_text(&report));
    assert_eq!(to_json(&report)["pipe"]["served_by_service"], Value::Null);

    // A pipe that is there and cannot be looked at.
    *machine.hooks.pipe.borrow_mut() = Some(PipeState::InUse("Access is denied.".to_owned()));
    let report = status(&machine.env());
    assert_eq!(report.pipe.served_by, None);
    assert!(
        to_text(&report).contains("in use; who serves it could not be read (Access is denied.)")
    );
    assert_eq!(to_json(&report)["pipe"]["problem"], "Access is denied.");

    // Nothing is installed and a development service of this user's own
    // serves the pipe: said as it is, and not as a stopped service.
    let machine = Machine::new("statuspipe3");
    *machine.hooks.pipe.borrow_mut() = Some(PipeState::Served(console));
    let report = status(&machine.env());
    assert_eq!(report.service, ServiceView::NotInstalled);
    assert_eq!(report.pipe.served_by, Some(Server::NoService));
    let text = to_text(&report);
    assert!(text.contains("  no service is installed: another program serves the pipe"), "{text}");
    assert!(!text.contains("the installed service is not running"), "{text}");
    assert_eq!(to_json(&report)["pipe"]["served_by_service"], json!(false));
}

#[test]
fn folders_and_programs_that_fail_their_checks_are_reported_and_never_called_repairable() {
    let machine = Machine::new("statusuntrusted").with_old_install(State::Stopped);
    Machine::let_users_write(&machine.data_dir);
    std::fs::hard_link(
        machine.program_dir.join(SERVICE_EXE_NAME),
        machine.source_dir.join("second-name.exe"),
    )
    .unwrap();
    std::fs::remove_file(machine.program_dir.join(CLI_EXE_NAME)).unwrap();
    let report = status(&machine.env());
    assert!(matches!(report.data_folder.check, Judged::Fails(_)), "{:?}", report.data_folder);
    assert!(matches!(report.programs[0].check, Judged::Fails(_)), "{:?}", report.programs);
    assert_eq!(report.programs[1].check, Judged::Missing);
    assert!(matches!(report.log, LogTail::Refused(_)), "{:?}", report.log);
    let text = to_text(&report);
    for part in [
        ": NOT TRUSTED: it can be written by S-1-5-32-545",
        "  gputuner-service.exe: NOT TRUSTED: it has 2 names (hard links)",
        "  gputuner.exe: not there\n",
        "Service log (service.log): not read: the data folder does not pass the trust check\n",
    ] {
        assert!(text.contains(part), "{part:?} missing from:\n{text}");
    }
    assert!(!text.to_lowercase().contains("repair"), "{text}");
    let json = to_json(&report);
    assert_eq!(json["data_folder"]["exists"], json!(true));
    assert_eq!(json["data_folder"]["passes_trust_check"], json!(false));
    assert_eq!(json["programs"][0]["passes_file_check"], json!(false));
    assert_eq!(json["programs"][1]["exists"], json!(false));

    // An untrusted program folder: the programs in it are not looked at.
    let machine = Machine::new("statusuntrusted2").with_old_install(State::Stopped);
    Machine::let_users_write(&machine.program_dir);
    let report = status(&machine.env());
    assert!(matches!(report.programs[0].check, Judged::NotChecked(_)));
    // Folders whose path cannot be worked out.
    let mut env = machine.env();
    env.program_dir = Err("SHGetKnownFolderPath failed with code 0x80070002".to_owned());
    env.data_dir = Err("the folder C:\\ProgramData cannot be used".to_owned());
    let report = status(&env);
    let text = to_text(&report);
    assert!(
        text.contains("Program folder (cannot be located: SHGetKnownFolderPath failed"),
        "{text}"
    );
    assert!(text.contains("could not be compared with what install writes"), "{text}");
    assert_eq!(to_json(&report)["program_folder"]["path"], Value::Null);
}

#[test]
fn a_registration_that_cannot_be_read_is_reported_and_not_mistaken_for_not_installed() {
    let machine = Machine::new("statuserror").with_old_install(State::Running);
    *machine.control.fail.borrow_mut() = Some(("query", SvcError::AccessDenied));
    let report = status(&machine.env());
    assert!(matches!(report.service, ServiceView::Unknown(_)), "{:?}", report.service);
    let text = to_text(&report);
    assert!(
        text.contains("Service GPUTuner2Service: could not be read (Windows refused access"),
        "{text}"
    );
    assert!(!text.contains("not installed"), "{text}");
    let json = to_json(&report);
    assert_eq!(json["installed"], Value::Null);
    assert!(json["query_error"].as_str().unwrap().contains("refused access"));
}

/// The ways out for the live test: the Safe Mode registration is read on
/// this machine; anything that would write panics before it is made.
struct ReadOnlyWaysOut;

impl super::super::env::WaysOut for ReadOnlyWaysOut {
    fn registered_for_safe_mode(&self) -> Result<bool, String> {
        gt_platform::registered_for_safe_mode(SERVICE_NAME).map_err(|e| e.to_string())
    }

    fn register_for_safe_mode(&self) -> Result<(), String> {
        panic!("status must never register anything")
    }

    fn unregister_for_safe_mode(&self) -> Result<(), String> {
        panic!("status must never unregister anything")
    }

    fn remove_own_overrides(&self, _: &std::path::Path) -> crate::ceiling::offline::Removal {
        panic!("status must never remove anything")
    }

    fn put_back_cpu_cap(&self, _: &std::path::Path) -> super::super::env::CapPutBack {
        panic!("status must never write the power plan")
    }

    fn driver_outlook(&self) -> crate::ceiling::reload::unload::Outlook {
        panic!("status never asks the service about a reload")
    }

    fn unload_driver(&self, _: &str) -> crate::ceiling::reload::unload::Unloaded {
        panic!("status must never reload the graphics driver")
    }
}

/// For the live test: any registration of a deletion panics before it is
/// made.
struct NoRestartRegistration;

impl super::super::env::AtRestart for NoRestartRegistration {
    fn delete_at_restart(&self, _: &std::path::Path) -> Result<(), String> {
        panic!("status must never register a deletion")
    }
}

/// For the live test: the entry under "Installed apps" is read on this
/// machine; anything that would write panics before it is made.
struct ReadOnlyInstalledApps;

impl super::super::env::InstalledApps for ReadOnlyInstalledApps {
    fn key_name(&self) -> String {
        super::super::real::RealInstalledApps.key_name()
    }

    fn read(&self) -> Result<Option<Vec<(String, gt_platform::installed_apps::RegData)>>, String> {
        super::super::real::RealInstalledApps.read()
    }

    fn write(&self, _: &gt_platform::installed_apps::UninstallEntry) -> Result<(), String> {
        panic!("status must never write the registry")
    }

    fn remove(&self) -> Result<bool, String> {
        panic!("status must never write the registry")
    }

    fn remove_overlay_start(&self) -> Result<bool, String> {
        panic!("status must never write the registry")
    }
}

/// The one test that asks the real service control manager, and only asks:
/// `status` against this machine. On a machine where the service is not
/// installed (the build machine) it must say so.
#[test]
fn live_status_agrees_with_the_real_service_control_manager_and_changes_nothing() {
    let control = gt_svcctl::Scm::new(SERVICE_NAME);
    let clock = gt_svcctl::SystemClock::new();
    let hooks = super::super::real::RealHooks::machine();
    // Only the read of the Safe Mode registration is real; the rest panics.
    let ways_out = ReadOnlyWaysOut;
    // The Start menu is only looked at: its path, and what stands there.
    let start_menu = super::super::shell_link::RealStartMenu;
    // The entry under "Installed apps" is only read; nothing is registered.
    let at_restart = NoRestartRegistration;
    let installed_apps = ReadOnlyInstalledApps;
    let env = super::super::real::env(
        &control,
        &hooks,
        &ways_out,
        &start_menu,
        &at_restart,
        &installed_apps,
        &clock,
    );
    let report = status(&env);
    let text = to_text(&report);
    eprintln!("{text}");
    // Whether the service is registered for Safe Mode is read without rights.
    let safe_mode = gt_platform::registered_for_safe_mode(SERVICE_NAME);
    assert_eq!(report.safe_mode, safe_mode.map_err(|e| e.to_string()));
    let registered = control.query().expect("querying needs no rights").is_some();
    match &report.service {
        ServiceView::NotInstalled => {
            assert!(!registered);
            assert!(text.contains("Service GPUTuner2Service: not installed"), "{text}");
            assert_eq!(to_json(&report)["installed"], json!(false));
        }
        ServiceView::Installed { .. } => assert!(registered),
        ServiceView::Unknown(reason) => panic!("the registration could not be read: {reason}"),
    }
    // Both paths are worked out without rights, on any machine.
    assert!(report.program_folder.path.is_ok(), "{:?}", report.program_folder.path);
    assert!(report.data_folder.path.is_ok(), "{:?}", report.data_folder.path);
    let program_dir = report.program_folder.path.as_ref().unwrap();
    assert!(program_dir.ends_with("GPUTuner2"), "{program_dir:?}");
    assert_eq!(report.programs.len(), 4);
    assert_eq!(report.programs[0].name, SERVICE_EXE_NAME);
    assert_eq!(report.programs[1].name, CLI_EXE_NAME);
    assert_eq!(report.programs[2].name, REMOVE_EXE_NAME);
    assert_eq!(report.programs[3].name, gt_platform::WINDOW_EXE_NAME);
}
