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
        assert_eq!(profile.can_apply_automatically, profile.values.safe_for_start_up(), "{name}");
        assert!(!profile.automatic.any() || profile.can_apply_automatically, "{name}");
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
            assert!(!(same_model && profile.automatic.any() && other.automatic.any()));
        }
    }

    // `put_profile`: the answer is the draft, stored under a new id.
    let request: Request = round_trip("put_profile", &load("put_profile.request.json"));
    let draft = round_trip::<PutProfileParams>("put_profile", &request.params).profile;
    assert_eq!(draft.id, None, "the example creates a profile");
    let gpu = draft.gpu.clone().expect("a new profile names the GPU it is for");
    assert_eq!((&stored.name, stored.values), (&draft.name, draft.values));
    assert_eq!(stored.automatic.any(), draft.automatic.any());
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

/// The fans' examples: an `apply` of a fixed speed and its answer, the
/// control `fans` as `get_controls` shows it after that apply, and a profile
/// that holds a fan curve. Each is a message of a method that has its own
/// examples already, so each is checked here by hand.
fn check_fans_examples(seen: &mut BTreeSet<String>) {
    use gt_core::{FanPolicy, FanSetting};
    let result = |name: &str| -> Value {
        let response: Response = round_trip(name, &load(name));
        response.outcome.unwrap_or_else(|e| panic!("{name}: {}", e.message))
    };

    let name = "apply_fans.request.json";
    let request: Request = round_trip(name, &load(name));
    assert_eq!(Method::from_name(&request.method), Some(Method::Apply));
    let params: ApplyParams = round_trip(name, &request.params);
    let ApplyWhat::Values(values) = params.what else { panic!("{name}: values are expected") };
    let fixed = FanSetting::Fixed { percent: 60 };
    assert_eq!(values, TuningValues { fans: Some(fixed), ..TuningValues::default() });
    seen.insert(name.to_owned());

    let name = "apply_fans.response.json";
    let applied: ApplyResult = round_trip(name, &result(name));
    assert_eq!(applied.state.applied, Some(values));
    let before = applied.state.before.expect("what was there");
    assert_eq!(before.fans, Some(FanSetting::Automatic));
    assert_eq!(applied.first_confirmed, [ControlId::Fans]);
    seen.insert(name.to_owned());

    let name = "get_controls_fans.response.json";
    let controls: gt_ipc::methods::GetControlsResult = round_trip(name, &result(name));
    let [fans] = controls.controls.as_slice() else { panic!("{name}: the control `fans` alone") };
    assert_eq!((fans.id, fans.unit, fans.step), (ControlId::Fans, ControlId::Fans.unit(), Some(1)));
    // The fans have no one number: what they hold is in `fans`.
    assert_eq!((fans.current, fans.applied), (None, None));
    let info = fans.fans.as_ref().expect("what the fans hold");
    assert_eq!((info.setting, info.applied), (Some(fixed), Some(fixed)));
    assert!(info.fans.iter().all(|fan| fan.policy == Some(FanPolicy::Manual)));
    assert!(info.fans.iter().all(|fan| fan.target_percent == Some(60)));
    // The service's loop holds the speed it commanded; the guard never acted.
    assert_eq!((info.commanded_percent, info.guard_holds, info.guard_times), (Some(60), false, 0));
    assert_eq!((info.guard_last_at_unix_s, info.not_given_back.as_deref()), (None, None));
    seen.insert(name.to_owned());

    let name = "put_profile_fans.request.json";
    let request: Request = round_trip(name, &load(name));
    assert_eq!(Method::from_name(&request.method), Some(Method::PutProfile));
    let draft = round_trip::<PutProfileParams>(name, &request.params).profile;
    let curve = draft.values.fans.expect("a fan setting");
    assert!(matches!(curve, FanSetting::Curve { .. }), "{curve:?}");
    // A profile may hold a curve, which the service's loop runs; with the
    // guard watching it, it may be applied at start.
    assert!(!draft.automatic.any() && draft.values.safe_for_start_up());
    seen.insert(name.to_owned());
}

