//! Every file in `schemas/` must parse into its Rust type and re-serialise to
//! the same JSON value, so the examples and the types cannot drift apart.

use std::collections::BTreeSet;
use std::path::PathBuf;

use gt_core::{
    is_profile_id, same_profile_name, validate_profile_name, BatteryAssistStats, CapabilityId,
    CapabilityScope, CapabilityState, ControlId, GpuId, IncidentKind, KeyEffect, MapFieldKind,
    OverrideState, OverrideStatus, PowerLimitSource, PowerPolicyRole, PowerPolicyUnit,
    PowerReading, Profile, ProfileState, TempLimitError, TuningSource, TuningStatus, TuningValues,
    FIRMWARE_IMAGE_MAX_BYTES, MAX_PROFILES,
};
use gt_ipc::methods::{
    Apply, ApplyParams, ApplyResult, ApplyWhat, DeleteProfile, GetBaseline, GetControls,
    GetHistory, GetOverride, GetPowerPolicies, GetReport, GetSettings, GetSystem,
    GetSystemHistory, GetTelemetry, GetTuningState, Hello, Keep, KeepResult, ListProfiles,
    PutFirmwareImage, PutFirmwareImageParams, PutProfile, PutProfileParams, Revert,
    SetAdapterRating, SetAdapterRatingParams, Subscribe, Unsubscribe, FIRMWARE_PIECE_MAX_BYTES,
};
use gt_ipc::{
    Access, ErrorCode, Event, Method, MethodSpec, ProfilesEvent, Request, Response,
    SystemTelemetryEvent, TelemetryEvent, TuningEvent, PROFILES_EVENT, SYSTEM_TELEMETRY_EVENT,
    TELEMETRY_EVENT, TUNING_EVENT,
};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

fn schemas_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("schemas")
}

