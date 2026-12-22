//! Tests of the `profile` commands against a fake source that answers with
//! the examples in `schemas/`: what is shown as text and as JSON, what is
//! sent, which profile and which GPU a name means, and what each refusal
//! says. Nothing here reaches a service or any hardware.

use super::*;
use crate::tune::tests::{example, Answer, Fake, INTEL, NVIDIA, NVIDIA_LABEL};

const QUIET: &str = "p-3f9a1c0e5b7d2a41";
const COOLER: &str = "p-9c2e77a0d4415b66";
const INTEL_LABEL: &str = "pci-8086-a788-0002 (Intel(R) UHD Graphics)";

pub(super) fn result(name: &str) -> Value {
    example(name)["result"].clone()
}

fn params(name: &str) -> Value {
    example(name)["params"].clone()
}

/// The examples' two profiles.
pub(super) fn profiles() -> Vec<Value> {
    result("list_profiles.response.json")["profiles"].as_array().unwrap().clone()
}

/// Answers the profile methods with their examples. What is applied to
/// every GPU is the examples' profile `Quiet`.
pub(super) fn with_profiles(mut fake: Fake, profiles: Vec<Value>) -> Fake {
    fake.answer(Method::ListProfiles, Answer::Result(json!({ "profiles": profiles })));
    fake.answer(Method::PutProfile, Answer::Result(result("put_profile.response.json")));
    fake.answer(Method::DeleteProfile, Answer::Result(result("delete_profile.response.json")));
    fake.answer(Method::Keep, Answer::Result(result("keep.response.json")));
    fake.answer(Method::Apply, Answer::Result(result("apply_profile.response.json")));
    let state = result("apply_profile.response.json")["state"].clone();
    fake.answer(Method::GetTuningState, Answer::Result(json!({ "state": state })));
    fake
}

/// One GPU, the examples' NVIDIA, with the examples' profiles.
pub(super) fn one_gpu() -> Fake {
    with_profiles(Fake::one_gpu(), profiles())
}

/// Two GPUs. Besides the examples' profiles, one called `QUIET` for the
/// Intel GPU's model and `Spare` for a model this machine does not have.
/// Nothing is applied to the Intel GPU, whose state cannot be read.
fn two_gpus() -> Fake {
    let system = result("get_system.response.json");
    let mut list = profiles();
    let mut intel = list[0].clone();
    intel["id"] = json!("p-00000000000000a1");
    intel["name"] = json!("QUIET");
    intel["gpu_model"] = system["gpus"][1]["identity"]["pci"].clone();
    intel["state"] = json!("untested");
    intel["automatic"] = json!({ "mains": false, "battery": false });
    let mut spare = list[1].clone();
    spare["id"] = json!("p-00000000000000b2");
    spare["name"] = json!("Spare");
    spare["gpu_model"] = json!({
        "vendor_id": 0x1002, "device_id": 0x73df, "subsystem_vendor_id": 0x1462,
        "subsystem_device_id": 0x3980, "revision_id": 0xc1,
    });
    spare["state"] = json!("suspect");
    spare["state_detail"] = json!("its last start-up apply did not end in an orderly way");
    list.push(intel);
    list.push(spare);
    let mut fake = with_profiles(Fake::two_to_tune(), list);
    let unknown = json!({ "state": {
        "gpu": INTEL, "status": "unknown", "applied": null, "before": null,
        "applied_at_unix_s": null, "source": null,
        "last_incident": { "at_unix_s": 1, "kind": "unknown_at_start", "detail": "not looked at" },
    } });
    fake.for_gpu.insert((Method::GetTuningState, INTEL.to_owned()), unknown);
    fake
}

pub(super) fn command(action: Action, gpu: Option<&str>) -> ProfileCommand {
    ProfileCommand { action, gpu: gpu.map(str::to_owned) }
}

pub(super) fn text(fake: &mut Fake, action: Action, gpu: Option<&str>) -> String {
    run(fake, &command(action, gpu), false).unwrap()
}

fn json_of(fake: &mut Fake, action: Action, gpu: Option<&str>) -> Value {
    serde_json::from_str(&run(fake, &command(action, gpu), true).unwrap()).unwrap()
}

fn error(fake: &mut Fake, action: Action, gpu: Option<&str>) -> CliError {
    run(fake, &command(action, gpu), false).unwrap_err()
}

/// The parameters of the last call of `method`.
pub(super) fn sent(fake: &Fake, method: Method) -> Value {
    let found = fake.calls.iter().rev().find(|(called, _)| *called == method);
    found.unwrap_or_else(|| panic!("'{}' was not called", method.name())).1.clone()
}

