//! The profile methods over a real pipe, on a private pipe name per test:
//! who may call them, what they answer, what they leave in the log, and the
//! `profiles` event. What is refused, and why, is in `profile_fault_tests`.
//!
//! Like `tuning_tests`, on engines whose only control is the engine crate's
//! fake temperature limit, which lives in memory: nothing here touches
//! hardware, and every file goes to a temporary folder.

use std::time::{Duration, Instant};

use gt_core::{is_profile_id, Profile, ProfileState, TuningSource, TuningStatus};
use gt_engine::profiles::store::load_profiles;
use gt_engine::profiles::PROFILES_FILE;
use gt_engine::testing::identity;
use gt_ipc::methods as m;
use gt_ipc::{ErrorCode, Event};
use serde_json::{json, Value};

use super::tuning::STOPPING_MESSAGE;
use super::tuning_tests::{schema, Rig, ADMIN_SID};
use super::wire_tests::Client;
use crate::log;
use crate::testing::{administrator, draft, limit_mc, standard_user, test_trust};

const USER_SID: &str = "S-1-5-21-10-20-30-1001";

/// The names of the fields of a JSON object, in order: the shape of a
/// message, whatever its values.
pub(super) fn fields(object: &Value) -> Vec<String> {
    let mut names: Vec<String> =
        object.as_object().map(|map| map.keys().cloned().collect()).unwrap_or_default();
    names.sort();
    names
}

/// The params of a `put_profile` that stores a new profile of `gpu`.
pub(super) fn new_profile(name: &str, gpu: &str, mc: i32) -> Value {
    json!({ "profile": {
        "id": null, "name": name, "gpu": gpu,
        "values": { "gpu_temp_limit_mc": mc }, "automatic": { "mains": false, "battery": false }
    } })
}

/// The log lines that contain `marker` and `part`, without their date.
fn lines(marker: &str, part: &str) -> Vec<String> {
    let found = log::capture::containing(marker).into_iter().filter(|line| line.contains(part));
    found.map(|line| line.split_once(" gputuner-service ").unwrap().1.to_owned()).collect()
}

/// The one log line that contains `marker` and `part`.
fn line(marker: &str, part: &str) -> String {
    let mut found = lines(marker, part);
    assert_eq!(found.len(), 1, "`{part}`: {found:?}");
    found.remove(0)
}

/// The next event `client` is sent that is not a sample.
fn next_change(client: &mut Client) -> Event {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let event = client.event();
        if [gt_ipc::PROFILES_EVENT, gt_ipc::TUNING_EVENT].contains(&event.event.as_str()) {
            return event;
        }
        assert!(Instant::now() < deadline, "no profiles or tuning event arrived");
    }
}

/// The list a `profiles` event carries.
fn listed(event: Event) -> Vec<Profile> {
    assert_eq!(event.event, gt_ipc::PROFILES_EVENT);
    serde_json::from_value::<m::ProfilesEvent>(event.data).unwrap().profiles
}

