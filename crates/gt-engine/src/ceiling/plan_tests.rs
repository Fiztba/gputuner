//! The plan worked out from a state made up in memory, with an encoder that
//! records what it is asked. No engine, no backend, nothing written.

use std::cell::RefCell;

use gt_core::{
    GpuError, GpuId, KeyValue, MapFieldKind, OverridePlan, OverrideRequest, OverrideState,
    OverrideStatus, OverrideValue, OverrideWarningId, PlanBlockerId, PowerMap, PowerPolicyRole,
    PowerPolicyUnit,
};

use super::{plan, Gates, PlanError, PROOF_NEEDED, UNVALIDATED_NOT_ALLOWED};
use crate::ceiling::NO_IMAGE;
use crate::testing::{fake_current_map, fake_key_value, fake_map};

/// Board power 5, 150 and 175 W at 0x1002/6/A; core rail 189 A, maximum at
/// 0x104A; board input current 12.434 A, maximum at 0x108A.
fn state_with(map: Option<PowerMap>) -> OverrideState {
    let no_map_reason = map.is_none().then(|| NO_IMAGE.to_owned());
    OverrideState {
        gpu: GpuId::new("g0"),
        status: OverrideStatus::None,
        image: None,
        map,
        no_map_reason,
        key_values: Vec::new(),
        key_error: None,
        own: None,
        check: None,
        proof: None,
        reload_begun_at_unix_s: None,
        keep_possible_in_s: None,
        foreign_removed: None,
    }
}

fn state() -> OverrideState {
    state_with(Some(fake_current_map()))
}

const OPEN: Gates = Gates {
    proof_passed: true,
    proof_unread: None,
    unvalidated_allowed: true,
    adapter: super::AdapterFigures {
        rating_mw: None,
        own_limit_mw: None,
        learned_limit_mw: None,
        reserve_mw: None,
        cpu_floor_mw: None,
        other_gpus_mw: 0,
        other_gpu_unknown: false,
        budget_on: false,
    },
};

/// An encoder that records every list of changes and names each value
/// after its offset.
#[derive(Default)]
struct Encoder {
    asked: RefCell<Vec<Vec<(u32, u32)>>>,
}

impl Encoder {
    fn encode(&self, _: &PowerMap, changes: &[(u32, u32)]) -> Result<Vec<OverrideValue>, GpuError> {
        self.asked.borrow_mut().push(changes.to_vec());
        let value = |(number, (offset, value)): (usize, &(u32, u32))| OverrideValue {
            name: format!("romOverride{number:02X}"),
            data_hex: format!("{offset:08x}{value:08x}"),
            record: None,
        };
        Ok(changes.iter().enumerate().map(value).collect())
    }
}

fn run(state: &OverrideState, request: &OverrideRequest, gates: Gates) -> Result<OverridePlan, PlanError> {
    let encoder = Encoder::default();
    plan(state, request, gates, |map, changes| encoder.encode(map, changes))
}

/// A request of these ceilings that acknowledges `adapter_rating`, the
/// soft limit every power ceiling passes here (no rating is stored), so
/// that the other rules can be seen alone.
fn ceilings(power: Option<u32>, core: Option<u32>, input: Option<u32>) -> OverrideRequest {
    OverrideRequest {
        power_ceiling_mw: power,
        core_rail_ceiling_ma: core,
        input_current_ceiling_ma: input,
        acknowledged: vec![OverrideWarningId::AdapterRating],
        ..OverrideRequest::default()
    }
}

/// The warnings of `plan` but `adapter_rating`.
fn others(plan: &OverridePlan) -> Vec<&gt_core::OverrideWarning> {
    plan.warnings.iter().filter(|w| w.id != OverrideWarningId::AdapterRating).collect()
}

fn ids(plan: &OverridePlan) -> Vec<PlanBlockerId> {
    plan.blockers.iter().map(|blocker| blocker.id).collect()
}

fn texts(plan: &OverridePlan, id: PlanBlockerId) -> Vec<&str> {
    plan.blockers.iter().filter(|b| b.id == id).map(|b| b.text.as_str()).collect()
}