fn apply(name: &str) -> Action {
    Action::Apply(name.to_owned())
}

fn save(name: &str, degrees: i32) -> Action {
    Action::Save {
        name: name.to_owned(),
        values: TuningValues { gpu_temp_limit_mc: Some(degrees * 1000), ..TuningValues::default() },
        vf_curve: None,
    }
}

#[test]
fn the_list_shows_what_each_sets_its_state_at_start_and_which_is_applied() {
    let mut fake = one_gpu();
    let shown = text(&mut fake, Action::List, None);
    let expected = format!(
        "GPUTuner profiles (source: service)\n\nQuiet\n  id: {QUIET}\n  \
         sets: GPU temperature limit 80.0 C\n  state: kept (confirmed after use)\n  \
         applied automatically: plugged in and on battery\n  applied now: yes\n\nCooler\n  id: {COOLER}\n  \
         sets: GPU temperature limit 76.0 C\n  \
         state: failed (the values were dropped while this profile was on trial: the driver was \
         reset or another program changed them)\n  applied automatically: no\n  \
         applied now: no\n"
    );
    assert_eq!(shown, expected);
    assert_eq!(sent(&fake, Method::ListProfiles), params("list_profiles.request.json"));
    // Listing never calls a method that changes anything.
    assert_eq!(fake.methods(), [Method::GetSystem, Method::ListProfiles, Method::GetTuningState]);

    let shown = json_of(&mut fake, Action::List, None);
    assert_eq!(shown["source"], "service");
    assert_eq!(shown["profiles"], json!(profiles()));
    let system = result("get_system.response.json");
    assert_eq!(
        shown["gpus"],
        json!([{
            "gpu": NVIDIA, "name": "NVIDIA GeForce RTX 4070 Laptop GPU",
            "model": system["gpus"][0]["identity"]["pci"], "applied_profile": QUIET,
            "state_error": null,
        }])
    );
}

#[test]
fn several_models_are_grouped_and_what_is_not_known_is_said() {
    let mut fake = two_gpus();
    let shown = text(&mut fake, Action::List, None);
    for part in [
        format!("\nFor GPU {NVIDIA_LABEL}:\n\n  Quiet\n    id: {QUIET}\n"),
        "    applied now: yes\n".to_owned(),
        format!("\nFor GPU {INTEL_LABEL}:\n\n  QUIET\n    id: p-00000000000000a1\n"),
        "    state: untested (never applied, or its values changed since)\n".to_owned(),
        "    applied now: n/a (not looked at)\n".to_owned(),
        "\nFor a GPU model that is not on this machine (PCI 1002:73df, subsystem 1462:3980, \
         revision c1):\n\n  Spare\n"
            .to_owned(),
        "    state: suspect (its last start-up apply did not end in an orderly way); apply it and \
         keep it again by hand\n    applied automatically: no\n    \
         applied now: no (no GPU of its model is on this machine)\n"
            .to_owned(),
    ] {
        assert!(shown.contains(&part), "{part:?} missing from:\n{shown}");
    }
    // A profile marked for start-up that is not kept says so.
    let mut marked = profiles();
    marked[1]["automatic"] = json!({ "mains": true, "battery": true });
    let mut fake = with_profiles(Fake::one_gpu(), marked);
    let shown = text(&mut fake, Action::List, None);
    assert!(shown.contains("  applied automatically: plugged in and on battery, once it is kept\n"), "{shown}");

    // `--gpu` shows that GPU's model only.
    let mut fake = two_gpus();
    let shown = text(&mut fake, Action::List, Some(INTEL));
    assert!(shown.contains("\nQUIET\n") && !shown.contains("Cooler") && !shown.contains("Spare"));
    assert!(!shown.contains("For GPU"), "{shown}");
}

#[test]
fn an_empty_list_says_how_to_make_one_and_direct_mode_says_it_only_reads() {
    let mut fake = with_profiles(Fake::one_gpu(), Vec::new());
    fake.name = crate::source::DIRECT;
    let shown = text(&mut fake, Action::List, None);
    assert_eq!(
        shown,
        "GPUTuner profiles (source: direct)\nThe in-process engine only reads: saving, applying, \
         keeping or deleting a profile needs the installed GPUTuner service (to install it: \
         gputuner service install, from an administrator terminal).\nNo profiles are stored. To \
         make one: gputuner profile save <name> --temp-limit <degrees C>\n"
    );
}