fn load(name: &str) -> Value {
    let path = schemas_dir().join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// Parses `value` as `T`, re-serialises it and checks nothing changed.
fn round_trip<T: Serialize + DeserializeOwned>(name: &str, value: &Value) -> T {
    let typed: T = serde_json::from_value(value.clone()).unwrap_or_else(|e| panic!("{name}: {e}"));
    let again = serde_json::to_value(&typed).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(&again, value, "{name} changed when re-serialised");
    typed
}

fn check_method<M: MethodSpec>(seen: &mut BTreeSet<String>) -> M::Result {
    let name = format!("{}.request.json", M::NAME);
    let raw = load(&name);
    let request: Request = round_trip(&name, &raw);
    assert_eq!(request.method, M::NAME);
    assert_eq!(Method::from_name(&request.method), Some(M::METHOD));
    round_trip::<M::Params>(&name, &request.params);
    seen.insert(name);

    let name = format!("{}.response.json", M::NAME);
    let raw = load(&name);
    let response: Response = round_trip(&name, &raw);
    assert_eq!(response.id, request.id, "{name}: id must match the request");
    let result = response.outcome.unwrap_or_else(|e| panic!("{name}: {}", e.message));
    let typed = round_trip::<M::Result>(&name, &result);
    seen.insert(name);
    typed
}

/// The profile examples that are not one request and one response of a
/// method of their own (`apply` with a profile id, the `profiles` event),
/// and the rules every profile example has to obey. `listed` is the result
/// of `list_profiles`, `stored` that of `put_profile`, `kept` that of `keep`.
fn check_profile_examples(
    seen: &mut BTreeSet<String>,
    listed: &[Profile],
    stored: &Profile,
    kept: &KeepResult,
) {
    // Every profile shown obeys the rules the service enforces.
    let all: Vec<&Profile> = listed.iter().chain([stored, &kept.profile]).collect();
    for profile in &all {
        let name = profile.name.as_str();
        assert!(is_profile_id(&profile.id), "{}", profile.id);
        assert_eq!(validate_profile_name(name), Ok(name), "{name}");
        assert_eq!(profile.can_apply_at_start, profile.values.safe_for_start_up(), "{name}");
        assert!(!profile.apply_at_start || profile.can_apply_at_start, "{name}");
        // Only a failed or a suspect profile says why.
        let explains = matches!(profile.state, ProfileState::Failed | ProfileState::Suspect);
        assert_eq!(profile.state_detail.is_some(), explains, "{name}");
        assert!(profile.created_at_unix_s <= profile.updated_at_unix_s, "{name}");
        let applied = profile.last_applied_at_unix_s;
        assert!(applied.is_none_or(|at| at >= profile.created_at_unix_s), "{name}");
        // What was never applied is untested; the reverse does not hold.
        assert!(applied.is_some() || profile.state == ProfileState::Untested, "{name}");
    }
    // The list: within the limit, one id each, one name each per GPU model,
    // and at most one profile per model that is applied at start.
    let mut list: Vec<&Profile> = listed.iter().collect();
    assert!(!list.is_empty() && list.len() < MAX_PROFILES);
    list.push(stored);
    for (index, profile) in list.iter().enumerate() {
        for other in &list[index + 1..] {
            assert_ne!(profile.id, other.id);
            let same_model = profile.gpu_model == other.gpu_model;
            assert!(!(same_model && same_profile_name(&profile.name, &other.name)));
            assert!(!(same_model && profile.apply_at_start && other.apply_at_start));
        }
    }

    // `put_profile`: the answer is the draft, stored under a new id.
    let request: Request = round_trip("put_profile", &load("put_profile.request.json"));
    let draft = round_trip::<PutProfileParams>("put_profile", &request.params).profile;
    assert_eq!(draft.id, None, "the example creates a profile");
    let gpu = draft.gpu.clone().expect("a new profile names the GPU it is for");
    assert_eq!((&stored.name, stored.values), (&draft.name, draft.values));
    assert_eq!(stored.apply_at_start, draft.apply_at_start);
    assert_eq!((stored.state, stored.last_applied_at_unix_s), (ProfileState::Untested, None));
    assert_eq!(stored.created_at_unix_s, stored.updated_at_unix_s);

    // `delete_profile` names a listed profile that is not the applied one.
    let request: Request = round_trip("delete_profile", &load("delete_profile.request.json"));
    let deleted = request.params["id"].as_str().expect("an id");
    assert!(listed.iter().any(|profile| profile.id == deleted));
    assert_ne!(Some(deleted), kept.state.profile.as_deref());

    // `apply` with a profile id in place of values.
    let name = "apply_profile.request.json";
    let request: Request = round_trip(name, &load(name));
    assert_eq!(Method::from_name(&request.method), Some(Method::Apply));
    let params: ApplyParams = round_trip(name, &request.params);
    let ApplyWhat::Profile(id) = &params.what else { panic!("{name}: a profile id is expected") };
    assert_eq!(params, ApplyParams::profile(GpuId::new(gpu.as_str()), id.as_str()));
    let quiet = listed.iter().find(|profile| &profile.id == id).expect("a listed profile");
    assert_eq!(quiet.gpu_model, stored.gpu_model, "the examples are about one GPU");
    seen.insert(name.to_owned());

    let name = "apply_profile.response.json";
    let response: Response = round_trip(name, &load(name));
    assert_eq!(response.id, request.id, "{name}: id must match the request");
    let result = response.outcome.unwrap_or_else(|e| panic!("{name}: {}", e.message));
    let applied: ApplyResult = round_trip(name, &result);
    assert_eq!(applied.state.gpu, gpu);
    assert_eq!(applied.state.status, TuningStatus::Applied);
    assert_eq!(applied.state.source, Some(TuningSource::Profile));
    assert_eq!(applied.state.profile.as_ref(), Some(id));
    assert_eq!(applied.state.applied, Some(quiet.values), "what is applied is the profile");
    assert!(applied.first_confirmed.is_empty());
    seen.insert(name.to_owned());

    // `keep` answers with that profile, now kept, and the state that names it.
    assert_eq!(kept.profile, *quiet);
    assert_eq!(kept.profile.state, ProfileState::Kept);
    assert_eq!(kept.state, applied.state, "keeping changes the profile, not what is applied");
    assert_eq!(kept.profile.last_applied_at_unix_s, kept.state.applied_at_unix_s);

    // The `profiles` event carries the whole list.
    let name = "profiles.event.json";
    let event: Event = round_trip(name, &load(name));
    assert_eq!(event.event, PROFILES_EVENT);
    let data: ProfilesEvent = round_trip(name, &event.data);
    assert_eq!(data.profiles, listed);
    seen.insert(name.to_owned());

    // The refusal for a profile that is not there names the id asked for.
    let refusal: Response = round_trip("not_found", &load("error.not_found.response.json"));
    let message = refusal.outcome.unwrap_err().message;
    let asked = message.strip_prefix("there is no profile with the id ").expect("the sentence");
    assert!(is_profile_id(asked), "{message}");
    assert!(all.iter().all(|profile| profile.id != asked));
}

/// The rules a power reading obeys whatever machine it comes from.
fn check_power_reading(power: &PowerReading) {
    // The limit in force and its source come together, and the source holds
    // the value it is said to come from.
    assert_eq!(power.limit_mw.is_some(), power.limit_source.is_some());
    let total = power.policy_with_role(PowerPolicyRole::TotalBoardPower);
    let from_source = match power.limit_source {
        None | Some(PowerLimitSource::Management) => power.limit_mw,
        Some(PowerLimitSource::PlatformController) => power.platform.and_then(|p| p.target_mw),
        Some(PowerLimitSource::Policy) => total.and_then(|policy| policy.current_power_mw()),
        Some(PowerLimitSource::Enforced) => power.enforced_limit_mw,
    };
    assert_eq!(from_source, power.limit_mw);
    // Table order, and never the place the table does not have.
    assert!(power.policies.windows(2).all(|pair| pair[0].index < pair[1].index));
    assert!(power.policies.iter().all(|policy| policy.index < 255));
    for policy in &power.policies {
        if policy.placeholder || policy.unit == PowerPolicyUnit::Other {
            assert_eq!(policy.role, PowerPolicyRole::Other, "policy {}", policy.index);
        }
    }
    // A role is given to one policy at most.
    let roles = [
        PowerPolicyRole::TotalBoardPower,
        PowerPolicyRole::BoardInputCurrent,
        PowerPolicyRole::CoreRail,
        PowerPolicyRole::MemoryRail,
    ];
    for role in roles {
        let holders = power.policies.iter().filter(|policy| policy.role == role).count();
        assert!(holders <= 1, "{role:?} is held by {holders} policies");
    }
}

/// `value` as four little-endian bytes in lowercase hexadecimal.
fn hex_le(value: u32) -> String {
    value.to_le_bytes().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The rules an override state obeys whatever machine it comes from.
fn check_override_state(state: &OverrideState) {
    assert_eq!(state.status, OverrideStatus::None, "this build writes no override");
    // There is a map, or the reason there is none: never both, never neither.
    assert_eq!(state.map.is_some(), state.no_map_reason.is_none());
    if let Some(image) = &state.image {
        assert_eq!(image.sha256.len(), 64);
        assert!(image.sha256.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        assert!(image.bytes as usize <= FIRMWARE_IMAGE_MAX_BYTES);
    }
    for value in &state.key_values {
        // The bytes as stored: an even number of hexadecimal digits.
        assert_eq!(value.data_hex.len() % 2, 0, "{}", value.name);
        if let Some(record) = &value.record {
            // The decoded form is what the bytes say: five version bytes, the
            // offset, a length of four, the value.
            let version = record.version_hex.clone().unwrap_or_else(|| "00".repeat(5));
            let spelled = format!("{version}{}04{}", hex_le(record.offset), hex_le(record.value));
            assert_eq!(value.data_hex, spelled, "{}", value.name);
        }
    }
    let Some(map) = &state.map else {
        assert!(state.key_values.iter().all(|value| value.touches.is_none()));
        return;
    };
    // The fields of a policy follow each other, four bytes apart.
    for policy in &map.policies {
        assert_eq!(policy.default.offset, policy.min.offset + 4, "policy {}", policy.index);
        assert_eq!(policy.max.offset, policy.min.offset + 8, "policy {}", policy.index);
        assert!(policy.min.offset >= map.table_offset + map.field_position);
        assert!(policy.index < map.entries);
    }
    // Policies sit a whole number of entries apart.
    for pair in map.policies.windows(2) {
        let apart = pair[1].min.offset - pair[0].min.offset;
        assert_eq!(apart, (pair[1].index - pair[0].index) * map.entry_bytes);
    }
    assert_eq!(map.key_effect == KeyEffect::NoValues, state.key_values.is_empty());
    for value in &state.key_values {
        let at = value.record.as_ref().and_then(|record| map.field_at(record.offset));
        match (&value.touches, at) {
            (Some(touched), Some((policy, kind))) => {
                assert_eq!((touched.policy, touched.field), (policy.index, kind));
                assert_eq!((touched.role, touched.unit), (policy.role, policy.unit));
                assert_eq!(touched.factory, policy.field(kind).factory);
                // A field a value covers is vouched for by the image alone.
                assert!(!policy.field(kind).confirmed, "{}", value.name);
            }
            (None, None) => {}
            other => panic!("{}: touches and the map disagree: {other:?}", value.name),
        }
    }
    assert_eq!(map.proves_factory(), state.key_values.is_empty());
}

#[test]
fn every_schema_file_round_trips_through_its_type() {
    let mut seen = BTreeSet::new();
    check_method::<Hello>(&mut seen);
    let system = check_method::<GetSystem>(&mut seen);
    check_method::<GetBaseline>(&mut seen);
    let telemetry = check_method::<GetTelemetry>(&mut seen);
    check_method::<GetHistory>(&mut seen);
    check_method::<Subscribe>(&mut seen);
    check_method::<Unsubscribe>(&mut seen);
    let report = check_method::<GetReport>(&mut seen).report;
    let history = check_method::<GetSystemHistory>(&mut seen);
    let settings = check_method::<GetSettings>(&mut seen);
    let stored = check_method::<SetAdapterRating>(&mut seen);
    let controls = check_method::<GetControls>(&mut seen);
    let applied = check_method::<Apply>(&mut seen);
    let reverted = check_method::<Revert>(&mut seen);
    let tuning = check_method::<GetTuningState>(&mut seen);
    let listed = check_method::<ListProfiles>(&mut seen).profiles;
    let stored_profile = check_method::<PutProfile>(&mut seen).profile;
    let deleted = check_method::<DeleteProfile>(&mut seen);
    let kept = check_method::<Keep>(&mut seen);
    let power = check_method::<GetPowerPolicies>(&mut seen);
    let ceiling = check_method::<GetOverride>(&mut seen).state;
    let taken = check_method::<PutFirmwareImage>(&mut seen);
    let written = check_method::<gt_ipc::methods::ApplyOverride>(&mut seen).state;
    let removed = check_method::<gt_ipc::methods::RemoveOverride>(&mut seen);
    // What was written is the app's own, and is in the key byte for byte.
    assert_eq!(written.status, OverrideStatus::Written);
    let own = written.own.as_ref().expect("a written override says what was written");
    assert!(own.proof && own.restart_needed);
    for value in &own.values {
        let in_key = written.key_values.iter().find(|k| k.name == value.name).expect("in the key");
        assert!(in_key.own && in_key.data_hex == value.data_hex, "{}", value.name);
        assert!(value.value < value.touches.factory, "the proof raises nothing");
    }
    assert_eq!(removed.state.status, OverrideStatus::None);
    assert!(removed.state.own.is_none() && removed.state.key_values.is_empty() && removed.left.is_empty());
    let kept_override = check_method::<gt_ipc::methods::KeepOverride>(&mut seen).state;
    assert_eq!(kept_override.status, OverrideStatus::Kept);
    assert!(kept_override.check.as_ref().is_some_and(|check| check.passed));
    assert!(kept_override.proof.as_ref().is_some_and(|proof| proof.passed));
    let own = kept_override.own.as_ref().expect("a kept override says what was written");
    assert!(!own.proof && !own.restart_needed);
    assert!(own.values.iter().all(|value| value.value > value.touches.factory));
    let foreign = check_method::<gt_ipc::methods::RemoveForeignOverride>(&mut seen);
    assert!(!foreign.removed.is_empty() && foreign.removed.iter().all(|value| !value.own));
    assert!(foreign.saved_as.is_some() && foreign.state.key_values.is_empty());
    // The driver may still hold what it loaded from them: the answer and the
    // state say that it has to load again, and the state is the pending
    // removal that `reload_driver` lets go of.
    assert!(foreign.load_needed);
    assert_eq!(foreign.state.status, OverrideStatus::RemovalPending);
    let named = foreign.state.foreign_removed.as_ref().expect("the state names the removal");
    assert!(named.load_needed && named.after_load.is_none());
    let removed_names: Vec<&str> = foreign.removed.iter().map(|value| value.name.as_str()).collect();
    assert_eq!(named.names, removed_names);
    assert_eq!(foreign.state.map.is_some(), foreign.state.no_map_reason.is_none());
    // An older service's answer has neither, and still reads.
    let mut older = serde_json::to_value(&foreign).unwrap();
    older.as_object_mut().unwrap().remove("load_needed");
    older["state"].as_object_mut().unwrap().remove("foreign_removed");
    let older: gt_ipc::methods::RemoveForeignOverrideResult = serde_json::from_value(older).unwrap();
    assert!(!older.load_needed && older.state.foreign_removed.is_none());
    // The `override` event carries the state `keep_override` returned.
    let name = "override.event.json";
    let event: Event = round_trip(name, &load(name));
    assert_eq!(event.event, gt_ipc::methods::OVERRIDE_EVENT);
    let data: gt_ipc::methods::OverrideEvent = round_trip(name, &event.data);
    assert_eq!(data.state, kept_override);
    assert_eq!(kept_override.keep_possible_in_s, None, "nothing waits for a kept override");
    // Inside the two minutes after a reload whose check passed at once: on
    // trial, and Keep possible in 115 s; otherwise the state of the keep.
    let name = "override_reload_guard.event.json";
    let event: Event = round_trip(name, &load(name));
    assert_eq!(event.event, gt_ipc::methods::OVERRIDE_EVENT);
    let guarded: gt_ipc::methods::OverrideEvent = round_trip(name, &event.data);
    assert_eq!(guarded.state.status, OverrideStatus::OnTrial);
    assert_eq!(guarded.state.keep_possible_in_s, Some(115));
    let mut same = guarded.state.clone();
    same.status = OverrideStatus::Kept;
    same.keep_possible_in_s = None;
    assert_eq!(same, kept_override);
    // An older service's state has no such field, and reads as waiting for nothing.
    let mut older = event.data["state"].clone();
    older.as_object_mut().unwrap().remove("keep_possible_in_s");
    let older: gt_core::OverrideState = serde_json::from_value(older).unwrap();
    assert_eq!(older.keep_possible_in_s, None);
    // A reload is answered while it is under way: the values are written, a
    // restart of Windows is no longer what they wait for, and the state
    // says when the reload began.
    let reload = check_method::<gt_ipc::methods::ReloadDriver>(&mut seen);
    assert_eq!(reload.answer, gt_core::ceiling::ReloadAnswer::Restarting);
    assert_eq!(reload.state.status, OverrideStatus::Written);
    assert!(reload.state.reload_begun_at_unix_s.is_some());
    assert!(kept_override.reload_begun_at_unix_s.is_none());
    let switched = check_method::<gt_ipc::methods::SetAllowUnvalidatedOverrides>(&mut seen);
    assert!(switched.settings.allow_unvalidated_overrides);
    let plan = check_method::<gt_ipc::methods::PlanOverride>(&mut seen).plan;
    // The plan's example obeys the rules: what it would write lies above
    // the factory value of the field it touches, and it cannot be applied
    // while something stands in the way.
    assert!(!plan.proof && !plan.can_apply());
    for value in &plan.values {
        assert!(value.value > value.touches.factory, "{}", value.name);
        assert_eq!(value.data_hex.len(), 28, "{}", value.name);
    }
    assert!(plan.warnings.iter().any(|w| w.acknowledged) && plan.warnings.iter().any(|w| !w.acknowledged));
    // The cap on the processor's frequency: nothing applied, then a cap of
    // 3000 MHz with what was there before, then cleared; and the event of a
    // cap that somebody else replaced.
    let cap = check_method::<gt_ipc::methods::GetCpuCap>(&mut seen).state;
    assert_eq!(cap.status, gt_core::cpu_cap::CpuCapStatus::None);
    assert_eq!((cap.floor_mhz, cap.step_mhz), (1_000, 100));
    assert!(cap.applied_mhz.is_none() && cap.before_mhz.is_none() && cap.highest_mhz.is_none());
    let capped = check_method::<gt_ipc::methods::SetCpuCap>(&mut seen).state;
    assert_eq!(capped.status, gt_core::cpu_cap::CpuCapStatus::Applied);
    assert_eq!(capped.applied_mhz, Some(3_000));
    assert_eq!(capped.mains_mhz, Some([3_000; 3]));
    assert_eq!(capped.before_mhz, cap.mains_mhz, "what a put-back writes is what was there");
    let cleared = check_method::<gt_ipc::methods::ClearCpuCap>(&mut seen).state;
    assert_eq!(cleared, cap, "cleared is as before");
    // The budget's numbers: nothing measured yet; a calibration of the
    // reserve begun; one cancelled; a reserve the user entered.
    use gt_core::budget::{CalibrationPhase, CalibrationStep, ReserveOrigin};
    let budget = check_method::<gt_ipc::methods::GetBudget>(&mut seen).state;
    assert!(budget.reserve.is_none() && budget.cpu_minimum.is_none() && budget.calibration.is_none());
    let begun = check_method::<gt_ipc::methods::StartCalibration>(&mut seen).state;
    let run = begun.calibration.expect("a calibration is under way");
    assert_eq!((run.step, run.phase), (CalibrationStep::Reserve, CalibrationPhase::Idle));
    assert_eq!(run.ends_at_unix_s - run.started_at_unix_s, 2 * u64::from(gt_core::budget::RESERVE_PHASE_SECONDS));
    let cancelled = check_method::<gt_ipc::methods::CancelCalibration>(&mut seen).state;
    assert!(cancelled.calibration.is_none());
    assert!(cancelled.last_calibration.is_some_and(|last| !last.stored));
    let entered = check_method::<gt_ipc::methods::SetSystemReserve>(&mut seen).state;
    let reserve = entered.reserve.expect("a reserve is stored");
    assert_eq!((reserve.mw, reserve.origin), (35_000, ReserveOrigin::Entered));
    // The clamp: off until it is switched on; switched on, holding the CPU
    // down; and a total draw limit of the user's own.
    use gt_core::budget::ClampStatus;
    assert!(!budget.enabled && budget.clamp.status == ClampStatus::Off);
    let on = check_method::<gt_ipc::methods::SetBudgetEnabled>(&mut seen).state;
    assert!(on.enabled);
    assert_eq!(on.clamp.status, ClampStatus::Holding);
    assert_eq!(on.clamp.allowance_mw, gt_core::budget::allowance_mw(330_000, 31_000));
    assert!(on.clamp.cap_mhz.is_some() && on.clamp.over_by_mw.is_none());
    let limited = check_method::<gt_ipc::methods::SetTotalDrawLimit>(&mut seen).state;
    assert_eq!(limited.total_draw_limit_mw, Some(300_000));
    assert_eq!(limited.clamp.allowance_mw, gt_core::budget::allowance_mw(300_000, 31_000));
    // The drain guard: watching with nothing learned; a limit it learned
    // and holds the allowance to; and that limit forgotten.
    use gt_core::guard::{GuardProof, GuardStatus};
    assert_eq!(on.guard.status, GuardStatus::Watching);
    assert!(on.guard.learned.is_none() && on.limit_in_use_mw == Some(330_000));
    assert_eq!(budget.guard.status, GuardStatus::Off);
    let forgotten = check_method::<gt_ipc::methods::ForgetLearnedLimit>(&mut seen).state;
    assert!(forgotten.guard.learned.is_none());
    assert_eq!(forgotten.limit_in_use_mw, Some(300_000));
    assert_eq!(forgotten.clamp.allowance_mw, gt_core::budget::allowance_mw(300_000, 31_000));
    // One check per method, so a new method cannot go without examples.
    assert_eq!(seen.len(), Method::ALL.len() * 2);
    // The `override` event's example was checked above, beside the state it carries.
    seen.insert("override.event.json".to_owned());
    seen.insert("override_reload_guard.event.json".to_owned());
    // The `budget` event: a calibration that ended with both numbers stored.
    let name = "budget.event.json";
    let event: Event = round_trip(name, &load(name));
    assert_eq!(event.event, gt_ipc::methods::BUDGET_EVENT);
    let data: gt_ipc::methods::BudgetEvent = round_trip(name, &event.data);
    let measured = data.state.reserve.expect("the event's example carries a measured reserve");
    assert_eq!(measured.origin, ReserveOrigin::Measured);
    assert_eq!(Some(measured.mw), measured.idle_mw.max(measured.loaded_mw), "the higher figure is stored");
    assert!(data.state.cpu_minimum.is_some() && data.state.last_calibration.is_some_and(|last| last.stored));
    // The event's example also carries a limit the guard learned, a sag
    // that has ended and a proof it did not learn from; the limit in use
    // is the learned one, and the would-hold allowance is worked from it.
    let guard = &data.state.guard;
    let learned = guard.learned.expect("the event's example carries a learned limit");
    assert_eq!(learned.proof, GuardProof::SecondSag);
    assert_eq!(
        Some(learned.mw),
        gt_core::guard::learned_limit_mw(learned.draw_mw, measured.mw, 330_000),
        "the example's learned limit follows the rule"
    );
    assert_eq!(data.state.limit_in_use_mw, Some(learned.mw));
    assert_eq!(data.state.clamp.allowance_mw, gt_core::budget::allowance_mw(learned.mw, measured.mw));
    let share = data.state.clamp.cpu_share_mw.expect("a share is left under the learned limit");
    // The band is that of the example's own limit in use, the learned one.
    let band = gt_core::budget::clamp_band_mw(learned.mw);
    assert_eq!(
        gt_core::budget::standing_cap(&data.state.cpu_curve, share, band),
        data.state.clamp.standing_cap_mhz.map(gt_core::budget::StandingCap::Cap),
        "the example's standing cap follows the learned limit"
    );
    let sag = guard.last_sag.expect("the event's example carries a sag");
    assert!(sag.fall_mv >= gt_core::guard::sag_mv(sag.resting_mv) && sag.ended_at_unix_s.is_some());
    assert_eq!(guard.not_learned.map(|not| not.proof), Some(GuardProof::Discharging));
    // A numbers' file that was read: no `file_unread` in any example, as an
    // older service sends none. One that could not be read: its reason.
    assert_eq!(data.state.file_unread, None);
    assert!(event.data["state"].get("file_unread").is_none());
    let mut unread = event.data["state"].clone();
    unread["file_unread"] = "the budget's numbers' file, budget.json, could not be read: it is damaged".into();
    let unread: gt_core::budget::BudgetState = round_trip(name, &unread);
    assert!(unread.file_unread.is_some_and(|why| why.contains("budget.json")));
    seen.insert(name.to_owned());
    // The `cpu_cap` event: a cap that somebody else replaced.
    let name = "cpu_cap.event.json";
    let event: Event = round_trip(name, &load(name));
    assert_eq!(event.event, gt_ipc::methods::CPU_CAP_EVENT);
    let data: gt_ipc::methods::CpuCapEvent = round_trip(name, &event.data);
    assert_eq!(data.state.status, gt_core::cpu_cap::CpuCapStatus::None);
    let incident = data.state.last_incident.expect("the event's example carries an incident");
    assert_eq!(incident.kind, gt_core::cpu_cap::CpuCapIncidentKind::Dropped);
    seen.insert(name.to_owned());
    assert!(deleted.deleted);
    check_profile_examples(&mut seen, &listed, &stored_profile, &kept);

    // The examples must obey the rules, not only parse.
    for set in [&system.system_capabilities, &report.system_capabilities] {
        assert!(set.is_scoped_to(CapabilityScope::System));
        let ids: Vec<CapabilityId> = set.iter().map(|c| c.id).collect();
        assert_eq!(ids, CapabilityId::system_scoped());
        // What the engine emits for a machine with a battery: read-only for
        // both, never `available` (nothing here can be changed yet).
        for capability in set.iter() {
            assert_eq!(capability.state, CapabilityState::ReadOnly, "{:?}", capability.id);
        }
    }
    assert!(system.gpus.iter().all(|g| g.capabilities.is_scoped_to(CapabilityScope::Gpu)));
    assert!(report.gpus.iter().all(|g| g.capabilities.is_scoped_to(CapabilityScope::Gpu)));
    let sample = telemetry.system.expect("the example carries a system sample");
    assert_eq!(sample.with_derived_battery_assist(), sample);
    for sample in &history.samples {
        assert_eq!(sample.with_derived_battery_assist(), *sample);
    }
    assert_eq!(history.battery_assist, BatteryAssistStats::from_samples(&history.samples));
    assert_eq!(settings.settings.adapter_rating_mw, None);
    assert!(settings.settings.validate().is_ok() && stored.settings.validate().is_ok());
    assert!(stored.settings.adapter_rating_mw.is_some());

    // The power examples obey the rules of a power reading. The example of
    // the method shows a laptop: no limit in the policy itself, and the
    // platform controller's target in force.
    check_power_reading(&power.power);
    let total = power.power.policy_with_role(PowerPolicyRole::TotalBoardPower).expect("a role");
    assert_eq!(total.current_raw, None);
    assert_eq!(power.power.limit_source, Some(PowerLimitSource::PlatformController));
    assert!(power.power.policies.iter().any(|policy| policy.placeholder));
    assert_eq!(power.errors.len(), 1, "one piece of the example could not be read");
    for gpu in &report.gpus {
        check_power_reading(&gpu.power);
    }
    assert!(report.gpus.iter().any(|gpu| gpu.power.is_empty()));

    // The override examples obey the rules of an override state. One shows
    // another tool's values in the key and in effect, with the field they
    // cover unconfirmed; the other a machine at factory, as the last piece
    // of an image finds it.
    check_override_state(&ceiling);
    let map = ceiling.map.as_ref().expect("the example has a map");
    assert_eq!(map.key_effect, KeyEffect::InEffect);
    let touched = ceiling.key_values[0].touches.expect("the first value covers a field");
    let covered = (PowerPolicyRole::TotalBoardPower, MapFieldKind::Maximum);
    assert_eq!((touched.role, touched.field), covered);
    assert!(ceiling.key_values[1].touches.is_none(), "it points at nothing the map names");
    assert!(!map.proves_factory());
    let after = taken.state.as_ref().expect("the last piece answers with the state");
    check_override_state(after);
    assert!(after.map.as_ref().is_some_and(|map| map.proves_factory()));
    assert_eq!(taken.received_bytes, taken.total_bytes);
    let name = "put_firmware_image.request.json";
    let request: Request = round_trip(name, &load(name));
    let piece: PutFirmwareImageParams = round_trip(name, &request.params);
    assert_eq!(piece.offset as usize + piece.data_hex.len() / 2, piece.total_bytes as usize);
    assert!(piece.data_hex.len() / 2 <= FIRMWARE_PIECE_MAX_BYTES);
    let image = after.image.as_ref().expect("the image that was taken");
    assert_eq!((piece.sha256.as_str(), piece.total_bytes), (image.sha256.as_str(), image.bytes));

    // The tuning examples obey the control model.
    for control in &controls.controls {
        assert_eq!(control.unit, control.id.unit(), "{}", control.id);
        assert_eq!(control.reduce_only, control.id.reduce_only(), "{}", control.id);
        if control.state.is_readable() {
            assert!(control.min <= control.max && control.current.is_some(), "{}", control.id);
        } else {
            // What cannot be read has no numbers, only its reason.
            let numbers = [control.min, control.max, control.step, control.current, control.applied];
            assert!(numbers.iter().all(Option::is_none), "{}", control.id);
            assert!(control.state.reason().is_some_and(|reason| !reason.is_empty()));
        }
    }
    let limit = &controls.controls[0];
    assert_eq!((limit.id, &limit.state), (ControlId::GpuTempLimit, &CapabilityState::Unverified));
    assert!(limit.note.is_some(), "an unverified control says what its first change means");
    assert_eq!(applied.state.status, TuningStatus::Applied);
    assert_eq!(applied.state.source, Some(TuningSource::Manual));
    assert_eq!(applied.first_confirmed, [ControlId::GpuTempLimit]);
    let (now, before) = (applied.state.applied.unwrap(), applied.state.before.unwrap());
    assert!(now.gpu_temp_limit_mc < before.gpu_temp_limit_mc, "the limit only goes down");
    assert_eq!(reverted.state.status, TuningStatus::None);
    assert_eq!(reverted.restored, before, "a revert puts back what the apply recorded");
    assert!(reverted.state.applied.is_none() && reverted.state.before.is_none());
    // After a drop nothing is applied, and the incident says what was found.
    assert_eq!(tuning.state.status, TuningStatus::None);
    assert_eq!(tuning.state.last_incident.unwrap().kind, IncidentKind::Dropped);

    let name = "error.response.json";
    let response: Response = round_trip(name, &load(name));
    assert!(!response.is_ok());
    seen.insert(name.to_owned());

    // One example per error code that has a meaning of its own on the wire.
    for (name, code) in [
        ("error.service_not_elevated.response.json", ErrorCode::ServiceNotElevated),
        ("error.starting.response.json", ErrorCode::Starting),
        ("error.busy.response.json", ErrorCode::Busy),
        ("error.out_of_range.response.json", ErrorCode::OutOfRange),
        ("error.not_available.response.json", ErrorCode::NotAvailable),
        ("error.readback_mismatch.response.json", ErrorCode::ReadbackMismatch),
        ("error.gpu_mismatch.response.json", ErrorCode::GpuMismatch),
        ("error.not_found.response.json", ErrorCode::NotFound),
    ] {
        let response: Response = round_trip(name, &load(name));
        let error = response.outcome.expect_err("the example is a refusal");
        assert_eq!(error.code, code, "{name}");
        assert!(!error.message.is_empty(), "{name}");
        seen.insert(name.to_owned());
    }

    // The sentence of the range refusal is the one the control model writes.
    let refusal: Response = round_trip("out_of_range", &load("error.out_of_range.response.json"));
    let out = TempLimitError::OutOfRange { value_mc: 90_000, min_mc: 75_000, max_mc: 87_000 };
    assert_eq!(refusal.outcome.unwrap_err().message, out.to_string());

    let name = "tuning.event.json";
    let event: Event = round_trip(name, &load(name));
    assert_eq!(event.event, TUNING_EVENT);
    let data: TuningEvent = round_trip(name, &event.data);
    assert_eq!(data.state, applied.state, "the event carries the state the apply returned");
    seen.insert(name.to_owned());

    let name = "telemetry.event.json";
    let event: Event = round_trip(name, &load(name));
    assert_eq!(event.event, TELEMETRY_EVENT);
    round_trip::<TelemetryEvent>(name, &event.data);
    seen.insert(name.to_owned());

    let name = "system_telemetry.event.json";
    let event: Event = round_trip(name, &load(name));
    assert_eq!(event.event, SYSTEM_TELEMETRY_EVENT);
    let data: SystemTelemetryEvent = round_trip(name, &event.data);
    assert_eq!(data.sample.with_derived_battery_assist(), data.sample);
    seen.insert(name.to_owned());

    // A file nobody checks would be an untested example.
    let on_disk: BTreeSet<String> = std::fs::read_dir(schemas_dir())
        .expect("schemas directory")
        .map(|entry| entry.expect("directory entry").file_name().to_string_lossy().into_owned())
        .filter(|file| file.ends_with(".json"))
        .collect();
    assert_eq!(on_disk, seen);
}

#[test]
fn method_names_are_unique_and_match_their_serde_form() {
    for method in Method::ALL {
        assert_eq!(Method::from_name(method.name()), Some(method));
        assert_eq!(serde_json::to_value(method).unwrap(), Value::from(method.name()));
        assert_eq!(method.is_mutating(), method.access() != Access::Read);
    }
    assert_eq!(Method::from_name("set_power_limit"), None);
}

#[test]
fn access_levels_follow_the_contract() {
    for method in Method::ALL {
        let expected = match method {
            Method::SetAdapterRating
            | Method::StartCalibration
            | Method::CancelCalibration
            | Method::SetSystemReserve
            | Method::SetBudgetEnabled
            | Method::SetTotalDrawLimit
            | Method::ForgetLearnedLimit => Access::Configure,
            // The two methods that change hardware, within its own limits,
            // and the three that change the stored profiles.
            Method::Apply
            | Method::Revert
            | Method::PutProfile
            | Method::DeleteProfile
            | Method::Keep
            | Method::SetCpuCap
            | Method::ClearCpuCap => Access::Tune,
            // The first step towards a change beyond factory limits.
            Method::PutFirmwareImage
            | Method::ApplyOverride
            | Method::RemoveOverride
            | Method::KeepOverride
            | Method::SetAllowUnvalidatedOverrides
            | Method::RemoveForeignOverride
            | Method::ReloadDriver => Access::Override,
            _ => Access::Read,
        };
        assert_eq!(method.access(), expected, "{}", method.name());
    }
    // Reading the controls, the tuning state, the profiles and the power
    // policies is open to every client.
    assert_eq!(Method::GetPowerPolicies.access(), Access::Read);
    assert_eq!(Method::GetControls.access(), Access::Read);
    assert_eq!(Method::GetTuningState.access(), Access::Read);
    assert_eq!(Method::ListProfiles.access(), Access::Read);
    // Three methods need an elevated administrator: sending a firmware
    // image, and writing and removing an override. Reading the override's
    // state and planning are open to every client.
    let beyond: Vec<Method> =
        Method::ALL.into_iter().filter(|m| m.access() == Access::Override).collect();
    let expected = [
        Method::PutFirmwareImage,
        Method::ApplyOverride,
        Method::RemoveOverride,
        Method::KeepOverride,
        Method::SetAllowUnvalidatedOverrides,
        Method::RemoveForeignOverride,
        Method::ReloadDriver,
    ];
    assert_eq!(beyond, expected);
    assert_eq!(Method::PlanOverride.access(), Access::Read);
    assert_eq!(Method::GetOverride.access(), Access::Read);
    assert_eq!(Access::ALL, [Access::Read, Access::Configure, Access::Tune, Access::Override]);
    assert!(Access::ALL.windows(2).all(|pair| pair[0] < pair[1]));
    for level in Access::ALL {
        assert!(Access::Override.allows(level), "{level:?}");
        assert_eq!(level.allows(Access::Override), level == Access::Override, "{level:?}");
    }
    for (held, required, allowed) in [
        (Access::Read, Access::Read, true),
        (Access::Read, Access::Configure, false),
        (Access::Read, Access::Tune, false),
        (Access::Configure, Access::Read, true),
        (Access::Configure, Access::Configure, true),
        (Access::Configure, Access::Tune, false),
        (Access::Tune, Access::Read, true),
        (Access::Tune, Access::Configure, true),
        (Access::Tune, Access::Tune, true),
    ] {
        assert_eq!(held.allows(required), allowed, "{held:?} for {required:?}");
    }
    assert_eq!(
        serde_json::to_value(Access::ALL).unwrap(),
        serde_json::json!(["read", "configure", "tune", "override"])
    );
}

#[test]
fn apply_takes_values_or_a_profile_and_refuses_a_control_it_does_not_know() {
    let parse = |text: &str| serde_json::from_str::<ApplyParams>(text);
    let g0 = || GpuId::new("g0");
    let values = TuningValues { gpu_temp_limit_mc: Some(80_000), ..TuningValues::default() };
    let limit = parse(r#"{"gpu":"g0","values":{"gpu_temp_limit_mc":80000}}"#).unwrap();
    assert_eq!(limit, ApplyParams::values(g0(), values));
    assert_eq!(limit.what, ApplyWhat::Values(values));
    // Values that name nothing parse; the service has nothing to apply then.
    let nothing = parse(r#"{"gpu":"g0","values":{}}"#).unwrap();
    assert_eq!(nothing.what, ApplyWhat::Values(TuningValues::default()));
    // A profile is named by its id; whether there is one is the service's
    // to say, not the parser's.
    let profile = parse(r#"{"gpu":"g0","profile":"p-3f9a1c0e5b7d2a41"}"#).unwrap();
    assert_eq!(profile, ApplyParams::profile(g0(), "p-3f9a1c0e5b7d2a41"));
    assert_eq!(profile.what, ApplyWhat::Profile("p-3f9a1c0e5b7d2a41".into()));
    // Each form is sent as it was read: the other field is left out.
    assert_eq!(
        serde_json::to_string(&limit).unwrap(),
        r#"{"gpu":"g0","values":{"gpu_temp_limit_mc":80000}}"#
    );
    assert_eq!(
        serde_json::to_string(&profile).unwrap(),
        r#"{"gpu":"g0","profile":"p-3f9a1c0e5b7d2a41"}"#
    );
    // Exactly one of the two: both, or neither, is refused, and the reason
    // says which rule was broken.
    let both = r#"{"gpu":"g0","values":{"gpu_temp_limit_mc":80000},"profile":"p-3f9a1c0e5b7d2a41"}"#;
    let refused = parse(both).unwrap_err().to_string();
    assert!(refused.contains("either `values` or `profile`, not both"), "{refused}");
    let refused = parse(r#"{"gpu":"g0"}"#).unwrap_err().to_string();
    assert!(refused.contains("needs either `values` or `profile`"), "{refused}");
    // A field that is `null` counts as left out, so it cannot stand in for
    // "apply nothing".
    assert!(parse(r#"{"gpu":"g0","values":null}"#).is_err());
    assert!(parse(r#"{"gpu":"g0","values":null,"profile":null}"#).is_err());
    // Leaving the GPU out, or naming a control this build does not know, is
    // refused rather than applied in part.
    assert!(parse(r#"{"values":{"gpu_temp_limit_mc":80000}}"#).is_err());
    assert!(parse(r#"{"profile":"p-3f9a1c0e5b7d2a41"}"#).is_err());
    assert!(parse(r#"{"gpu":"g0","values":{"core_voltage_uv":900000}}"#).is_err());
    assert!(parse(r#"{"gpu":"g0","values":{"gpu_temp_limit_mc":"80"}}"#).is_err());
    assert!(parse(r#"{"gpu":"g0","profile":7}"#).is_err());
}

#[test]
fn set_adapter_rating_needs_the_field_but_accepts_null() {
    let parse = |text: &str| serde_json::from_str::<SetAdapterRatingParams>(text);
    assert_eq!(parse(r#"{"rating_mw":null}"#).unwrap().rating_mw, None);
    assert_eq!(parse(r#"{"rating_mw":330000}"#).unwrap().rating_mw, Some(330_000));
    // Leaving the field out must not read as "clear the rating".
    assert!(parse("{}").is_err());
    assert!(parse(r#"{"rating_mw":-1}"#).is_err());
    let cleared = SetAdapterRatingParams { rating_mw: None };
    assert_eq!(serde_json::to_string(&cleared).unwrap(), r#"{"rating_mw":null}"#);
}