#[test]
fn the_proof_takes_a_watt_off_the_board_power_maximum_and_nothing_else() {
    let encoder = Encoder::default();
    let found = plan(&state(), &OverrideRequest::proof(), Gates::default(), |map, changes| {
        encoder.encode(map, changes)
    })
    .unwrap();
    assert_eq!(*encoder.asked.borrow(), [vec![(0x100A, 174_000)]]);
    assert!(found.proof);
    let [value] = &found.values[..] else { panic!("one value: {found:?}") };
    assert_eq!((value.name.as_str(), value.value), ("romOverride00", 174_000));
    assert_eq!(value.data_hex, "0000100a0002a7b0");
    assert_eq!(value.touches.policy, 0);
    assert_eq!(value.touches.role, PowerPolicyRole::TotalBoardPower);
    assert_eq!(value.touches.unit, PowerPolicyUnit::Milliwatt);
    assert_eq!(value.touches.field, MapFieldKind::Maximum);
    assert_eq!(value.touches.factory, 175_000);
    // No warnings, and neither of the blockers that are only for ceilings,
    // whatever the gates say.
    assert!(found.warnings.is_empty());
    assert!(found.can_apply(), "{found:?}");
    assert_eq!(found.gpu, GpuId::new("g0"));
}

#[test]
fn one_two_and_three_ceilings_touch_their_maximums_in_the_order_of_the_request() {
    let one = run(&state(), &ceilings(Some(200_000), None, None), OPEN).unwrap();
    assert!(!one.proof);
    assert_eq!(one.values.iter().map(|v| (v.touches.policy, v.value)).collect::<Vec<_>>(), [(0, 200_000)]);
    assert!(others(&one).is_empty() && one.can_apply(), "{one:?}");

    let two = run(&state(), &ceilings(Some(250_000), Some(270_000), None), OPEN).unwrap();
    let touched: Vec<_> = two.values.iter().map(|v| (v.touches.role, v.touches.factory, v.value)).collect();
    let expected = [
        (PowerPolicyRole::TotalBoardPower, 175_000, 250_000),
        (PowerPolicyRole::CoreRail, 189_000, 270_000),
    ];
    assert_eq!(touched, expected);
    assert!(others(&two).is_empty() && two.can_apply(), "{two:?}");

    // What the old app applied: 250 W, 270 A and 17.8 A, within proportion.
    let encoder = Encoder::default();
    let request = ceilings(Some(250_000), Some(270_000), Some(17_800));
    let three = plan(&state(), &request, OPEN, |map, changes| encoder.encode(map, changes)).unwrap();
    assert_eq!(*encoder.asked.borrow(), [vec![(0x100A, 250_000), (0x104A, 270_000), (0x108A, 17_800)]]);
    let names: Vec<_> = three.values.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, ["romOverride00", "romOverride01", "romOverride02"]);
    assert!(three.values.iter().all(|v| v.touches.field == MapFieldKind::Maximum));
    assert_eq!(three.values[2].touches.unit, PowerPolicyUnit::Milliampere);
    assert!(others(&three).is_empty() && three.can_apply(), "{three:?}");

    // A current ceiling alone. Without a raised power the proportion is the
    // factory current rounded up to 0.1 A: 189.1 A passes that soft limit,
    // 12.5 A (the factory 12.434 A rounded up) does not.
    let core = run(&state(), &ceilings(None, Some(189_100), None), OPEN).unwrap();
    assert_eq!(core.warnings.len(), 1, "{core:?}");
    let input = run(&state(), &ceilings(None, None, Some(12_500)), OPEN).unwrap();
    assert!(input.warnings.is_empty() && input.can_apply(), "{input:?}");
}

fn foreign_value(name: &str, offset: u32) -> KeyValue {
    KeyValue::explain(fake_key_value(name, offset, 1), None)
}

#[test]
fn the_apps_own_values_are_not_foreign_to_a_plan() {
    let mut own = foreign_value("romOverride00", 0x100A);
    own.own = true;
    let mut state = state();
    state.key_values = vec![own.clone()];
    let found = run(&state, &OverrideRequest::proof(), OPEN).unwrap();
    assert!(found.blockers.is_empty(), "only the app's own value is in the key: {found:?}");
    // Beside somebody else's, only theirs is counted.
    state.key_values.push(foreign_value("romOverride01", 0x7004));
    let found = run(&state, &OverrideRequest::proof(), OPEN).unwrap();
    let one = "the GPU's driver key holds 1 override value that GPUTuner did not write; it has to be removed, and the driver loaded again, before GPUTuner writes any";
    assert_eq!(texts(&found, PlanBlockerId::ForeignValues), [one]);
}

