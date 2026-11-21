//! The soft limit `adapter_rating`, worked out from a state made up in
//! memory: each of its three cases with its numbers, acknowledged and not,
//! its place among the other warnings, and the requests that do not have
//! it. No engine, no backend, nothing written.

use gt_core::{
    GpuId, OverridePlan, OverrideRequest, OverrideState, OverrideStatus, OverrideValue,
    OverrideWarningId, PlanBlockerId,
};

use super::{adapter_rating_text, plan, Gates, STORE_ADAPTER_RATING};
use crate::testing::fake_current_map;

/// The fake map's board power has a factory maximum of 175 W.
fn state() -> OverrideState {
    OverrideState {
        gpu: GpuId::new("g0"),
        status: OverrideStatus::None,
        image: None,
        map: Some(fake_current_map()),
        no_map_reason: None,
        key_values: Vec::new(),
        key_error: None,
        own: None,
        check: None,
        proof: None,
        reload_begun_at_unix_s: None,
    }
}

fn gates(rating_mw: Option<u32>) -> Gates {
    Gates { proof_passed: true, unvalidated_allowed: true, adapter_rating_mw: rating_mw }
}

fn run(request: &OverrideRequest, rating_mw: Option<u32>) -> OverridePlan {
    let encode = |_: &_, changes: &[(u32, u32)]| {
        let value = |(n, _): (usize, &(u32, u32))| OverrideValue {
            name: format!("romOverride{n:02X}"),
            data_hex: "00".into(),
            record: None,
        };
        Ok(changes.iter().enumerate().map(value).collect())
    };
    plan(&state(), request, gates(rating_mw), encode).unwrap()
}

fn power(mw: u32) -> OverrideRequest {
    OverrideRequest { power_ceiling_mw: Some(mw), ..OverrideRequest::default() }
}

fn adapter_warning(plan: &OverridePlan) -> Option<(&str, bool)> {
    let found = plan.warnings.iter().find(|w| w.id == OverrideWarningId::AdapterRating)?;
    Some((found.text.as_str(), found.acknowledged))
}

fn blocker_texts(plan: &OverridePlan) -> Vec<&str> {
    plan.blockers.iter().map(|blocker| blocker.text.as_str()).collect()
}

#[test]
fn without_a_stored_rating_it_cannot_be_told_and_says_how_to_store_one() {
    let found = run(&power(200_000), None);
    let text = "no power adapter rating is stored for this machine, so it cannot be told whether a \
                power ceiling of 200.0 W fits the power adapter; the rating on the adapter's label \
                is stored with \"gputuner adapter set <watts>\"";
    assert_eq!(adapter_warning(&found), Some((text, false)));
    assert_eq!(STORE_ADAPTER_RATING, "gputuner adapter set <watts>");
    assert_eq!(adapter_rating_text(200_000, None), text);
    // Unacknowledged it is the blocker `unacknowledged_warning`.
    let ids: Vec<_> = found.blockers.iter().map(|b| b.id).collect();
    assert_eq!(ids, [PlanBlockerId::UnacknowledgedWarning]);
    assert_eq!(blocker_texts(&found), ["the request does not acknowledge the warning adapter_rating"]);
    assert!(!found.can_apply());
}

#[test]
fn a_ceiling_above_the_rating_states_both_numbers_and_by_how_much() {
    let found = run(&power(250_000), Some(230_000));
    let text = "a power ceiling of 250.0 W is 20.0 W above the power adapter's stored rating of \
                230.0 W, before anything the CPU and the rest of the machine draw is counted";
    assert_eq!(adapter_warning(&found), Some((text, false)));
    // A fraction of a watt is shown as such.
    let text = adapter_rating_text(200_000, Some(199_500));
    assert_eq!(
        text,
        "a power ceiling of 200.0 W is 0.5 W above the power adapter's stored rating of 199.5 W, \
         before anything the CPU and the rest of the machine draw is counted"
    );
}

#[test]
fn a_ceiling_at_or_below_the_rating_is_not_shown_to_fit_and_says_what_is_not_counted() {
    for (ceiling, rating) in [(200_000, 330_000), (330_000, 330_000)] {
        let found = run(&power(ceiling), Some(rating));
        let text = format!(
            "a power ceiling of {}.0 W is within the power adapter's stored rating of 330.0 W, but \
             what the CPU and the rest of the machine draw is not counted yet, so it is not shown \
             to fit the power adapter",
            ceiling / 1000
        );
        assert_eq!(adapter_warning(&found), Some((text.as_str(), false)), "{ceiling}");
        assert!(!found.can_apply(), "it is a warning still, and needs acknowledging");
    }
}

#[test]
fn acknowledged_by_name_the_warning_stays_and_the_blocker_goes() {
    for rating in [None, Some(150_000), Some(330_000)] {
        let request = OverrideRequest {
            acknowledged: vec![OverrideWarningId::AdapterRating],
            ..power(200_000)
        };
        let found = run(&request, rating);
        assert_eq!(adapter_warning(&found).map(|(_, acknowledged)| acknowledged), Some(true));
        assert!(found.can_apply(), "{found:?}");
        // Acknowledging another warning does not count.
        let other = OverrideRequest {
            acknowledged: vec![OverrideWarningId::FarAboveFactory],
            ..power(200_000)
        };
        assert!(!run(&other, rating).can_apply(), "{rating:?}");
    }
}

#[test]
fn the_proof_and_a_request_of_currents_only_have_no_such_warning() {
    for rating in [None, Some(100_000)] {
        let proof = run(&OverrideRequest::proof(), rating);
        assert!(proof.warnings.is_empty() && proof.can_apply(), "{proof:?}");
        // Within the proportion, so that no other warning comes either.
        let currents = OverrideRequest {
            input_current_ceiling_ma: Some(12_500),
            ..OverrideRequest::default()
        };
        let found = run(&currents, rating);
        assert_eq!(adapter_warning(&found), None, "{found:?}");
        assert!(found.can_apply(), "{found:?}");
    }
}

#[test]
fn it_comes_after_far_above_factory_and_before_the_currents_which_are_unchanged() {
    let request = OverrideRequest {
        power_ceiling_mw: Some(300_000),
        core_rail_ceiling_ma: Some(400_000),
        ..OverrideRequest::default()
    };
    let found = run(&request, Some(280_000));
    let ids: Vec<_> = found.warnings.iter().map(|w| w.id).collect();
    let expected = [
        OverrideWarningId::FarAboveFactory,
        OverrideWarningId::AdapterRating,
        OverrideWarningId::CurrentBeyondProportion,
    ];
    assert_eq!(ids, expected);
    let texts: Vec<_> = found.warnings.iter().map(|w| w.text.as_str()).collect();
    assert_eq!(texts[0], "a power ceiling of 300.0 W is 1.71 times the factory maximum of 175.0 W");
    assert_eq!(
        texts[1],
        "a power ceiling of 300.0 W is 20.0 W above the power adapter's stored rating of 280.0 W, \
         before anything the CPU and the rest of the machine draw is counted"
    );
    assert_eq!(
        texts[2],
        "a core rail ceiling of 400.0 A is more than the 324.0 A that raising the power from 175.0 \
         W to 300.0 W comes to"
    );
    // Its blocker comes in the same order.
    let expected = [
        "the request does not acknowledge the warning far_above_factory",
        "the request does not acknowledge the warning adapter_rating",
        "the request does not acknowledge the warning current_beyond_proportion",
    ];
    assert_eq!(blocker_texts(&found), expected);
}
