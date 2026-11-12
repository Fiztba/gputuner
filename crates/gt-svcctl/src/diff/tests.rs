//! Tests of the comparison with what install writes.

use std::path::PathBuf;

use crate::model::{Desired, FailureAction, FailureActions, Registration, StartType};

fn desired() -> Desired {
    Desired {
        name: "ExampleService".into(),
        display_name: "Example Service".into(),
        description: "An example.".into(),
        program: PathBuf::from(r"C:\Program Files\Example\example-service.exe"),
    }
}

/// The failure actions the contract's step 8 describes.
fn wanted_actions() -> FailureActions {
    FailureActions {
        reset_period_s: 86_400,
        actions: vec![
            FailureAction::Restart { delay_ms: 5_000 },
            FailureAction::Restart { delay_ms: 30_000 },
            FailureAction::Restart { delay_ms: 300_000 },
        ],
        command: None,
        reboot_message: None,
        on_error_stop: Some(true),
    }
}

/// The differences of `change` applied to what install writes.
fn differences_after(change: impl FnOnce(&mut Registration)) -> Vec<String> {
    let desired = desired();
    let mut registration = desired.registration();
    change(&mut registration);
    registration.differences(&desired)
}

/// Exactly one difference, which mentions every one of `words`.
fn assert_one(differences: &[String], words: &[&str]) {
    assert_eq!(differences.len(), 1, "{differences:?}");
    for word in words {
        assert!(differences[0].contains(word), "{:?} lacks {word:?}", differences[0]);
    }
    assert!(differences[0].ends_with('.'), "{:?}", differences[0]);
}

#[test]
fn what_install_writes_has_no_differences() {
    assert_eq!(differences_after(|_| {}), Vec::<String>::new());
}