#[test]
fn an_older_service_is_said_to_need_installing_again() {
    let mut fake = one_gpu();
    fake.refuse(Method::ListProfiles, "unknown_method", "unknown method 'list_profiles'");
    for action in [Action::List, apply("Quiet"), save("Quiet", 80), Action::Delete("Quiet".into())]
    {
        let told = error(&mut fake, action, None);
        assert!(matches!(told, CliError::ProfilesServiceTooOld { .. }), "{told:?}");
        let text = told.to_string();
        for part in [
            "older version than this program",
            "'list_profiles'",
            "gputuner service install' again",
            "administrator terminal",
        ] {
            assert!(text.contains(part), "{part:?} missing from: {text}");
        }
        assert!(!text.contains("  ") && text.lines().count() == 1, "{text}");
    }
    // Nothing was asked to change.
    assert!(fake.methods().iter().all(|m| [Method::GetSystem, Method::ListProfiles].contains(m)));
    // The same for a method of its own.
    let mut fake = one_gpu();
    fake.refuse(Method::Keep, "unknown_method", "unknown method 'keep'");
    let told = error(&mut fake, Action::Keep, None);
    assert!(matches!(told, CliError::ProfilesServiceTooOld { method } if method == "keep"));
}

#[test]
fn a_name_is_matched_without_regard_to_case_among_the_gpus_models_profiles() {
    let mut fake = one_gpu();
    let shown = text(&mut fake, apply("quiet"), None);
    assert_eq!(sent(&fake, Method::Apply), params("apply_profile.request.json"));
    assert_eq!(
        shown,
        format!(
            "applied profile 'Quiet' to GPU {NVIDIA_LABEL}, source: service\n  \
             applied now: GPU temperature limit 80.0 C\n  \
             before GPUTuner's first change: GPU temperature limit 87.0 C\n  \
             profile state: kept (confirmed after use)\n\
             To put back what was there before: gputuner tune revert\n"
        )
    );
    // A profile that is not kept is to be kept after use.
    let shown = text(&mut fake, apply("COOLER"), None);
    assert_eq!(sent(&fake, Method::Apply), json!({ "gpu": NVIDIA, "profile": COOLER }));
    assert!(shown.contains("Once it has proved itself in use, keep it: gputuner profile keep\n"));
    // The profile's id may stand for its name.
    text(&mut fake, apply(COOLER), None);
    assert_eq!(sent(&fake, Method::Apply)["profile"], COOLER);
    // A name that is not there is refused with the names that are.
    let told = error(&mut fake, apply("Loud"), None);
    assert!(matches!(told, CliError::NoSuchProfile(_)), "{told:?}");
    assert_eq!(
        told.to_string(),
        format!(
            "there is no profile called 'Loud' for GPU {NVIDIA_LABEL}. Its profiles are: \
             'Quiet', 'Cooler'"
        )
    );
    let json = json_of(&mut fake, apply("Quiet"), None);
    assert_eq!(json["profile"]["id"], QUIET);
    assert_eq!(json["state"], result("apply_profile.response.json")["state"]);
}

#[test]
fn a_name_of_two_gpu_models_needs_gpu_and_the_message_lists_the_ids() {
    let mut fake = two_gpus();
    let told = error(&mut fake, apply("quiet"), None);
    assert!(matches!(told, CliError::WhichGpu(_)), "{told:?}");
    let said = told.to_string();
    assert!(said.contains("the name 'quiet' alone does not say which GPU"), "{said}");
    assert!(said.contains(NVIDIA_LABEL) && said.contains(INTEL_LABEL), "{said}");
    assert!(!fake.methods().contains(&Method::Apply));
    // Named, it goes to that GPU with that GPU model's profile.
    super::run(&mut fake, &command(apply("quiet"), Some(INTEL)), false).unwrap();
    assert_eq!(sent(&fake, Method::Apply), json!({ "gpu": INTEL, "profile": "p-00000000000000a1" }));
    // A name of one model needs no `--gpu`, even with two GPUs.
    let shown = super::run(&mut fake, &command(apply("cooler"), None), false).unwrap();
    assert_eq!(sent(&fake, Method::Apply), json!({ "gpu": NVIDIA, "profile": COOLER }));
    assert!(shown.contains(&format!("gputuner tune revert --gpu {NVIDIA}")), "{shown}");

    // Deleting: the ids of both GPUs, and the profiles' ids.
    let told = error(&mut fake, Action::Delete("Quiet".into()), None).to_string();
    for part in ["2 profiles are called 'Quiet'", NVIDIA_LABEL, INTEL_LABEL, QUIET, "p-00000000000000a1"]
    {
        assert!(told.contains(part), "{part:?} missing from: {told}");
    }
    text(&mut fake, Action::Delete("Quiet".into()), Some(INTEL));
    assert_eq!(sent(&fake, Method::DeleteProfile), json!({ "id": "p-00000000000000a1" }));
    text(&mut fake, Action::Delete(QUIET.into()), None);
    assert_eq!(sent(&fake, Method::DeleteProfile), json!({ "id": QUIET }));
    // A profile of a model this machine does not have can still be deleted.
    text(&mut fake, Action::Delete("spare".into()), None);
    assert_eq!(sent(&fake, Method::DeleteProfile), json!({ "id": "p-00000000000000b2" }));

    // Keeping and saving a new profile need `--gpu` with two GPUs.
    let told = error(&mut fake, Action::Keep, None);
    assert!(matches!(told, CliError::WhichGpu(_)) && told.to_string().contains(INTEL), "{told}");
    let told = error(&mut fake, save("Evening", 82), None);
    assert!(matches!(told, CliError::WhichGpu(_)), "{told:?}");
    // Changing the one profile with a name needs none.
    text(&mut fake, save("cooler", 77), None);
    assert_eq!(sent(&fake, Method::PutProfile)["profile"]["id"], COOLER);
}