/// The V/F curve's examples: an `apply` of an offset of +45 MHz as points
/// and its answer, the control `vf_curve` as `get_controls` shows it after
/// that apply, and a profile that holds a curve; then the same with a shape
/// (+45 MHz, a voltage limit at 470 mV) in place of the points. A short
/// curve of five points keeps them readable; a real one has a hundred or
/// more, and its step is worked out from them (a curve this short has the
/// step of 1 MHz). Each is a message of a method that has its own examples
/// already, so each is checked here by hand.
fn check_vf_curve_examples(seen: &mut BTreeSet<String>) {
    use gt_core::{VfOffset, VfOffsets, VfSetting, VfShape, VfShapeSetting};
    let result = |name: &str| -> Value {
        let response: Response = round_trip(name, &load(name));
        response.outcome.unwrap_or_else(|e| panic!("{name}: {}", e.message))
    };
    let offsets = |khz: [i32; 4]| {
        let points: Vec<VfOffset> =
            (1..=4).zip(khz).map(|(index, offset_khz)| VfOffset { index, offset_khz }).collect();
        VfOffsets::new(&points).unwrap()
    };
    let at = |khz: i32| offsets([khz; 4]);
    let curve = |values: Option<VfSetting>| TuningValues { vf_curve: values, ..TuningValues::default() };
    let asked = VfShapeSetting { offset_khz: 45_000, limit_uv: Some(470_000) };
    // The shape made on the example's curve: +45 MHz up to 470 mV, and the
    // points above it at 285 MHz, the frequency of point 2 with the offset.
    let made = VfSetting::made(offsets([45_000, 45_000, 30_000, 0]), asked);

    let name = "apply_vf_curve.request.json";
    let request: Request = round_trip(name, &load(name));
    assert_eq!(Method::from_name(&request.method), Some(Method::Apply));
    let params: ApplyParams = round_trip(name, &request.params);
    let ApplyWhat::Values(values) = params.what else { panic!("{name}: values are expected") };
    assert_eq!(values, curve(Some(at(45_000).into())));
    seen.insert(name.to_owned());

    let name = "apply_vf_curve.response.json";
    let applied: ApplyResult = round_trip(name, &result(name));
    assert_eq!(applied.state.applied, Some(values));
    let before = applied.state.before.expect("what was there");
    assert_eq!(before.vf_curve, Some(at(0).into()));
    assert_eq!(applied.first_confirmed, [ControlId::VfCurve]);
    seen.insert(name.to_owned());

    let name = "apply_vf_curve_shape.request.json";
    let request: Request = round_trip(name, &load(name));
    assert_eq!(Method::from_name(&request.method), Some(Method::Apply));
    let params: ApplyParams = round_trip(name, &request.params);
    let ApplyWhat::Values(values) = params.what else { panic!("{name}: values are expected") };
    assert_eq!(values, curve(Some(asked.into())));
    seen.insert(name.to_owned());

    // Applied: the offsets written, with the shape they were made from.
    let name = "apply_vf_curve_shape.response.json";
    let applied: ApplyResult = round_trip(name, &result(name));
    assert_eq!(applied.state.applied, Some(curve(Some(made))));
    assert_eq!(applied.state.before.expect("what was there").vf_curve, Some(at(0).into()));
    seen.insert(name.to_owned());

    let control = |name: &str| {
        let controls: gt_ipc::methods::GetControlsResult = round_trip(name, &result(name));
        let [vf] = controls.controls.as_slice() else { panic!("{name}: the control `vf_curve` alone") };
        let id = ControlId::VfCurve;
        assert_eq!((vf.id, vf.unit), (id, id.unit()));
        // The curve has no one number: what it holds is in `vf_curve`.
        assert_eq!((vf.current, vf.applied), (None, None));
        let info = vf.vf_curve.clone().expect("what the curve holds");
        // The step is the curve's own, and the range the driver's brought
        // inward to it.
        let step = vf.step.expect("a step");
        let points: Vec<_> = info.curve(step).points;
        assert_eq!(step, gt_core::vf_step_khz(&points));
        assert_eq!((vf.min, vf.max), (Some(-1_000_000), Some(1_000_000)));
        assert_eq!(gt_core::inward_range(-1_000_000, 1_000_000, step), (-1_000_000, 1_000_000));
        // The points agree with the offsets, and the fixed first point has
        // none.
        assert_eq!(VfOffsets::in_force(&info.curve(step)), info.offsets);
        assert!(!info.points[0].editable && info.points[0].offset_khz.is_none());
        (info, step)
    };

    let name = "get_controls_vf_curve.response.json";
    let (info, step) = control(name);
    assert_eq!((info.offsets, info.applied), (Some(at(45_000)), Some(at(45_000).into())));
    assert_eq!(gt_core::shape_of(&info.curve(step), &at(45_000)), VfShape::Offset { offset_khz: 45_000 });
    assert_eq!(info.name(step), Some(VfShape::Offset { offset_khz: 45_000 }));
    seen.insert(name.to_owned());

    let name = "get_controls_vf_curve_shape.response.json";
    let (info, step) = control(name);
    assert_eq!((info.offsets, info.applied), (made.offsets(), Some(made)));
    // The shape made afresh on the GPU's own curve gives the offsets shown.
    assert_eq!(gt_core::make_shape(&info.curve(step), asked), Ok(made));
    // Named by the shape while the offsets in force are those written.
    assert_eq!(info.name(step), Some(VfShape::Limit { offset_khz: 45_000, limit_uv: 470_000 }));
    seen.insert(name.to_owned());

    for (name, holds) in [
        ("put_profile_vf_curve.request.json", curve(Some(offsets([0, 0, 30_000, 30_000]).into()))),
        ("put_profile_vf_curve_shape.request.json", curve(Some(asked.into()))),
    ] {
        let request: Request = round_trip(name, &load(name));
        assert_eq!(Method::from_name(&request.method), Some(Method::PutProfile));
        let draft = round_trip::<PutProfileParams>(name, &request.params).profile;
        assert_eq!(draft.values, holds, "{name}");
        // A clock can make the GPU unstable: such a profile is never applied
        // at start.
        assert!(!draft.automatic.any() && !draft.values.safe_for_start_up());
        seen.insert(name.to_owned());
    }
}