#[test]
fn each_blocker_alone_says_what_to_do_about_it() {
    let power = ceilings(Some(200_000), None, None);
    // Somebody else's values in the key: one, or several.
    let mut foreign = state();
    foreign.key_values = vec![foreign_value("romOverride00", 0x7000)];
    let found = run(&foreign, &power, OPEN).unwrap();
    assert_eq!(ids(&found), [PlanBlockerId::ForeignValues]);
    let one = "the GPU's driver key holds 1 override value that GPUTuner did not write; it has to \
               be removed, and the driver loaded again, before GPUTuner writes any";
    assert_eq!(texts(&found, PlanBlockerId::ForeignValues), [one]);
    foreign.key_values.push(foreign_value("romOverride01", 0x7004));
    let found = run(&foreign, &OverrideRequest::proof(), OPEN).unwrap();
    let two = "the GPU's driver key holds 2 override values that GPUTuner did not write; they \
               have to be removed, and the driver loaded again, before GPUTuner writes any";
    assert_eq!(texts(&found, PlanBlockerId::ForeignValues), [two], "the proof has it as well");
    // A key that could not be read: what it holds is not known.
    let mut unread = state();
    unread.key_error = Some("access denied: the driver key".into());
    let found = run(&unread, &power, OPEN).unwrap();
    let text = "the GPU's driver key could not be read (access denied: the driver key), so it is \
                not known whether it holds override values that GPUTuner did not write; GPUTuner \
                writes none until the key can be read";
    assert_eq!(texts(&found, PlanBlockerId::ForeignValues), [text]);
    assert_eq!(found.values.len(), 1, "the values are still worked out");

    // A touched field the driver does not confirm; a field not touched does
    // not count.
    let mut map = fake_current_map();
    map.policies[0].max.confirmed = false;
    map.policies[3].max.confirmed = false;
    let unconfirmed = state_with(Some(map));
    let found = run(&unconfirmed, &power, OPEN).unwrap();
    assert_eq!(ids(&found), [PlanBlockerId::UnconfirmedField]);
    let text = "the driver does not report the factory maximum of the total board power now \
                (175.0 W in the firmware image), so that field is not written";
    assert_eq!(texts(&found, PlanBlockerId::UnconfirmedField), [text]);
    let found = run(&unconfirmed, &OverrideRequest::proof(), OPEN).unwrap();
    assert_eq!(ids(&found), [PlanBlockerId::UnconfirmedField], "the proof has it as well");

    // The two gates, each closed alone.
    let closed = Gates { proof_passed: false, ..OPEN };
    let found = run(&state(), &power, closed).unwrap();
    assert_eq!(ids(&found), [PlanBlockerId::ProofNeeded]);
    assert_eq!(texts(&found, PlanBlockerId::ProofNeeded), [PROOF_NEEDED]);
    assert_eq!(
        PROOF_NEEDED,
        "no proof has passed on this GPU model, firmware version and driver yet; the first \
         override raises nothing"
    );
    let closed = Gates { unvalidated_allowed: false, ..OPEN };
    let found = run(&state(), &power, closed).unwrap();
    assert_eq!(ids(&found), [PlanBlockerId::UnvalidatedNotAllowed]);
    assert_eq!(
        texts(&found, PlanBlockerId::UnvalidatedNotAllowed),
        ["raising a ceiling needs \"allow unvalidated overrides\" switched on for this machine"]
    );
    assert_eq!(texts(&found, PlanBlockerId::UnvalidatedNotAllowed), [UNVALIDATED_NOT_ALLOWED]);

    // A warning the request does not acknowledge.
    let found = run(&state(), &ceilings(Some(300_000), None, None), OPEN).unwrap();
    assert_eq!(ids(&found), [PlanBlockerId::UnacknowledgedWarning]);
    assert_eq!(
        texts(&found, PlanBlockerId::UnacknowledgedWarning),
        ["the request does not acknowledge the warning far_above_factory"]
    );
}