#[test]
fn save_sends_the_examples_request_or_changes_the_profile_with_that_name() {
    let mut fake = one_gpu();
    let shown = text(&mut fake, save("Evening", 82), None);
    assert_eq!(sent(&fake, Method::PutProfile), params("put_profile.request.json"));
    assert_eq!(
        shown,
        format!(
            "saved new profile 'Evening' for GPU {NVIDIA_LABEL}, source: service\n  \
             sets: GPU temperature limit 82.0 C\n  \
             state: untested (never applied, or its values changed since)\n  \
             applied automatically: no\nTo try it: gputuner profile apply Evening\n"
        )
    );
    // The name typed in other capitals changes the stored one, keeping its
    // name and its mark.
    let json = json_of(&mut fake, save("QUIET", 78), None);
    assert_eq!(
        sent(&fake, Method::PutProfile),
        json!({ "profile": {
            "id": QUIET, "name": "Quiet", "gpu": NVIDIA,
            "values": { "gpu_temp_limit_mc": 78_000 }, "automatic": { "mains": true, "battery": true },
        } })
    );
    assert_eq!(json["created"], false);
    assert_eq!(json["profile"], result("put_profile.response.json")["profile"]);
    let mut late = result("put_profile.response.json");
    late["profile"]["name"] = json!("Late night");
    fake.answer(Method::PutProfile, Answer::Result(late));
    let shown = text(&mut fake, save("Late night", 80), Some(NVIDIA));
    assert!(shown.contains("gputuner profile apply \"Late night\" --gpu pci-10de"), "{shown}");
}

#[test]
fn keep_delete_and_at_start_send_the_examples_requests_and_print_the_reply() {
    let mut fake = one_gpu();
    let shown = text(&mut fake, Action::Keep, None);
    assert_eq!(sent(&fake, Method::Keep), params("keep.request.json"));
    assert_eq!(
        shown,
        format!(
            "kept profile 'Quiet' on GPU {NVIDIA_LABEL}, source: service\n  \
             state: kept (confirmed after use)\n  applied automatically: plugged in and on battery\n"
        )
    );
    let mut unmarked = result("keep.response.json");
    unmarked["profile"]["automatic"] = json!({ "mains": false, "battery": false });
    fake.answer(Method::Keep, Answer::Result(unmarked));
    let shown = text(&mut fake, Action::Keep, None);
    assert!(shown.ends_with("To have it applied by itself: gputuner profile automatic Quiet both\n"));

    let shown = text(&mut fake, Action::Delete("cooler".into()), None);
    assert_eq!(sent(&fake, Method::DeleteProfile), params("delete_profile.request.json"));
    assert_eq!(shown, format!("deleted profile 'Cooler' ({COOLER}), source: service\n"));

    let mut marked = profiles()[0].clone();
    fake.answer(Method::PutProfile, Answer::Result(json!({ "profile": marked.clone() })));
    let shown = text(&mut fake, Action::Automatic { name: "quiet".into(), marks: true.into() }, None);
    assert_eq!(
        sent(&fake, Method::PutProfile),
        json!({ "profile": {
            "id": QUIET, "name": "Quiet", "gpu": null,
            "values": { "gpu_temp_limit_mc": 80_000 }, "automatic": { "mains": true, "battery": true },
        } })
    );
    assert!(shown.starts_with("profile 'Quiet', source: service\n  applied automatically: plugged in and on battery\n"));
    assert!(shown.contains("once per start of Windows"), "{shown}");
    marked["automatic"] = json!({ "mains": false, "battery": false });
    fake.answer(Method::PutProfile, Answer::Result(json!({ "profile": marked })));
    let shown = text(&mut fake, Action::Automatic { name: "quiet".into(), marks: false.into() }, None);
    assert_eq!(sent(&fake, Method::PutProfile)["profile"]["automatic"], json!({ "mains": false, "battery": false }));
    assert_eq!(shown, "profile 'Quiet', source: service\n  applied automatically: no\n");
}