#[test]
fn what_install_writes_is_the_contracts_step_six() {
    let registration = desired().registration();
    assert_eq!(registration.service_type, 0x10);
    assert!(registration.own_process);
    assert_eq!(registration.start_type, StartType::Automatic);
    assert_eq!(registration.delayed_start, Some(false));
    assert_eq!(registration.error_control, 1);
    assert_eq!(registration.account, "LocalSystem");
    assert_eq!(registration.binary_path, r#""C:\Program Files\Example\example-service.exe""#);
    assert!(registration.load_order_group.is_empty());
    assert!(registration.dependencies.is_empty());
    assert_eq!(registration.trigger_count, Some(0));
    assert_eq!(registration.display_name, "Example Service");
    assert_eq!(registration.description.as_deref(), Some("An example."));
    assert_eq!(registration.failure_actions, Some(FailureActions::none()));
}

#[test]
fn a_path_that_is_not_exactly_the_quoted_path_differs() {
    let unquoted = r"C:\Program Files\Example\example-service.exe";
    assert_one(
        &differences_after(|r| r.binary_path = unquoted.into()),
        &["program path", unquoted, r#""C:\Program Files\Example\example-service.exe""#],
    );
    // Arguments after the quoted path.
    assert_one(
        &differences_after(|r| r.binary_path.push_str(" --console")),
        &["program path", "--console"],
    );
    // Another program.
    assert_one(
        &differences_after(|r| r.binary_path = r#""C:\Users\someone\build\svc.exe""#.into()),
        &["program path", "someone"],
    );
    // The comparison is exact: another case is another string.
    assert_one(
        &differences_after(|r| r.binary_path = r.binary_path.to_lowercase()),
        &["program path"],
    );
}

#[test]
fn an_account_other_than_local_system_differs() {
    assert_one(
        &differences_after(|r| r.account = r"NT AUTHORITY\LocalService".into()),
        &["runs as", r"NT AUTHORITY\LocalService", "LocalSystem"],
    );
    assert_one(&differences_after(|r| r.account = String::new()), &["no account"]);
    assert!(differences_after(|r| r.account = "localsystem".into()).is_empty());
}

#[test]
fn a_type_other_than_own_process_differs() {
    let shared = differences_after(|r| {
        r.service_type = 0x20;
        r.own_process = false;
    });
    assert_one(&shared, &["process of its own", "0x20"]);
    let interactive = differences_after(|r| r.service_type = 0x110);
    assert_one(&interactive, &["service type", "0x110", "0x10"]);
}

#[test]
fn start_type_and_delayed_start_differ() {
    assert_one(
        &differences_after(|r| r.start_type = StartType::Disabled),
        &["start type", "disabled", "automatic"],
    );
    assert_one(&differences_after(|r| r.start_type = StartType::Manual), &["manual"]);
    assert_one(&differences_after(|r| r.delayed_start = Some(true)), &["delayed"]);
    assert_one(&differences_after(|r| r.delayed_start = None), &["delayed", "could not be read"]);
}

#[test]
fn error_control_dependencies_group_and_triggers_differ() {
    assert_one(&differences_after(|r| r.error_control = 0), &["error control", "0", "normal"]);
    assert_one(
        &differences_after(|r| r.dependencies = vec!["Tcpip".into(), "+NetworkProvider".into()]),
        &["depends on", "Tcpip, +NetworkProvider"],
    );
    assert_one(
        &differences_after(|r| r.load_order_group = "Video".into()),
        &["load-order group", "Video"],
    );
    assert_one(&differences_after(|r| r.trigger_count = Some(1)), &["1 trigger;"]);
    assert_one(&differences_after(|r| r.trigger_count = Some(3)), &["3 triggers"]);
    assert_one(&differences_after(|r| r.trigger_count = None), &["triggers", "could not be read"]);
}

#[test]
fn display_name_and_description_differ() {
    assert_one(
        &differences_after(|r| r.display_name = "Something Else".into()),
        &["display name", "Something Else", "Example Service"],
    );
    assert_one(&differences_after(|r| r.description = None), &["no description"]);
    assert_one(
        &differences_after(|r| r.description = Some("Old text.".into())),
        &["description", "Old text."],
    );
}

#[test]
fn a_failure_command_or_reboot_message_differs() {
    let with_command = differences_after(|r| {
        r.failure_actions = Some(FailureActions {
            command: Some(r"C:\Temp\run.cmd".into()),
            ..FailureActions::none()
        });
    });
    assert_one(&with_command, &["failure command", r"C:\Temp\run.cmd"]);
    let with_message = differences_after(|r| {
        r.failure_actions =
            Some(FailureActions { reboot_message: Some("bye".into()), ..FailureActions::none() });
    });
    assert_one(&with_message, &["reboot message", "bye"]);
    assert_one(
        &differences_after(|r| r.failure_actions = None),
        &["failure actions", "could not be read"],
    );
}

#[test]
fn the_failure_steps_are_not_a_registration_difference() {
    // Install sets them last; they are compared by FailureActions::differences.
    assert!(differences_after(|r| r.failure_actions = Some(wanted_actions())).is_empty());
}

#[test]
fn every_difference_is_listed_at_once() {
    let all = differences_after(|r| {
        r.binary_path = r"C:\x.exe".into();
        r.account = r".\someone".into();
        r.service_type = 0x20;
        r.own_process = false;
        r.start_type = StartType::Manual;
        r.delayed_start = Some(true);
        r.error_control = 2;
        r.dependencies = vec!["a".into()];
        r.load_order_group = "g".into();
        r.trigger_count = Some(2);
        r.display_name = "n".into();
        r.description = None;
        r.failure_actions = Some(FailureActions {
            command: Some("c".into()),
            reboot_message: Some("m".into()),
            ..FailureActions::none()
        });
    });
    assert_eq!(all.len(), 13, "{all:#?}");
}

#[test]
fn equal_failure_actions_have_no_differences() {
    assert!(wanted_actions().differences(&wanted_actions()).is_empty());
    assert!(FailureActions::none().differences(&FailureActions::none()).is_empty());
}

#[test]
fn missing_failure_actions_differ_from_the_wanted_ones() {
    let differences = FailureActions::none().differences(&wanted_actions());
    assert_eq!(differences.len(), 3, "{differences:#?}");
    assert!(differences[0].contains("are: none"), "{differences:?}");
    assert!(differences[0].contains("restart after 5 s, then restart after 30 s"));
    assert!(differences[0].contains("restart after 300 s"));
    assert!(differences[1].contains("86400"), "{differences:?}");
    assert!(differences[2].contains("do not apply"), "{differences:?}");
}

#[test]
fn other_steps_differ() {
    let mut actual = wanted_actions();
    actual.actions[2] = FailureAction::RunCommand { delay_ms: 1_000 };
    let differences = actual.differences(&wanted_actions());
    assert_one(&differences, &["run the failure command after 1 s", "restart after 300 s"]);

    let mut reboot = wanted_actions();
    reboot.actions = vec![FailureAction::Reboot { delay_ms: 60_000 }];
    assert_one(&reboot.differences(&wanted_actions()), &["restart Windows after 60 s"]);
}

#[test]
fn the_reset_period_matters_only_with_steps() {
    let mut actual = wanted_actions();
    actual.reset_period_s = 60;
    assert_one(&actual.differences(&wanted_actions()), &["60 s", "86400 s"]);

    // Without steps on either side a left-over period means nothing.
    let leftover = FailureActions { reset_period_s: 60, ..FailureActions::none() };
    assert!(leftover.differences(&FailureActions::none()).is_empty());
}

#[test]
fn the_error_stop_setting_is_compared_only_when_wanted() {
    let mut actual = wanted_actions();
    actual.on_error_stop = Some(false);
    assert_one(&actual.differences(&wanted_actions()), &["do not apply"]);

    actual.on_error_stop = None;
    assert_one(&actual.differences(&wanted_actions()), &["could not be read"]);

    let mut applies = FailureActions::none();
    applies.on_error_stop = Some(true);
    assert_one(&applies.differences(&FailureActions::none()), &["also apply"]);

    // A request that does not say which leaves the setting out.
    let mut unspecified = wanted_actions();
    unspecified.on_error_stop = None;
    assert!(actual.differences(&unspecified).is_empty());
}

#[test]
fn a_stored_command_is_left_to_the_registration_comparison() {
    let mut actual = wanted_actions();
    actual.command = Some("c".into());
    actual.reboot_message = Some("m".into());
    assert!(actual.differences(&wanted_actions()).is_empty());
}