#[test]
fn every_blocker_together_comes_in_one_order() {
    use PlanBlockerId::*;
    let mut map = fake_current_map();
    map.policies[1].max.confirmed = false;
    map.policies[2].max.confirmed = false;
    let mut all = state_with(Some(map));
    all.key_values = vec![foreign_value("romOverride00", 0x104A)];
    // Far above factory, acknowledged; both currents beyond proportion, not.
    let request = OverrideRequest {
        acknowledged: vec![OverrideWarningId::FarAboveFactory, OverrideWarningId::AdapterRating],
        ..ceilings(Some(300_000), Some(400_000), Some(30_000))
    };
    let found = run(&all, &request, Gates::default()).unwrap();
    let gates = [ProofNeeded, UnvalidatedNotAllowed];
    let mut expected = vec![ForeignValues, UnconfirmedField, UnconfirmedField];
    expected.extend(gates);
    expected.extend([UnacknowledgedWarning, UnacknowledgedWarning]);
    assert_eq!(ids(&found), expected);
    let unconfirmed = texts(&found, UnconfirmedField);
    assert!(unconfirmed[0].contains("of the core rail now (189.0 A in"), "{unconfirmed:?}");
    assert!(unconfirmed[1].contains("of the board input current now (12.434 A in"), "{unconfirmed:?}");
    assert_eq!(found.values.len(), 3);
    let acknowledged: Vec<_> = found.warnings.iter().map(|w| (w.id, w.acknowledged)).collect();
    let expected_warnings = [
        (OverrideWarningId::FarAboveFactory, true),
        (OverrideWarningId::AdapterRating, true),
        (OverrideWarningId::CurrentBeyondProportion, false),
        (OverrideWarningId::CurrentBeyondProportion, false),
    ];
    assert_eq!(acknowledged, expected_warnings);
    assert!(!found.can_apply());
    // Acknowledging the current warning by name clears both of its blockers.
    let request = OverrideRequest { acknowledged: OverrideWarningId::ALL.to_vec(), ..request };
    let found = run(&all, &request, Gates::default()).unwrap();
    expected.truncate(5);
    assert_eq!(ids(&found), expected);
}

#[test]
fn far_above_factory_states_the_ceiling_the_factory_maximum_and_how_many_times() {
    // On the fake's 175 W the soft limit begins above 262.5 W.
    let at = run(&state(), &ceilings(Some(262_000), None, None), OPEN).unwrap();
    assert!(others(&at).is_empty(), "{at:?}");
    let above = run(&state(), &ceilings(Some(263_000), None, None), OPEN).unwrap();
    let [warning] = &others(&above)[..] else { panic!("one warning: {above:?}") };
    assert_eq!(warning.id, OverrideWarningId::FarAboveFactory);
    let text = "a power ceiling of 263.0 W is 1.50 times the factory maximum of 175.0 W";
    assert_eq!(warning.text, text);
    assert!(!warning.acknowledged);
    // Two decimals, rounded half up; a slip of the keyboard shows.
    let far = run(&state(), &ceilings(Some(1_750_000), None, None), OPEN).unwrap();
    let text = "a power ceiling of 1750.0 W is 10.00 times the factory maximum of 175.0 W";
    assert_eq!(far.warnings[0].text, text);
    let far = run(&state(), &ceilings(Some(1_000_000), None, None), OPEN).unwrap();
    let text = "a power ceiling of 1000.0 W is 5.71 times the factory maximum of 175.0 W";
    assert_eq!(far.warnings[0].text, text);
    // Acknowledged by name: the warning stays, the blocker goes.
    let request = OverrideRequest {
        acknowledged: vec![OverrideWarningId::FarAboveFactory, OverrideWarningId::AdapterRating],
        ..ceilings(Some(263_000), None, None)
    };
    let acknowledged = run(&state(), &request, OPEN).unwrap();
    assert!(acknowledged.warnings[0].acknowledged);
    assert!(acknowledged.can_apply(), "{acknowledged:?}");
    // Acknowledging the other one does not count.
    let request = OverrideRequest {
        acknowledged: vec![OverrideWarningId::CurrentBeyondProportion],
        ..ceilings(Some(263_000), None, None)
    };
    assert!(!run(&state(), &request, OPEN).unwrap().can_apply());
}

