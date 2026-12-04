//! `override image` without a file: the service reads the firmware image
//! from the driver. Against a fake source that answers with the examples in
//! `schemas/`; nothing here reaches a service, a vendor library or any
//! hardware.

use std::cell::Cell;

use gt_core::ImageSource;

use super::tests::{clean_state, example_state};
use super::*;
use crate::source::CliError;
use crate::tune::tests::{example, Answer, Fake, NVIDIA, NVIDIA_LABEL};
use crate::{failure_code, open_checked, pipe, Command};

fn read_command() -> Override {
    Override { action: Action::ReadImage, gpu: None }
}

/// The example's answer to `read_firmware_image`, with `read` as given.
fn read_answer(read: bool) -> Value {
    let mut result = example("read_firmware_image.response.json")["result"].clone();
    result["read"] = Value::Bool(read);
    result
}

fn reading(read: bool) -> Fake {
    let mut fake = Fake::one_gpu();
    fake.answer(Method::ReadFirmwareImage, Answer::Result(read_answer(read)));
    fake
}

#[test]
fn a_read_prints_its_line_then_what_a_file_that_was_taken_prints() {
    let mut fake = reading(true);
    let text = run(&mut fake, &read_command(), false).unwrap();
    assert_eq!(fake.methods(), [Method::GetSystem, Method::ReadFirmwareImage]);
    assert_eq!(fake.calls[1].1, json!({ "gpu": NVIDIA }));
    let state: OverrideState =
        serde_json::from_value(read_answer(true)["state"].clone()).unwrap();
    assert_eq!(state.image.as_ref().unwrap().source, ImageSource::Driver);
    let taken = text::taken(false, NVIDIA_LABEL, &state);
    assert_eq!(text, format!("Read from the driver: 262148 bytes.\n{taken}"));
    assert!(text.contains(", read from the driver, kept in the data folder\n"), "{text}");

    let mut fake = reading(false);
    let text = run(&mut fake, &read_command(), false).unwrap();
    assert!(
        text.starts_with(
            "A firmware image is already held; nothing was read.\nThe firmware image was taken"
        ),
        "{text}"
    );
}

#[test]
fn json_gives_the_state_as_for_a_file_and_whether_it_read() {
    let mut fake = reading(true);
    let text = run(&mut fake, &read_command(), true).unwrap();
    let out: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(out["gpus"], json!([read_answer(true)["state"]]));
    assert_eq!(out["read"], json!(true));
    let keys: Vec<&String> = out.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["gpus", "read"]);
}

#[test]
fn a_refusal_is_not_read_with_the_services_sentence_and_exit_code_1() {
    let why = "the GPU's driver key \
               holds override values (romOverride00), and the driver's copy of the image carries \
               what it loaded from them. Remove the values and restart Windows, then ask again; or \
               the image can be given as a file";
    for code in ["not_available", "invalid_params", "unavailable"] {
        let mut fake = Fake::one_gpu();
        fake.refuse(Method::ReadFirmwareImage, code, why);
        let error = run(&mut fake, &read_command(), false).unwrap_err();
        assert_eq!(error.to_string(), format!("Not read: {why}"), "{code}");
        assert_eq!(failure_code(&error), 1, "{code}");
    }
}

#[test]
fn access_denied_is_the_override_commands_sentence_with_exit_code_3() {
    let mut fake = Fake::one_gpu();
    fake.refuse(Method::ReadFirmwareImage, "access_denied", "this client holds `tune`");
    let error = run(&mut fake, &read_command(), false).unwrap_err();
    assert!(
        matches!(&error, CliError::OverrideNeedsElevation { command: IMAGE_COMMAND, said: Some(_) }),
        "{error:?}"
    );
    assert_eq!(failure_code(&error), 3);
    assert!(error.to_string().contains("(the service said: this client holds `tune`)"));

    // From a terminal that is not elevated: refused before connecting, with
    // the same sentence and code as `override image <file>`.
    let read = Command::Override(read_command());
    let opened = open_checked(
        false,
        &read,
        || Some(false),
        |_| panic!("nothing may be connected"),
        || panic!("no engine may be started"),
    );
    let Err(error) = opened else { panic!("an unelevated terminal was let through") };
    let file = CliError::OverrideNeedsElevation { command: IMAGE_COMMAND, said: None };
    assert_eq!(error.to_string(), file.to_string());
    assert_eq!(failure_code(&error), 3);
}

#[test]
fn the_read_goes_to_the_service_alone_and_never_falls_back() {
    let read = Command::Override(read_command());
    let level = Cell::new(None);
    let opened = open_checked(
        false,
        &read,
        || Some(true),
        |asked| {
            level.set(Some(asked));
            Err(CliError::ServiceNotRunning)
        },
        || panic!("the in-process engine must not take over"),
    );
    assert!(matches!(opened, Err(CliError::OverrideNeedsService { command: IMAGE_COMMAND })));
    assert_eq!(level.get(), Some(pipe::Level::Impersonation));
    // --direct has no read: the in-process engine is not started for it.
    let opened = open_checked(
        true,
        &read,
        || panic!("--direct needs no rights"),
        |_| panic!("the service must not be asked"),
        || panic!("no engine may be started for the read"),
    );
    assert!(matches!(opened, Err(CliError::OverrideNeedsService { command: IMAGE_COMMAND })));
}

#[test]
fn an_older_service_and_a_lost_connection_are_said() {
    let mut fake = Fake::one_gpu();
    fake.refuse(Method::ReadFirmwareImage, "unknown_method", "unknown method");
    let error = run(&mut fake, &read_command(), false).unwrap_err();
    let text = error.to_string();
    for part in [
        "an older version than this program",
        "does not know 'read_firmware_image'",
        "cannot read the firmware image from the driver",
        "gputuner override image <file>",
    ] {
        assert!(text.contains(part), "{part:?} missing from: {text}");
    }
    assert_eq!(failure_code(&error), 1);
    let mut fake = Fake::one_gpu();
    fake.answer(Method::ReadFirmwareImage, Answer::Pipe("the pipe broke"));
    let error = run(&mut fake, &read_command(), false).unwrap_err();
    assert!(error.to_string().contains("Whether the firmware image was read is not known"));
}

#[test]
fn the_state_says_whether_a_read_is_possible_where_no_image_is_held() {
    let mut none = clean_state();
    none.image = None;
    none.image_read = gt_core::ImageRead::possible();
    let mut out = String::new();
    text::state_lines(&mut out, "g0", &none);
    assert!(
        out.contains(
            "  read from the driver: possible: 'gputuner override image' from an administrator \
             terminal asks the service to read it\n"
        ),
        "{out}"
    );
    none.image_read = gt_core::ImageRead::not_possible("the key holds values");
    let mut out = String::new();
    text::state_lines(&mut out, "g0", &none);
    assert!(out.contains("  read from the driver: not possible now: the key holds values\n"));
    // Where an image is held, nothing more is said about a read.
    let mut out = String::new();
    text::state_lines(&mut out, "g0", &example_state());
    assert!(!out.contains("read from the driver"), "{out}");
}
