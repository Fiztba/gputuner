//! The soft limit `adapter_rating`, worked out from a state made up in
//! memory: each of its cases with its numbers, the ceiling that is shown to
//! fit and so has no warning, the limit named as what it is, acknowledged
//! and not, its place among the other warnings, and the requests that do not
//! have it. No engine, no backend, nothing written.

use gt_core::{
    GpuId, OverridePlan, OverrideRequest, OverrideState, OverrideStatus, OverrideValue,
    OverrideWarningId, PlanBlockerId,
};

use super::{adapter_rating_text, plan, AdapterFigures, Gates, STORE_ADAPTER_RATING};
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
        keep_possible_in_s: None,
        foreign_removed: None,
    }
}

/// A rating and nothing else: no reserve, no CPU minimum, one GPU.
fn rated(rating_mw: Option<u32>) -> AdapterFigures {
    AdapterFigures { rating_mw, ..AdapterFigures::default() }
}

/// The development laptop's numbers: a 330 W adapter, a CPU that draws
/// 26.4 W at its floor and a reserve of 31 W; 57.4 W beside the GPU. The
/// budget is switched on.
fn measured() -> AdapterFigures {
    AdapterFigures {
        rating_mw: Some(330_000),
        reserve_mw: Some(31_000),
        cpu_floor_mw: Some(26_400),
        budget_on: true,
        ..AdapterFigures::default()
    }
}

fn run_with(request: &OverrideRequest, adapter: AdapterFigures) -> OverridePlan {
    let encode = |_: &_, changes: &[(u32, u32)]| {
        let value = |(n, _): (usize, &(u32, u32))| OverrideValue {
            name: format!("romOverride{n:02X}"),
            data_hex: "00".into(),
            record: None,
        };
        Ok(changes.iter().enumerate().map(value).collect())
    };
    let gates = Gates { proof_passed: true, proof_unread: None, unvalidated_allowed: true, adapter };
    plan(&state(), request, gates, encode).unwrap()
}