#[test]
fn a_current_beyond_the_powers_proportion_states_the_ceiling_and_the_proportion() {
    // 189 A raised as 175 W to 250 W comes to 270 A.
    let found = run(&state(), &ceilings(Some(250_000), Some(280_000), None), OPEN).unwrap();
    let [warning] = &others(&found)[..] else { panic!("one warning: {found:?}") };
    assert_eq!(warning.id, OverrideWarningId::CurrentBeyondProportion);
    let text = "a core rail ceiling of 280.0 A is more than the 270.0 A that raising the power \
                from 175.0 W to 250.0 W comes to";
    assert_eq!(warning.text, text);
    assert!(!warning.acknowledged);
    assert_eq!(ids(&found), [PlanBlockerId::UnacknowledgedWarning]);
    assert_eq!(
        texts(&found, PlanBlockerId::UnacknowledgedWarning),
        ["the request does not acknowledge the warning current_beyond_proportion"]
    );
    // Without a power ceiling the proportion is one.
    let found = run(&state(), &ceilings(None, None, Some(13_000)), OPEN).unwrap();
    let text = "an input current ceiling of 13.0 A is more than the 12.5 A that its factory \
                maximum of 12.434 A comes to while the power is not raised";
    assert_eq!(found.warnings[0].text, text);
    // Without a board power policy in the map as well.
    let mut map = fake_current_map();
    map.policies.remove(0);
    let found = run(&state_with(Some(map)), &ceilings(None, Some(190_000), None), OPEN).unwrap();
    let text = "a core rail ceiling of 190.0 A is more than the 189.0 A that its factory maximum \
                of 189.0 A comes to while the power is not raised";
    assert_eq!(found.warnings[0].text, text);
    // Acknowledged.
    let request = OverrideRequest {
        acknowledged: vec![
            OverrideWarningId::CurrentBeyondProportion,
            OverrideWarningId::AdapterRating,
        ],
        ..ceilings(Some(250_000), Some(280_000), None)
    };
    let found = run(&state(), &request, OPEN).unwrap();
    assert!(others(&found)[0].acknowledged && found.can_apply(), "{found:?}");
}

#[test]
fn without_a_map_nothing_is_worked_out_and_what_needs_no_map_is_still_said() {
    use PlanBlockerId::*;
    let encoder = Encoder::default();
    let mut none = state_with(None);
    // Ceilings no map could take: nothing is checked against a map.
    let request = ceilings(Some(1_000_000), Some(1), None);
    let found = plan(&none, &request, Gates::default(), |m, c| encoder.encode(m, c)).unwrap();
    assert!(encoder.asked.borrow().is_empty(), "the backend is not asked");
    assert!(found.values.is_empty() && found.warnings.is_empty());
    assert_eq!(ids(&found), [NoMap, ProofNeeded, UnvalidatedNotAllowed]);
    assert_eq!(texts(&found, NoMap), [NO_IMAGE]);
    // The reason the state gives, and the values in the key.
    let why = "the image does not reconcile with what the driver reports";
    none.no_map_reason = Some(why.into());
    none.key_values = vec![foreign_value("romOverride00", 1)];
    let found = run(&none, &request, Gates::default()).unwrap();
    assert_eq!(ids(&found), [NoMap, ForeignValues, ProofNeeded, UnvalidatedNotAllowed]);
    assert_eq!(texts(&found, NoMap), [why]);
    let found = run(&none, &OverrideRequest::proof(), Gates::default()).unwrap();
    assert!(found.proof);
    assert_eq!(ids(&found), [NoMap, ForeignValues]);
    // A request of no meaning is refused, map or not.
    let refused = run(&none, &OverrideRequest::default(), OPEN).unwrap_err();
    let text = "the request names neither the proof nor a ceiling";
    assert_eq!(refused, PlanError::Invalid(text.into()));
}