/// Each command that changes something, with the method it calls.
fn changes() -> [(Action, Method); 5] {
    [
        (save("Evening", 82), Method::PutProfile),
        (apply("Quiet"), Method::Apply),
        (Action::Keep, Method::Keep),
        (Action::Delete("Cooler".into()), Method::DeleteProfile),
        (Action::Automatic { name: "Quiet".into(), marks: true.into() }, Method::PutProfile),
    ]
}

#[test]
fn a_refusal_that_says_it_all_is_printed_as_the_services_sentence() {
    let not_found = example("error.not_found.response.json")["error"].clone();
    assert_eq!(not_found["code"], "not_found");
    for code in ["not_found", "invalid_params", "out_of_range", "not_available", "gpu_mismatch"] {
        let sentence = match code {
            "not_found" => not_found["message"].as_str().unwrap().to_owned(),
            // No example in `schemas/`; the engine's own sentence.
            "invalid_params" => "a profile called 'Quiet' is already stored for this GPU model"
                .to_owned(),
            _ => example(&format!("error.{code}.response.json"))["error"]["message"]
                .as_str()
                .unwrap()
                .to_owned(),
        };
        for (action, method) in changes() {
            let mut fake = one_gpu();
            fake.refuse(method, code, &sentence);
            let told = error(&mut fake, action, None);
            assert!(matches!(told, CliError::Refused(_)), "{code}: {told:?}");
            assert_eq!(told.to_string(), sentence, "{code}");
        }
    }
}

#[test]
fn other_refusals_say_who_may_change_profiles_and_where_to_look() {
    let refused = |action: Action, method: Method, code: &str| {
        let mut fake = one_gpu();
        fake.refuse(method, code, "said no");
        error(&mut fake, action, None)
    };
    let told = refused(save("Evening", 82), Method::PutProfile, "access_denied");
    assert!(matches!(told, CliError::ProfilesNotPermitted(_)), "{told:?}");
    let text = told.to_string();
    for part in [
        "changing the stored profiles was not permitted",
        "Administrators group",
        "no elevated prompt is needed",
        "SYSTEM",
        "gputuner profile",
        "said no",
    ] {
        assert!(text.contains(part), "{part:?} missing from: {text}");
    }
    assert!(!text.contains("  ") && text.lines().count() == 4, "{text}");
    let told = refused(apply("Quiet"), Method::Apply, "access_denied");
    assert!(matches!(told, CliError::TuneNotPermitted(_)), "{told:?}");
    let told = refused(Action::Delete("Cooler".into()), Method::DeleteProfile, "service_not_elevated");
    assert!(matches!(told, CliError::ProfilesServiceNotElevated), "{told:?}");
    assert!(told.to_string().contains("gputuner service install"));
    let told = refused(save("Evening", 82), Method::PutProfile, "internal");
    assert!(matches!(told, CliError::ProfileChangeFailed { .. }), "{told:?}");
    assert!(told.to_string().contains("said no (internal). 'gputuner profile' shows"), "{told}");
    let told = refused(Action::Keep, Method::Keep, "internal");
    assert!(matches!(told, CliError::ChangeFailed { .. }), "{told:?}");
    // A connection lost before the answer leaves the outcome open.
    let mut fake = one_gpu();
    fake.answer(Method::DeleteProfile, Answer::Pipe("the pipe was closed"));
    let told = error(&mut fake, Action::Delete("Cooler".into()), None).to_string();
    assert!(told.contains("Whether the change was made is not known: 'gputuner profile'"), "{told}");
    let mut fake = one_gpu();
    fake.answer(Method::Apply, Answer::Pipe("the pipe was closed"));
    let told = error(&mut fake, apply("Quiet"), None).to_string();
    assert!(told.contains("Whether the change was made is not known: 'gputuner tune'"), "{told}");
}