#[test]
fn a_client_that_holds_tune_stores_applies_keeps_and_deletes_a_profile() {
    let rig = Rig::start("profile-life", administrator(ADMIN_SID));
    let gpu = rig.gpu.clone();
    let mut client = rig.server.connect();
    // Nothing is stored yet, and the list says so as a list.
    let raw = client.call(m::ListProfiles::NAME, json!({})).outcome.unwrap();
    assert_eq!(raw, json!({ "profiles": [] }));

    // Stored: the schema example, apart from what belongs to this run.
    let raw = client.call(m::PutProfile::NAME, new_profile("Evening", &gpu, 82_000));
    let raw = raw.outcome.unwrap();
    let mut example = schema("put_profile.response.json")["result"].clone();
    for field in ["id", "gpu_model", "created_at_unix_s", "updated_at_unix_s"] {
        example["profile"][field] = raw["profile"][field].clone();
    }
    assert_eq!(raw, example);
    let stored: Profile = serde_json::from_value(raw["profile"].clone()).unwrap();
    let id = stored.id.clone();
    assert!(is_profile_id(&id), "{id}");
    // The profile is for the model of the GPU the draft named.
    assert_eq!(Some(stored.gpu_model), identity(&gpu, 0x10de, "1.0").pci);
    assert!(stored.created_at_unix_s > 1_700_000_000);
    assert_eq!(load_profiles(&rig.dir, &test_trust()).unwrap(), [stored.clone()]);
    assert_eq!(client.ok::<m::ListProfiles>(json!({})).profiles, [stored.clone()]);
    assert!(rig.limit.writes().is_empty(), "storing a profile writes no hardware");

    // Applied by its id: the same apply as values named by hand.
    let by_profile = json!({ "gpu": gpu, "profile": id });
    assert_eq!(fields(&by_profile), fields(&schema("apply_profile.request.json")["params"]));
    let raw = client.call(m::Apply::NAME, by_profile).outcome.unwrap();
    let mut example = schema("apply_profile.response.json")["result"].clone();
    example["state"]["gpu"] = json!(gpu);
    example["state"]["profile"] = json!(id);
    example["state"]["applied"] = json!({ "gpu_temp_limit_mc": 82_000 });
    example["state"]["applied_at_unix_s"] = raw["state"]["applied_at_unix_s"].clone();
    // The first write on this GPU model and driver was this one.
    example["first_confirmed"] = json!(["gpu_temp_limit"]);
    assert_eq!(raw, example);
    assert_eq!(rig.limit.writes(), [82_000]);
    assert_eq!(rig.limit.current(), Some(82_000));
    let on_trial = client.ok::<m::ListProfiles>(json!({})).profiles.remove(0);
    assert_eq!(on_trial.state, ProfileState::OnTrial);
    assert!(on_trial.last_applied_at_unix_s.is_some());

    // Kept: the profile and the state, in the shape of the schema example.
    let raw = client.call(m::Keep::NAME, rig.params()).outcome.unwrap();
    let example = schema("keep.response.json")["result"].clone();
    assert_eq!(fields(&raw), fields(&example));
    assert_eq!(fields(&raw["profile"]), fields(&example["profile"]));
    assert_eq!(fields(&raw["state"]), fields(&example["state"]));
    let kept: m::KeepResult = serde_json::from_value(raw).unwrap();
    assert_eq!((kept.profile.id.as_str(), kept.profile.state), (id.as_str(), ProfileState::Kept));
    assert_eq!(kept.state.status, TuningStatus::Applied);
    assert_eq!(kept.state.source, Some(TuningSource::Profile));
    assert_eq!(kept.state.profile.as_deref(), Some(id.as_str()));
    assert_eq!(kept.state.applied, Some(limit_mc(82_000)));
    assert_eq!(client.ok::<m::GetTuningState>(rig.params()).state, kept.state);

    // A change to it: marked to be applied at start. It stays kept.
    let change = json!({ "profile": {
        "id": id, "name": "Evening",
        "values": { "gpu_temp_limit_mc": 82_000 }, "automatic": { "mains": true, "battery": true }
    } });
    let changed = client.ok::<m::PutProfile>(change).profile;
    assert_eq!((changed.state, changed.automatic.any()), (ProfileState::Kept, true));
    assert_eq!(load_profiles(&rig.dir, &test_trust()).unwrap(), [changed]);

    // While it is applied it cannot be deleted.
    let error = client.refused(m::DeleteProfile::NAME, json!({ "id": id }));
    assert_eq!(error.code, ErrorCode::NotAvailable);
    assert!(error.message.contains(&format!("is applied to GPU {gpu}")), "{}", error.message);
    assert_eq!(client.ok::<m::ListProfiles>(json!({})).profiles.len(), 1);
    client.ok::<m::Revert>(rig.params());
    let raw = client.call(m::DeleteProfile::NAME, json!({ "id": id })).outcome.unwrap();
    assert_eq!(raw, schema("delete_profile.response.json")["result"]);
    assert!(client.ok::<m::ListProfiles>(json!({})).profiles.is_empty());
    assert!(load_profiles(&rig.dir, &test_trust()).unwrap().is_empty());
    assert_eq!(rig.limit.writes(), [82_000, 87_000], "only the apply and the revert wrote");

    // One line for each: the account, the profile's name and id, the outcome.
    assert_eq!(
        line(&id, "a new profile"),
        format!(
            "tuning: put_profile by {ADMIN_SID} of `Evening`, a new profile: stored as the \
             profile `Evening` ({id}): gpu_temp_limit 82.0 C, untested"
        )
    );
    assert_eq!(
        line(&id, "apply by"),
        format!(
            "tuning: apply by {ADMIN_SID} to GPU {gpu} (the profile `Evening` ({id})): applied \
             gpu_temp_limit 82.0 C; before: gpu_temp_limit 87.0 C; first confirmed write of \
             gpu_temp_limit on this GPU model and driver; the profile is now on trial"
        )
    );
    assert_eq!(
        line(&id, "keep by"),
        format!("tuning: keep by {ADMIN_SID} on GPU {gpu}: the profile `Evening` ({id}) is kept")
    );
    assert_eq!(
        line(&id, "a change to"),
        format!(
            "tuning: put_profile by {ADMIN_SID} of `Evening`, a change to the profile `Evening` \
             ({id}): stored as the profile `Evening` ({id}): gpu_temp_limit 82.0 C, kept, \
             applied by itself"
        )
    );
    let refused = line(&id, "not deleted");
    assert!(refused.starts_with(&format!("tuning: delete_profile by {ADMIN_SID} of the profile")));
    assert!(refused.ends_with("(not_available)"), "{refused}");
    assert_eq!(
        line(&id, ": deleted"),
        format!("tuning: delete_profile by {ADMIN_SID} of the profile `Evening` ({id}): deleted")
    );
    drop(client);
    rig.finish();
}