#[test]
fn every_plan_error_has_its_sentence() {
    let nothing = run(&state(), &OverrideRequest::default(), OPEN).unwrap_err();
    assert_eq!(nothing.to_string(), "the request names neither the proof nor a ceiling");
    let both = OverrideRequest { proof: true, ..ceilings(Some(200_000), None, None) };
    let refused = run(&state(), &both, OPEN).unwrap_err();
    let text = "the proof raises nothing, so it cannot be asked for together with a ceiling";
    assert_eq!(refused, PlanError::Invalid(text.into()));

    // The proof without a board power policy, and without room.
    let mut map = fake_current_map();
    map.policies.remove(0);
    let refused = run(&state_with(Some(map)), &OverrideRequest::proof(), OPEN).unwrap_err();
    let text = "the map of the firmware image holds no total board power policy, so there is no \
                maximum for the proof to move";
    assert_eq!(refused, PlanError::Invalid(text.into()));
    let mut map = fake_current_map();
    map.policies[0].default.factory = 174_000;
    let refused = run(&state_with(Some(map)), &OverrideRequest::proof(), OPEN).unwrap_err();
    let text = "there is no room for a proof: the factory maximum of the total board power, \
                175.0 W, cannot be moved down by 1.0 W and stay above its factory default of \
                174.0 W";
    assert_eq!(refused, PlanError::Invalid(text.into()));

    // A role the map does not hold.
    let request = ceilings(None, None, Some(13_000));
    let refused = run(&state_with(Some(fake_map())), &request, OPEN).unwrap_err();
    let text = "the map of the firmware image holds no board input current policy, so the input \
                current ceiling cannot be raised";
    assert_eq!(refused, PlanError::Invalid(text.into()));

    // Out of range, said with what the ceiling is of.
    let cases = [
        (
            ceilings(Some(175_000), None, None),
            "for the power ceiling, a ceiling of 175.0 W is not above the factory maximum of \
             175.0 W; there is nothing to raise",
        ),
        (
            ceilings(Some(200_500), None, None),
            "for the power ceiling, a ceiling of 200.5 W is not a whole multiple of 1.0 W",
        ),
        (
            ceilings(Some(200_000), Some(150_000), None),
            "for the core rail ceiling, a ceiling of 150.0 A is not above the factory maximum of \
             189.0 A; there is nothing to raise",
        ),
        (
            ceilings(None, None, Some(12_450)),
            "for the input current ceiling, a ceiling of 12.45 A is not a whole multiple of 0.1 A",
        ),
    ];
    for (request, text) in cases {
        let refused = run(&state(), &request, OPEN).unwrap_err();
        assert_eq!(refused, PlanError::OutOfRange(text.into()));
        assert_eq!(refused.to_string(), text);
    }

    // A backend that refuses, and one that gives the wrong number of values.
    let proof = OverrideRequest::proof();
    let refusal = GpuError::not_supported("the power-ceiling override");
    let refused = plan(&state(), &proof, OPEN, |_, _| Err(refusal.clone())).unwrap_err();
    let text = "not supported on this hardware: the power-ceiling override";
    assert_eq!(refused, PlanError::Invalid(text.into()));
    let refused = plan(&state(), &proof, OPEN, |_, _| Ok(Vec::new())).unwrap_err();
    let text = "the GPU's backend encoded 0 override values for 1 fields, so no plan can be made";
    assert_eq!(refused, PlanError::Invalid(text.into()));

    let unknown = PlanError::UnknownGpu(GpuId::new("g9"));
    assert_eq!(unknown.to_string(), "there is no GPU with the id `g9`");
}

#[test]
fn a_failed_proof_stands_first_in_the_way_of_every_plan_and_a_passed_one_of_none() {
    let failed = gt_core::ProofRecord { passed: false, at_unix_s: 5, text: "the maximum did not move".into() };
    let mut with_failed = state();
    with_failed.proof = Some(failed);
    let expected = format!("{}: the maximum did not move", super::PROOF_FAILED);
    for request in [OverrideRequest::proof(), ceilings(Some(200_000), None, None)] {
        let found = run(&with_failed, &request, OPEN).unwrap();
        assert_eq!(ids(&found)[0], PlanBlockerId::ProofFailed, "{found:?}");
        assert_eq!(texts(&found, PlanBlockerId::ProofFailed), [expected.as_str()]);
    }
    // Without a map it still comes first.
    let mut no_map = state_with(None);
    no_map.proof = with_failed.proof.clone();
    let found = run(&no_map, &OverrideRequest::proof(), OPEN).unwrap();
    assert_eq!(ids(&found), [PlanBlockerId::ProofFailed, PlanBlockerId::NoMap]);
    // A proof that passed stands in the way of nothing.
    let mut with_passed = state();
    with_passed.proof = Some(gt_core::ProofRecord { passed: true, at_unix_s: 5, text: "ok".into() });
    assert!(run(&with_passed, &OverrideRequest::proof(), OPEN).unwrap().blockers.is_empty());
}