/// The frame times: an answer continues where the one before ended.
fn check_frames(seen: &mut BTreeSet<String>) {
    use gt_ipc::methods as m;

    let answer = check_method::<m::GetFrames>(seen);
    let asked: m::GetFramesParams =
        serde_json::from_value(load("get_frames.request.json")["params"].clone()).unwrap();
    assert_eq!(answer.series, asked.series);
    assert_eq!(answer.next, asked.after + answer.frames_us.len() as u64);
    // The first question names the program and nothing else.
    let first: m::GetFramesParams = serde_json::from_str(r#"{"pid": 8}"#).unwrap();
    assert_eq!(first, m::GetFramesParams { pid: 8, series: 0, after: 0 });
}

/// The history: every list has one entry for each point, and an answer goes
/// on after what the client has.
fn check_trend(seen: &mut BTreeSet<String>) {
    use gt_ipc::methods as m;

    let answer = check_method::<m::GetTrend>(seen);
    let asked: m::GetTrendParams =
        serde_json::from_value(load("get_trend.request.json")["params"].clone()).unwrap();
    assert_eq!((&answer.gpu, answer.step_ms), (&asked.gpu, asked.span.step_ms()));
    assert!(answer.from_ms.iter().all(|from| Some(*from) > asked.since_ms));
    assert!(answer.from_ms.iter().all(|from| from % answer.step_ms == 0));
    let points = answer.from_ms.len();
    let columns = [
        &answer.core_temp_mc,
        &answer.power_mw,
        &answer.core_clock_khz,
        &answer.gpu_util_percent,
        &answer.fan_rpm,
        &answer.fan_percent,
    ];
    for column in columns {
        assert_eq!((column.avg.len(), column.max.len()), (points, points));
        assert!(column.avg.iter().zip(&column.max).all(|(avg, max)| avg <= max));
    }
    assert_eq!((answer.temp_limit_mc.len(), answer.power_limit_mw.len()), (points, points));
    assert_eq!(answer.used.len(), points);
    for held in &answer.held_by {
        assert_eq!(held.samples.len(), points);
        assert!(held.samples.iter().zip(&answer.used).all(|(held, used)| held <= used));
    }
}

/// The six methods of the tests of a tune.
fn check_validation_methods(seen: &mut BTreeSet<String>) {
    use gt_core::validation::{LoadEnd, TestOutcome};
    use gt_ipc::methods as m;

    let shown = check_method::<m::GetTest>(seen).state;
    let run = shown.run.expect("a test is under way");
    assert_eq!((run.seconds, run.stopping), (gt_core::validation::STABILITY_MOST_SECONDS, false));
    let begun = check_method::<m::StartTest>(seen);
    let first = begun.state.run.expect("it has begun");
    assert_eq!((begun.id, begun.seconds, first.phase), (first.id, first.seconds, None));
    assert!(begun.pci.is_some());
    assert!(!check_method::<m::ReportTest>(seen).stop);
    assert!(!check_method::<m::SwitchTest>(seen).stop);
    let asked: m::EndTestParams =
        serde_json::from_value(load("end_test.request.json")["params"].clone()).unwrap();
    assert_eq!(asked.end, LoadEnd::Wrong);
    let ended = check_method::<m::EndTest>(seen);
    assert_eq!(ended.result.outcome, TestOutcome::Failed);
    assert!(ended.state.run.is_none());
    // Its own settings, and a tune: the second is the one that has ended.
    let [own, tune] = &ended.state.results[..] else { panic!("two results") };
    assert!(own.values.is_none() && own.profile.is_none());
    assert_eq!((tune.values.is_some(), &tune.result), (true, &ended.result));
    assert!(check_method::<m::CancelTest>(seen).state.run.is_some_and(|run| run.stopping));
}

/// The five methods of the auto-tuner's search.
fn check_search_methods(seen: &mut BTreeSet<String>) {
    use gt_core::search::{LoadWork, SearchStage, SearchState, SearchStep};
    use gt_core::validation::TestKind;
    use gt_ipc::methods as m;

    let shown = check_method::<m::GetSearch>(seen).state;
    let run = shown.run.clone().expect("a search is under way");
    assert_eq!((run.stage, run.held_khz), (SearchStage::Climbing, Some(30_000)));
    let begun = check_method::<m::StartSearch>(seen);
    let first = begun.state.run.expect("it has begun");
    assert_eq!((begun.id, first.stage, first.offset_khz), (first.id, SearchStage::Settling, 0));
    assert!(begun.pci.is_some());
    // An older or simpler client does not name `resume`.
    let asked: m::StartSearchParams =
        serde_json::from_str(r#"{"gpu":"g","goal":"faster","load_version":"1"}"#).unwrap();
    assert!(!asked.resume);
    let next = check_method::<m::NextSearchStep>(seen);
    assert_eq!(next.state, shown);
    let SearchStep::Test { id, kind, work, .. } = next.step else { panic!("a test") };
    assert_eq!((id != run.id, kind, work), (true, TestKind::Check, LoadWork::Hard));
    assert!(check_method::<m::CancelSearch>(seen).state.run.is_some_and(|run| run.stopping));
    assert_eq!(check_method::<m::DiscardSearch>(seen).state, SearchState::default());
}

/// A search that was cut short, one that found something, and the event.
fn check_search_examples(seen: &mut BTreeSet<String>) {
    use gt_core::search::{SearchFault, SearchGoal, SearchOutcome, SearchStage, SearchStep};
    use gt_ipc::methods as m;

    // The machine went down under the first; the user stopped the second.
    let examples = [("get_search_left.response.json", false), ("get_search_stopped.response.json", true)];
    for (name, stopped) in examples {
        let response: Response = round_trip(name, &load(name));
        let state = round_trip::<m::GetSearchResult>(name, &response.outcome.expect("a state")).state;
        assert!(state.run.is_none());
        assert!(state.left.is_some_and(|left| left.offset_khz > 0 && left.stopped == stopped));
        seen.insert(name.to_owned());
    }

    // One for less power: what it found, and what failed, with the limits.
    let name = "get_search_quieter.response.json";
    let response: Response = round_trip(name, &load(name));
    let state = round_trip::<m::GetSearchResult>(name, &response.outcome.expect("a state")).state;
    let last = state.last.expect("it has ended");
    assert_eq!((last.goal, last.outcome), (SearchGoal::Quieter, SearchOutcome::Found));
    assert!(last.limit_uv.is_some() && last.power_limit_mw > last.failures[1].power_limit_mw);
    seen.insert(name.to_owned());

    let name = "search_fitting.event.json";
    let event: Event = round_trip(name, &load(name));
    let run = round_trip::<m::SearchEvent>(name, &event.data).state.run.expect("it goes on");
    assert_eq!((run.goal, run.stage), (SearchGoal::Quieter, SearchStage::Fitting));
    assert!(run.limit_uv.is_some() && run.power_limit_mw.is_some());
    seen.insert(name.to_owned());

    // One for the memory clock: how much faster the memory got on the way.
    let name = "search_memory.event.json";
    let event: Event = round_trip(name, &load(name));
    let run = round_trip::<m::SearchEvent>(name, &event.data).state.run.expect("it goes on");
    assert_eq!((run.goal, run.stage), (SearchGoal::Memory, SearchStage::Climbing));
    assert!(run.held_khz < Some(run.offset_khz) && run.memory_gain_hundredths > Some(0));
    seen.insert(name.to_owned());

    let name = "next_search_step_done.response.json";
    let response: Response = round_trip(name, &load(name));
    let last = round_trip::<m::NextSearchStepResult>(name, &response.outcome.expect("a step"));
    let SearchStep::Done { result } = last.step else { panic!("it has ended") };
    assert_eq!((result.outcome, result.failures[0].fault), (SearchOutcome::Found, SearchFault::Reset));
    assert!(result.profile.is_some() && result.offset_khz < Some(result.failures[0].offset_khz));
    assert_eq!(last.state.last, Some(result));
    seen.insert(name.to_owned());

    let name = "search.event.json";
    let event: Event = round_trip(name, &load(name));
    assert_eq!(event.event, m::SEARCH_EVENT);
    let run = round_trip::<m::SearchEvent>(name, &event.data).state.run.expect("it goes on");
    assert_eq!((run.stage, run.offset_khz), (SearchStage::Recovering, 0));
    seen.insert(name.to_owned());
}

/// The end of a comparison, their event, and a profile with a result.
fn check_validation_examples(seen: &mut BTreeSet<String>) {
    use gt_core::validation::TestOutcome;
    use gt_ipc::methods as m;

    // The end of a step of a search for the memory clock.
    let name = "end_test_memory.request.json";
    let request: Request = round_trip(name, &load(name));
    let asked = round_trip::<m::EndTestParams>(name, &request.params);
    assert!(asked.memory_bytes_per_s.is_some() && asked.measured.is_none());
    seen.insert(name.to_owned());

    // A comparison: what the client hands on, and what the service makes of it.
    let name = "end_test_comparison.request.json";
    let request: Request = round_trip(name, &load(name));
    let asked = round_trip::<m::EndTestParams>(name, &request.params);
    let [full, narrow, memory] =
        asked.measured.expect("it measured").differences().expect("it ran to its end");
    seen.insert(name.to_owned());
    let name = "end_test_comparison.response.json";
    let response: Response = round_trip(name, &load(name));
    let result = round_trip::<m::EndTestResult>(name, &response.outcome.expect("a result"));
    assert_eq!(result.result.outcome, TestOutcome::Measured);
    let came_to = result.result.comparison.expect("a comparison");
    assert_eq!([came_to.full, came_to.narrow, came_to.memory], [full, narrow, memory]);
    assert!(full.clear && narrow.clear && !memory.clear);
    seen.insert(name.to_owned());

    let name = "test.event.json";
    let event: Event = round_trip(name, &load(name));
    assert_eq!(event.event, m::TEST_EVENT);
    round_trip::<m::TestEvent>(name, &event.data);
    seen.insert(name.to_owned());

    let name = "list_profiles_tested.response.json";
    let response: Response = round_trip(name, &load(name));
    let result = response.outcome.expect("a list");
    let list = round_trip::<m::ListProfilesResult>(name, &result);
    let profile = &list.profiles[0];
    assert!(profile.needs_its_test() && profile.tests.stability_passed());
    assert!(profile.automatic.any() && profile.can_apply_automatically);
    seen.insert(name.to_owned());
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
    // A read from the driver is possible, or the sentence says why not.
    assert_eq!(state.image_read.possible, state.image_read.reason.is_none());
    // With values in the key it is never possible.
    if !state.key_values.is_empty() {
        assert!(!state.image_read.possible);
    }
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
    let read = check_method::<gt_ipc::methods::ReadFirmwareImage>(&mut seen);
    // The read kept an image from the driver, which says so; the state is
    // what a taken image gives otherwise.
    assert!(read.read);
    check_override_state(&read.state);
    let from_driver = read.state.image.as_ref().expect("the image that was read");
    assert_eq!(from_driver.source, gt_core::ImageSource::Driver);
    let mut as_a_file = read.state.clone();
    as_a_file.image.as_mut().unwrap().source = gt_core::ImageSource::File;
    assert_eq!(Some(&as_a_file), taken.state.as_ref());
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
    // A limit for each group of cores (since 2026-12-03): one asked for by
    // class, one taken away; the class without a limit is not written.
    let name = "set_cpu_limits.request.json";
    let request: Request = round_trip(name, &load(name));
    assert_eq!(Method::from_name(&request.method), Some(Method::SetCpuCap));
    let params: gt_ipc::methods::SetCpuCapParams = round_trip(name, &request.params);
    let Ok(gt_ipc::methods::CpuCapAsk::Limits(asked)) = params.ask() else {
        panic!("{name}: limits are expected")
    };
    let mut limits_examples = vec![name.to_owned()];
    let name = "set_cpu_limits.response.json";
    let response: Response = round_trip(name, &load(name));
    assert_eq!(response.id, request.id, "{name}: id must match the request");
    let result = response.outcome.unwrap_or_else(|e| panic!("{name}: {}", e.message));
    let limited: gt_ipc::methods::SetCpuCapResult = round_trip(name, &result);
    let groups = limited.state.groups.expect("the groups of cores");
    for limit in &asked {
        let group = groups.iter().find(|group| group.class == limit.class).expect("a group");
        assert_eq!(group.limit_mhz, limit.mhz);
        assert_eq!(group.written_mhz, limit.mhz);
    }
    limits_examples.push(name.to_owned());
    // A state with holds: the plan holds the lower of the limit and the hold.
    let name = "get_cpu_cap_held.response.json";
    let response: Response = round_trip(name, &load(name));
    let result = response.outcome.unwrap_or_else(|e| panic!("{name}: {}", e.message));
    let held: gt_ipc::methods::GetCpuCapResult = round_trip(name, &result);
    for group in held.state.groups.expect("the groups of cores") {
        let lower = match (group.limit_mhz, group.guard_mhz) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        assert_eq!(group.written_mhz, lower, "class {}", group.class);
    }
    limits_examples.push(name.to_owned());
    // The budget's numbers: nothing measured yet; a calibration of the
    // reserve begun; one cancelled; a reserve the user entered.
    use gt_core::budget::{CalibrationPhase, CalibrationStep, ReserveOrigin};
    let budget = check_method::<gt_ipc::methods::GetBudget>(&mut seen).state;
    assert!(budget.reserve.is_none() && budget.calibration.is_none() && budget.measured.is_none());
    assert_eq!(budget.missing, ["No adapter rating.", "No system reserve."]);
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
    // Switched on: the guard watches; a total draw limit of the user's own,
    // and the guard settling after it.
    use gt_core::guard::{DrainSign, GuardStatus};
    assert!(!budget.enabled && budget.guard.status == GuardStatus::Off);
    let on = check_method::<gt_ipc::methods::SetBudgetEnabled>(&mut seen).state;
    assert!(on.enabled && on.missing.is_empty());
    assert_eq!((on.guard.status, on.limit_in_use_mw), (GuardStatus::Watching, Some(330_000)));
    let limited = check_method::<gt_ipc::methods::SetTotalDrawLimit>(&mut seen).state;
    assert_eq!((limited.total_draw_limit_mw, limited.limit_in_use_mw), (Some(300_000), Some(300_000)));
    assert_eq!(limited.guard.status, GuardStatus::Settling);
    assert!(limited.guard.settling_until_unix_s.is_some());
    // Every measured total in an example is the sum of its parts.
    for state in [&entered, &on, &limited] {
        let m = state.measured.as_ref().expect("a measured total");
        assert_eq!(m.total_mw, Some(m.cpu_mw.unwrap() + m.gpus_mw.unwrap() + m.reserve_mw));
        assert_eq!(Some(m.limit_mw), state.limit_in_use_mw);
    }
    check_frames(&mut seen);
    check_trend(&mut seen);
    check_validation_methods(&mut seen);
    check_search_methods(&mut seen);
    // One check per method, so a new method cannot go without examples.
    assert_eq!(seen.len(), Method::ALL.len() * 2);
    seen.extend(limits_examples);
    // The guard's states (rules 13 to 19): stepping down, holding with a
    // doubled wait, rising, cannot watch, and a newest drain after a hold
    // that reached the floor and set a raised limit aside.
    let guard_state = |name: &str| -> gt_core::budget::BudgetState {
        let response: Response = round_trip(name, &load(name));
        let result = response.outcome.unwrap_or_else(|e| panic!("{name}: {}", e.message));
        round_trip::<gt_ipc::methods::GetBudgetResult>(name, &result).state
    };
    let stepping = guard_state("get_budget_stepping_down.response.json");
    assert_eq!(stepping.guard.status, GuardStatus::SteppingDown);
    let hold = stepping.guard.hold.as_ref().expect("a hold");
    assert_eq!(hold.stay_s, gt_core::guard::HOLD_STAY_SECONDS);
    assert_eq!(stepping.guard.last_drain.as_ref().map(|drain| drain.sign), Some(DrainSign::Sag));
    let holding = guard_state("get_budget_holding.response.json");
    assert_eq!(holding.guard.status, GuardStatus::Holding);
    let hold = holding.guard.hold.as_ref().expect("a hold");
    assert_eq!(hold.stay_s, gt_core::guard::doubled_stay_s(gt_core::guard::HOLD_STAY_SECONDS));
    assert!(hold.rises_at_unix_s.is_some());
    let rising = guard_state("get_budget_rising.response.json");
    assert_eq!(rising.guard.status, GuardStatus::Rising);
    assert!(rising.guard.hold.as_ref().is_some_and(|hold| hold.rises_at_unix_s.is_none()));
    let blind = guard_state("get_budget_cannot_watch.response.json");
    assert_eq!(blind.guard.status, GuardStatus::CannotWatch);
    assert!(blind.guard.reason.is_some());
    let unknown = blind.measured.expect("a measured total");
    assert!(unknown.total_mw.is_none() && !unknown.gpus_unknown.is_empty());
    let drained = guard_state("get_budget_drain.response.json");
    assert_eq!(drained.guard.status, GuardStatus::Watching);
    let drain = drained.guard.last_drain.expect("a newest drain");
    assert_eq!(drain.sign, DrainSign::Discharging);
    assert!(drain.lowest.iter().all(|hold| hold.mhz == gt_core::guard::HOLD_FLOOR_MHZ));
    assert!(drained.guard.battery_aside.is_some_and(|aside| aside.put_back));
    let at_limit = drained.measured.expect("a measured total");
    assert!(!at_limit.gpus_at_limit.is_empty());
    for name in [
        "get_budget_stepping_down.response.json",
        "get_budget_holding.response.json",
        "get_budget_rising.response.json",
        "get_budget_cannot_watch.response.json",
        "get_budget_drain.response.json",
    ] {
        seen.insert(name.to_owned());
    }
    // The `override` event's example was checked above, beside the state it carries.
    seen.insert("override.event.json".to_owned());
    seen.insert("override_reload_guard.event.json".to_owned());
    // The `budget` event: a calibration that ended with the reserve stored;
    // off, with everything stored, and the measured total shown.
    let name = "budget.event.json";
    let event: Event = round_trip(name, &load(name));
    assert_eq!(event.event, gt_ipc::methods::BUDGET_EVENT);
    let data: gt_ipc::methods::BudgetEvent = round_trip(name, &event.data);
    let measured = data.state.reserve.expect("the event's example carries a measured reserve");
    assert_eq!(measured.origin, ReserveOrigin::Measured);
    assert_eq!(Some(measured.mw), measured.idle_mw.max(measured.loaded_mw), "the higher figure is stored");
    assert!(data.state.last_calibration.is_some_and(|last| last.stored));
    assert!(!data.state.enabled && data.state.missing.is_empty());
    assert_eq!(data.state.guard.status, GuardStatus::Off);
    let total = data.state.measured.as_ref().expect("off, the measured total is shown");
    assert_eq!(total.reserve_mw, measured.mw);
    // No example names a field this step removed.
    for removed in ["clamp", "cpu_minimum", "cpu_curve", "floor_draw_seen_mw", "curve_margin_percent", "curve_rise_end_mhz"] {
        assert!(event.data["state"].get(removed).is_none(), "{removed}");
    }
    for removed in ["learned", "not_learned"] {
        assert!(event.data["state"]["guard"].get(removed).is_none(), "{removed}");
    }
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

    check_fans_examples(&mut seen);
    check_vf_curve_examples(&mut seen);
    check_validation_examples(&mut seen);
    check_search_examples(&mut seen);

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
            | Method::SetTotalDrawLimit => Access::Configure,
            // The two methods that change hardware, within its own limits,
            // and the three that change the stored profiles.
            Method::Apply
            | Method::Revert
            | Method::PutProfile
            | Method::DeleteProfile
            | Method::Keep
            | Method::SetCpuCap
            | Method::ClearCpuCap
            // A test that failed puts back what is applied.
            | Method::StartTest
            | Method::ReportTest
            | Method::SwitchTest
            | Method::EndTest
            | Method::CancelTest
            // A search applies the values it tries.
            | Method::StartSearch
            | Method::NextSearchStep
            | Method::CancelSearch
            | Method::DiscardSearch => Access::Tune,
            // The first step towards a change beyond factory limits.
            Method::PutFirmwareImage
            | Method::ReadFirmwareImage
            | Method::ApplyOverride
            | Method::RemoveOverride
            | Method::KeepOverride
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
        Method::ReadFirmwareImage,
        Method::ApplyOverride,
        Method::RemoveOverride,
        Method::KeepOverride,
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

/// `read_firmware_image` on the wire: `{gpu}` in, `{read, state}` out, the
/// state's `image` with `source`, and `image_read` always there.
#[test]
fn read_firmware_image_has_its_fixed_wire_shape() {
    use gt_core::ImageSource;
    use gt_ipc::methods::{ReadFirmwareImage, ReadFirmwareImageParams, ReadFirmwareImageResult};
    assert_eq!(ReadFirmwareImage::NAME, "read_firmware_image");
    assert_eq!(Method::from_name("read_firmware_image"), Some(Method::ReadFirmwareImage));
    assert_eq!(Method::ReadFirmwareImage.access(), Access::Override);

    let request = load("read_firmware_image.request.json");
    let keys: BTreeSet<&str> =
        request["params"].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, BTreeSet::from(["gpu"]));
    let params: ReadFirmwareImageParams = round_trip("read params", &request["params"]);
    assert_eq!(params.gpu, GpuId::new("pci-10de-2860-0100"));
    assert!(serde_json::from_value::<ReadFirmwareImageParams>(serde_json::json!({})).is_err());

    let result = load("read_firmware_image.response.json")["result"].clone();
    let keys: BTreeSet<&str> = result.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, BTreeSet::from(["read", "state"]));
    let read = &result["state"]["image_read"];
    assert_eq!(read, &serde_json::json!({ "possible": true, "reason": null }));
    assert_eq!(result["state"]["image"]["source"], Value::from("driver"));
    // Nothing read: `read` is false, and the state is as it was.
    let mut held = result.clone();
    held["read"] = Value::from(false);
    let typed: ReadFirmwareImageResult = round_trip("nothing read", &held);
    assert!(!typed.read);

    // An older answer without `source` and `image_read` reads as a file's,
    // with nothing said about a read.
    let mut older = result.clone();
    older["state"]["image"].as_object_mut().unwrap().remove("source");
    older["state"].as_object_mut().unwrap().remove("image_read");
    let older: ReadFirmwareImageResult = serde_json::from_value(older).unwrap();
    assert_eq!(older.state.image.unwrap().source, ImageSource::File);
    assert!(!older.state.image_read.possible && older.state.image_read.reason.is_none());
}