#[test]
fn a_client_without_tune_reads_the_profiles_and_changes_none() {
    // A standard user: read access and nothing more.
    let rig = Rig::start("profile-read", standard_user(USER_SID));
    let engine = rig.server.ctx.slot.get().unwrap();
    let quiet = engine.put_profile(&draft("Quiet", &rig.gpu, 80_000)).unwrap();
    let stored = std::fs::read(rig.dir.join(PROFILES_FILE)).unwrap();
    let mut client = rig.server.connect();

    // The list, in the shape of the schema example.
    assert_eq!(fields(&json!({})), fields(&schema("list_profiles.request.json")["params"]));
    let raw = client.call(m::ListProfiles::NAME, json!({})).outcome.unwrap();
    let example = schema("list_profiles.response.json")["result"].clone();
    assert_eq!(fields(&raw), fields(&example));
    assert_eq!(fields(&raw["profiles"][0]), fields(&example["profiles"][0]));
    assert_eq!(client.ok::<m::ListProfiles>(Value::Null).profiles, [quiet.clone()]);

    // Refused whatever the params hold: they are not even looked at.
    let name = format!("Cooler {}", rig.gpu);
    let reads = rig.limit.reads();
    let requests = [
        (m::PutProfile::NAME, new_profile(&name, &rig.gpu, 79_000)),
        (m::PutProfile::NAME, json!({})),
        (m::DeleteProfile::NAME, json!({ "id": quiet.id })),
        (m::Keep::NAME, rig.params()),
        (m::Apply::NAME, json!({ "gpu": rig.gpu, "profile": quiet.id })),
    ];
    for (method, params) in requests {
        let error = client.refused(method, params);
        assert_eq!(error.code, ErrorCode::AccessDenied, "{method}");
        assert_eq!(serde_json::to_value(error.code).unwrap(), "access_denied");
        assert!(error.message.contains("needs the `tune` access level"), "{}", error.message);
        assert!(error.message.contains("holds `read`"), "{}", error.message);
    }
    // Nothing was stored, deleted, kept or applied, and no hardware was asked.
    assert_eq!(std::fs::read(rig.dir.join(PROFILES_FILE)).unwrap(), stored);
    assert_eq!(client.ok::<m::ListProfiles>(json!({})).profiles, [quiet.clone()]);
    assert_eq!(rig.limit.reads(), reads);
    assert!(rig.limit.writes().is_empty());
    assert_eq!(client.ok::<m::GetTuningState>(rig.params()).state.status, TuningStatus::None);
    // Five refusals, at most one line: any client can cause them.
    let logged = log::capture::containing(&rig.gpu);
    let refused: Vec<&String> = logged.iter().filter(|line| line.contains("refused")).collect();
    assert!(refused.len() <= 1, "{refused:?}");
    drop((client, engine));
    rig.finish();
}