fn run(request: &OverrideRequest, rating_mw: Option<u32>) -> OverridePlan {
    run_with(request, rated(rating_mw))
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

fn text(ceiling_mw: u32, figures: AdapterFigures) -> Option<String> {
    adapter_rating_text(ceiling_mw, &figures)
}

#[test]
fn without_a_stored_rating_it_cannot_be_told_and_says_how_to_store_one() {
    let found = run(&power(200_000), None);
    let said = "no power adapter rating is stored for this machine, so it cannot be told whether a \
                power ceiling of 200.0 W fits the power adapter; the rating on the adapter's label \
                is stored with \"gputuner adapter set <watts>\"";
    assert_eq!(adapter_warning(&found), Some((said, false)));
    assert_eq!(STORE_ADAPTER_RATING, "gputuner adapter set <watts>");
    assert_eq!(text(200_000, rated(None)).as_deref(), Some(said));
    // Whatever else is known: without a rating there is no limit to go by,
    // a learned one included.
    let rest = AdapterFigures { rating_mw: None, learned_limit_mw: Some(285_000), ..measured() };
    assert_eq!(text(200_000, rest).as_deref(), Some(said));
    // Unacknowledged it is the blocker `unacknowledged_warning`.
    let ids: Vec<_> = found.blockers.iter().map(|b| b.id).collect();
    assert_eq!(ids, [PlanBlockerId::UnacknowledgedWarning]);
    assert_eq!(blocker_texts(&found), ["the request does not acknowledge the warning adapter_rating"]);
    assert!(!found.can_apply());
}

#[test]
fn a_ceiling_that_fits_with_the_cpu_and_the_reserve_has_no_such_warning() {
    // 185 W and 57.4 W are 242.4 W of 330 W.
    let found = run_with(&power(185_000), measured());
    assert_eq!(adapter_warning(&found), None, "{found:?}");
    assert!(found.warnings.is_empty() && found.can_apply(), "{found:?}");
    // Up to the limit itself: 272.6 W and 57.4 W are 330 W.
    assert_eq!(text(272_600, measured()), None);
    assert_eq!(
        text(272_700, measured()).as_deref(),
        Some(
            "a power ceiling of 272.7 W, the CPU's lowest draw of 26.4 W and the system reserve of \
             31.0 W come to 330.1 W, 0.1 W above the power adapter's stored rating of 330.0 W"
        )
    );
    // Acknowledging a warning that is not there stands in nobody's way, and
    // the other warnings are as they were.
    let far = OverrideRequest {
        acknowledged: vec![OverrideWarningId::FarAboveFactory, OverrideWarningId::AdapterRating],
        ..power(270_000)
    };
    let found = run_with(&far, measured());
    let ids: Vec<_> = found.warnings.iter().map(|w| w.id).collect();
    assert_eq!(ids, [OverrideWarningId::FarAboveFactory]);
    assert!(found.can_apply(), "{found:?}");
}

#[test]
fn a_ceiling_that_fits_only_with_the_cpu_held_down_is_warned_of_while_the_budget_is_off() {
    let off = AdapterFigures { budget_on: false, ..measured() };
    let found = run_with(&power(185_000), off);
    let said = "a power ceiling of 185.0 W, the CPU's lowest draw of 26.4 W and the system reserve \
                of 31.0 W come to 242.4 W, within the power adapter's stored rating of 330.0 W, but only \
                with the CPU held at its lowest draw, and the adapter budget, which holds it there, is \
                switched off";
    assert_eq!(adapter_warning(&found), Some((said, false)));
    assert!(!found.can_apply(), "it is a warning, and needs acknowledging");
    // What is too much is too much either way, in the same words.
    assert_eq!(text(280_000, off), text(280_000, measured()));
    // And a figure that is missing is named either way, in the same words.
    let reserve = AdapterFigures { cpu_floor_mw: None, ..measured() };
    assert_eq!(text(200_000, AdapterFigures { budget_on: false, ..reserve }), text(200_000, reserve));
}

#[test]
fn measured_figures_are_counted_to_a_tenth_of_a_watt_as_the_pages_show_them() {
    // The development laptop's own: 24.588 W and 27.811 W, a limit of 300 W.
    let laptop = AdapterFigures {
        own_limit_mw: Some(300_000),
        cpu_floor_mw: Some(24_588),
        reserve_mw: Some(27_811),
        budget_on: false,
        ..measured()
    };
    assert_eq!(
        text(185_000, laptop).as_deref(),
        Some(
            "a power ceiling of 185.0 W, the CPU's lowest draw of 24.6 W and the system reserve of \
             27.8 W come to 237.4 W, within the total draw limit of 300.0 W set for this machine, but \
             only with the CPU held at its lowest draw, and the adapter budget, which holds it there, \
             is switched off"
        )
    );
    // The sum that is judged is the sum that is said: 247.6 W and 52.4 W
    // are 300 W, which fits; a tenth more does not.
    let on = AdapterFigures { budget_on: true, ..laptop };
    assert_eq!(text(247_600, on), None);
    assert_eq!(
        text(247_700, on).as_deref(),
        Some(
            "a power ceiling of 247.7 W, the CPU's lowest draw of 24.6 W and the system reserve of \
             27.8 W come to 300.1 W, 0.1 W above the total draw limit of 300.0 W set for this machine"
        )
    );
}

#[test]
fn everything_known_and_too_much_states_the_sum_and_by_how_much() {
    let found = run_with(&power(280_000), measured());
    let said = "a power ceiling of 280.0 W, the CPU's lowest draw of 26.4 W and the system reserve \
                of 31.0 W come to 337.4 W, 7.4 W above the power adapter's stored rating of 330.0 W";
    assert_eq!(adapter_warning(&found), Some((said, false)));
    assert!(!found.can_apply(), "it is a warning, and needs acknowledging");
}

#[test]
fn the_limit_is_the_one_in_use_and_is_named_as_what_it_is() {
    let figures = |own_limit_mw, learned_limit_mw| AdapterFigures { own_limit_mw, learned_limit_mw, ..measured() };
    let tail = |figures| {
        let said = text(250_000, figures).expect("307.4 W is above every limit here");
        said.split_once(" above ").expect("an above").1.to_owned()
    };
    // The user's own limit, below the rating.
    assert_eq!(tail(figures(Some(300_000), None)), "the total draw limit of 300.0 W set for this machine");
    // The learned limit where it is the lower one.
    let learned = "the total draw limit of 285.0 W that the drain guard learned";
    assert_eq!(tail(figures(Some(300_000), Some(285_000))), learned);
    assert_eq!(tail(figures(None, Some(285_000))), learned);
    // A learned limit above the user's own does not count.
    assert_eq!(
        tail(figures(Some(290_000), Some(300_000))),
        "the total draw limit of 290.0 W set for this machine"
    );
    // The user's own limit never counts above the rating (one stored before
    // a lower rating was): the rating is the limit then, and is called so.
    let above = AdapterFigures { rating_mw: Some(300_000), own_limit_mw: Some(320_000), ..measured() };
    assert_eq!(tail(above), "the power adapter's stored rating of 300.0 W");
    // And the figures follow the limit: 242.4 W fits 300 W, and does not fit
    // a learned 240 W.
    assert_eq!(text(185_000, figures(Some(300_000), None)), None);
    assert_eq!(
        text(185_000, figures(Some(300_000), Some(240_000))).as_deref(),
        Some(
            "a power ceiling of 185.0 W, the CPU's lowest draw of 26.4 W and the system reserve of \
             31.0 W come to 242.4 W, 2.4 W above the total draw limit of 240.0 W that the drain guard \
             learned"
        )
    );
}

#[test]
fn a_ceiling_above_the_limit_by_itself_says_so_before_what_is_not_known() {
    let found = run(&power(250_000), Some(230_000));
    let said = "a power ceiling of 250.0 W is 20.0 W above the power adapter's stored rating of \
                230.0 W, before the CPU's lowest draw and the system reserve, which are not known, \
                are counted";
    assert_eq!(adapter_warning(&found), Some((said, false)));
    // A fraction of a watt is shown as such.
    assert_eq!(
        text(200_000, rated(Some(199_500))).as_deref(),
        Some(
            "a power ceiling of 200.0 W is 0.5 W above the power adapter's stored rating of 199.5 W, \
             before the CPU's lowest draw and the system reserve, which are not known, are counted"
        )
    );
    // With the reserve known it is counted, and only the CPU is named.
    let reserve = AdapterFigures { cpu_floor_mw: None, ..measured() };
    assert_eq!(
        text(310_000, reserve).as_deref(),
        Some(
            "a power ceiling of 310.0 W and the system reserve of 31.0 W come to 341.0 W, 11.0 W \
             above the power adapter's stored rating of 330.0 W, before the CPU's lowest draw, which \
             is not known, is counted"
        )
    );
}

#[test]
fn what_is_known_within_the_limit_is_not_shown_to_fit_while_a_figure_is_missing() {
    for (ceiling, rating) in [(200_000, 330_000), (330_000, 330_000)] {
        let found = run(&power(ceiling), Some(rating));
        let said = format!(
            "a power ceiling of {}.0 W is within the power adapter's stored rating of 330.0 W, but \
             the CPU's lowest draw and the system reserve are not known, so it is not shown to fit; \
             the adapter budget's calibration measures the CPU's lowest draw and the system reserve",
            ceiling / 1000
        );
        assert_eq!(adapter_warning(&found), Some((said.as_str(), false)), "{ceiling}");
        assert!(!found.can_apply(), "it is a warning still, and needs acknowledging");
    }
    // One of the two known: it is counted, and the other is named.
    let reserve = AdapterFigures { cpu_floor_mw: None, ..measured() };
    assert_eq!(
        text(200_000, reserve).as_deref(),
        Some(
            "a power ceiling of 200.0 W and the system reserve of 31.0 W come to 231.0 W, within the \
             power adapter's stored rating of 330.0 W, but the CPU's lowest draw is not known, so it \
             is not shown to fit; the adapter budget's calibration measures the CPU's lowest draw"
        )
    );
    let cpu = AdapterFigures { reserve_mw: None, ..measured() };
    assert_eq!(
        text(200_000, cpu).as_deref(),
        Some(
            "a power ceiling of 200.0 W and the CPU's lowest draw of 26.4 W come to 226.4 W, within \
             the power adapter's stored rating of 330.0 W, but the system reserve is not known, so it \
             is not shown to fit; the adapter budget's calibration measures the system reserve"
        )
    );
}

#[test]
fn the_machines_other_gpus_are_counted_at_their_highest_limits() {
    let two = AdapterFigures { other_gpus_mw: 115_000, ..measured() };
    // 185 W, 115 W and 57.4 W are 357.4 W.
    assert_eq!(
        text(185_000, two).as_deref(),
        Some(
            "a power ceiling of 185.0 W, the other GPUs' highest power limits of 115.0 W, the CPU's \
             lowest draw of 26.4 W and the system reserve of 31.0 W come to 357.4 W, 27.4 W above the \
             power adapter's stored rating of 330.0 W"
        )
    );
    assert_eq!(text(157_600, two), None, "157.6 W, 115 W and 57.4 W are 330 W");
    // One whose highest limit is not known is named, and no calibration is
    // pointed to for it.
    let unknown = AdapterFigures { other_gpu_unknown: true, ..measured() };
    assert_eq!(
        text(185_000, unknown).as_deref(),
        Some(
            "a power ceiling of 185.0 W, the CPU's lowest draw of 26.4 W and the system reserve of \
             31.0 W come to 242.4 W, within the power adapter's stored rating of 330.0 W, but another \
             GPU's highest power limit is not known, so it is not shown to fit"
        )
    );
    assert_eq!(
        text(280_000, unknown).as_deref(),
        Some(
            "a power ceiling of 280.0 W, the CPU's lowest draw of 26.4 W and the system reserve of \
             31.0 W come to 337.4 W, 7.4 W above the power adapter's stored rating of 330.0 W, before \
             another GPU's highest power limit, which is not known, is counted"
        )
    );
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
         before the CPU's lowest draw and the system reserve, which are not known, are counted"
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