#[test]
fn a_change_of_the_profiles_reaches_every_subscriber_whatever_its_gpu_filter() {
    let rig = Rig::start("profile-event", administrator(ADMIN_SID));
    let mut watcher = rig.server.connect();
    watcher.ok::<m::Subscribe>(json!({}));
    // Another client asked for the events of no GPU at all: the list of
    // profiles is not an event of one GPU, and reaches it all the same.
    let mut bystander = rig.server.connect();
    bystander.ok::<m::Subscribe>(json!({ "gpus": [] }));
    let mut actor = rig.server.connect();

    // A profile is stored: the whole list, in the shape of the example.
    let stored = actor.ok::<m::PutProfile>(new_profile("Quiet", &rig.gpu, 80_000)).profile;
    let event = next_change(&mut watcher);
    let example = schema("profiles.event.json");
    assert_eq!(event.event, example["event"]);
    assert_eq!(fields(&event.data), fields(&example["data"]));
    assert_eq!(fields(&event.data["profiles"][0]), fields(&example["data"]["profiles"][0]));
    assert_eq!(listed(event), [stored.clone()]);
    assert_eq!(listed(next_change(&mut bystander)), [stored.clone()]);

    // It is applied: the list (the profile is on trial) comes before the
    // tuning state of the same change.
    let applied = actor.ok::<m::Apply>(json!({ "gpu": rig.gpu, "profile": stored.id }));
    let on_trial = listed(next_change(&mut watcher));
    assert_eq!(on_trial[0].state, ProfileState::OnTrial);
    let event = next_change(&mut watcher);
    assert_eq!(event.event, gt_ipc::TUNING_EVENT);
    let data: m::TuningEvent = serde_json::from_value(event.data).unwrap();
    assert_eq!(data.state, applied.state);
    assert_eq!(listed(next_change(&mut bystander)), on_trial);

    // It is kept, put back and deleted: a list each time, and the last one
    // is empty, which is a list too.
    let kept = actor.ok::<m::Keep>(rig.params()).profile;
    assert_eq!(listed(next_change(&mut watcher)), [kept.clone()]);
    assert_eq!(listed(next_change(&mut bystander)), [kept]);
    actor.ok::<m::Revert>(rig.params());
    // A kept profile stays kept when its values are put back: only the
    // tuning state changes, and only for who follows that GPU.
    assert_eq!(next_change(&mut watcher).event, gt_ipc::TUNING_EVENT);
    assert!(actor.ok::<m::DeleteProfile>(json!({ "id": stored.id })).deleted);
    assert!(listed(next_change(&mut watcher)).is_empty());
    // The client that follows no GPU got every list and no tuning event.
    assert!(listed(next_change(&mut bystander)).is_empty());
    drop((watcher, bystander, actor));
    rig.finish();
}

#[test]
fn once_the_service_has_begun_to_stop_no_client_changes_the_profiles() {
    let rig = Rig::start("profile-stopping", administrator(ADMIN_SID));
    let mut client = rig.server.connect();
    let quiet = client.ok::<m::PutProfile>(new_profile("Quiet", &rig.gpu, 80_000)).profile;
    client.ok::<m::Apply>(json!({ "gpu": rig.gpu, "profile": quiet.id }));
    let stored = std::fs::read(rig.dir.join(PROFILES_FILE)).unwrap();
    // What the stop does before it settles and puts anything back.
    rig.server.ctx.slot.end_tuning();

    let name = format!("Late {}", rig.gpu);
    let requests = [
        (m::PutProfile::NAME, new_profile(&name, &rig.gpu, 79_000)),
        (m::DeleteProfile::NAME, json!({ "id": quiet.id })),
        (m::Keep::NAME, rig.params()),
        (m::Apply::NAME, json!({ "gpu": rig.gpu, "profile": quiet.id })),
    ];
    for (method, params) in requests {
        let error = client.refused(method, params);
        assert_eq!(error.code, ErrorCode::Unavailable, "{method}");
        assert_eq!(error.message, STOPPING_MESSAGE, "{method}");
    }
    // Nothing was stored, and the profile on trial was not kept.
    assert_eq!(std::fs::read(rig.dir.join(PROFILES_FILE)).unwrap(), stored);
    let listed = client.ok::<m::ListProfiles>(json!({})).profiles;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].state, ProfileState::OnTrial);
    assert_eq!(rig.limit.writes(), [80_000]);
    // Each attempt left its line.
    let stopping = "not attempted: the service is stopping (unavailable)";
    assert_eq!(lines(&name, stopping).len(), 1);
    assert_eq!(lines(&quiet.id, stopping).len(), 2, "the delete and the apply");
    assert_eq!(lines(&format!("keep by {ADMIN_SID} on GPU {}", rig.gpu), stopping).len(), 1);
    drop(client);
    rig.finish();
}
