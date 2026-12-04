//! The soft limit `adapter_rating` (rule 12), worked out from a state made
//! up in memory: each of its cases with its numbers, the ceiling that is
//! shown to fit and so has no warning, what is left for the CPU against the
//! most it has drawn, the limit named as what it is, acknowledged and not,
//! its place among the other warnings, and the requests that do not have
//! it. No engine, no backend, nothing written.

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
        image_read: gt_core::ImageRead::default(),
    }
}

/// A rating and nothing else: no reserve, the CPU not read, one GPU.
fn rated(rating_mw: Option<u32>) -> AdapterFigures {
    AdapterFigures { rating_mw, ..AdapterFigures::default() }
}

/// A 330 W adapter, a reserve of 31 W, and a CPU that has drawn up to 60 W
/// since the service started.
fn measured() -> AdapterFigures {
    AdapterFigures {
        rating_mw: Some(330_000),
        reserve_mw: Some(31_000),
        cpu_most_mw: Some(60_000),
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
    // the user's own included.
    let rest = AdapterFigures { rating_mw: None, own_limit_mw: Some(285_000), ..measured() };
    assert_eq!(text(200_000, rest).as_deref(), Some(said));
    // Unacknowledged it is the blocker `unacknowledged_warning`.
    let ids: Vec<_> = found.blockers.iter().map(|b| b.id).collect();
    assert_eq!(ids, [PlanBlockerId::UnacknowledgedWarning]);
    assert_eq!(blocker_texts(&found), ["the request does not acknowledge the warning adapter_rating"]);
    assert!(!found.can_apply());
}

#[test]
fn a_ceiling_that_leaves_the_cpu_what_it_has_drawn_has_no_such_warning() {
    // 185 W and 31 W are 216 W of 330 W: 114 W left, and the CPU drew 60 W.
    let found = run_with(&power(185_000), measured());
    assert_eq!(adapter_warning(&found), None, "{found:?}");
    assert!(found.warnings.is_empty() && found.can_apply(), "{found:?}");
    // Up to the most it drew: 239 W and 31 W leave 60 W.
    assert_eq!(text(239_000, measured()), None);
    assert_eq!(239_000 + 31_000 + 60_000, 330_000);
    // Acknowledging a warning that is not there stands in nobody's way, and
    // the other warnings are as they were.
    let far = OverrideRequest {
        acknowledged: vec![OverrideWarningId::FarAboveFactory, OverrideWarningId::AdapterRating],
        ..power(270_000)
    };
    // 270 W and 31 W leave 99 W of a 400 W adapter.
    let found = run_with(&far, AdapterFigures { rating_mw: Some(400_000), ..measured() });
    let ids: Vec<_> = found.warnings.iter().map(|w| w.id).collect();
    assert_eq!(ids, [OverrideWarningId::FarAboveFactory]);
    assert!(found.can_apply(), "{found:?}");
}

#[test]
fn a_ceiling_that_leaves_the_cpu_less_than_it_has_drawn_says_what_is_left() {
    // A tenth of a watt more: 59.9 W left.
    let said = "a power ceiling of 239.1 W and the system reserve of 31.0 W come to 270.1 W; that leaves \
                59.9 W of the total draw limit of 330.0 W for the CPU, which has drawn up to 60.0 W since \
                the service started";
    assert_eq!(text(239_100, measured()).as_deref(), Some(said));
    assert_eq!(239_100 + 31_000 + 59_900, 330_000);
    // A plan takes whole watts: a watt more, 59.0 W left.
    let found = run_with(&power(240_000), measured());
    let (warned, acknowledged) = adapter_warning(&found).expect("the warning");
    assert!(warned.contains("that leaves 59.0 W of the total draw limit") && !acknowledged, "{warned}");
    assert!(!found.can_apply(), "it is a warning, and needs acknowledging");
    // The CPU not read yet: what is left is said, and that its draw is not
    // known.
    let unread = AdapterFigures { cpu_most_mw: None, ..measured() };
    assert_eq!(
        text(185_000, unread).as_deref(),
        Some(
            "a power ceiling of 185.0 W and the system reserve of 31.0 W come to 216.0 W; that leaves \
             114.0 W of the total draw limit of 330.0 W for the CPU, whose draw since the service \
             started is not known"
        )
    );
}

#[test]
fn measured_figures_are_counted_to_a_tenth_of_a_watt_as_the_pages_show_them() {
    // The development laptop's own: 24.588 W drawn, a reserve of 27.811 W,
    // a limit of 300 W.
    let laptop = AdapterFigures {
        own_limit_mw: Some(300_000),
        cpu_most_mw: Some(24_588),
        reserve_mw: Some(27_811),
        ..measured()
    };
    // The sum that is judged is the sum that is said: 247.6 W, 27.8 W and
    // 24.6 W are 300 W, which fits; a tenth more does not.
    assert_eq!(text(247_600, laptop), None);
    assert_eq!(
        text(247_700, laptop).as_deref(),
        Some(
            "a power ceiling of 247.7 W and the system reserve of 27.8 W come to 275.5 W; that leaves \
             24.5 W of the total draw limit of 300.0 W set for this machine for the CPU, which has drawn \
             up to 24.6 W since the service started"
        )
    );
    assert_eq!(247_700 + 27_800 + 24_500, 300_000);
}

#[test]
fn everything_known_and_too_much_states_the_sum_and_by_how_much() {
    let found = run_with(&power(300_000), measured());
    let said = "a power ceiling of 300.0 W and the system reserve of 31.0 W come to 331.0 W, 1.0 W above \
                the power adapter's stored rating of 330.0 W";
    assert_eq!(adapter_warning(&found), Some((said, false)));
    assert!(!found.can_apply(), "it is a warning, and needs acknowledging");
    // The same whatever the CPU drew.
    assert_eq!(text(300_000, AdapterFigures { cpu_most_mw: None, ..measured() }).as_deref(), Some(said));
}

#[test]
fn the_limit_is_the_one_in_use_and_is_named_as_what_it_is() {
    let tail = |figures| {
        let said = text(280_000, figures).expect("311 W is above every limit here");
        said.split_once(" above ").expect("an above").1.to_owned()
    };
    // The user's own limit, below the rating.
    let own = AdapterFigures { own_limit_mw: Some(300_000), ..measured() };
    assert_eq!(tail(own), "the total draw limit of 300.0 W set for this machine");
    // The user's own limit never counts above the rating (one stored before
    // a lower rating was): the rating is the limit then, and is called so.
    let above = AdapterFigures { rating_mw: Some(300_000), own_limit_mw: Some(320_000), ..measured() };
    assert_eq!(tail(above), "the power adapter's stored rating of 300.0 W");
    // And the figures follow the limit: 216 W leaves 84 W of 300 W, and 4 W
    // of a limit of 220 W.
    assert_eq!(text(185_000, own), None);
    let low = AdapterFigures { own_limit_mw: Some(220_000), ..measured() };
    assert_eq!(
        text(185_000, low).as_deref(),
        Some(
            "a power ceiling of 185.0 W and the system reserve of 31.0 W come to 216.0 W; that leaves \
             4.0 W of the total draw limit of 220.0 W set for this machine for the CPU, which has drawn \
             up to 60.0 W since the service started"
        )
    );
}

#[test]
fn a_ceiling_above_the_limit_by_itself_says_so_before_what_is_not_known() {
    let found = run(&power(250_000), Some(230_000));
    let said = "a power ceiling of 250.0 W is 20.0 W above the power adapter's stored rating of \
                230.0 W, before the system reserve, which is not known, is counted";
    assert_eq!(adapter_warning(&found), Some((said, false)));
    // A fraction of a watt is shown as such.
    assert_eq!(
        text(200_000, rated(Some(199_500))).as_deref(),
        Some(
            "a power ceiling of 200.0 W is 0.5 W above the power adapter's stored rating of 199.5 W, \
             before the system reserve, which is not known, is counted"
        )
    );
}

#[test]
fn what_is_known_within_the_limit_is_not_shown_to_fit_while_a_figure_is_missing() {
    for (ceiling, rating) in [(200_000, 330_000), (330_000, 330_000)] {
        let found = run(&power(ceiling), Some(rating));
        let said = format!(
            "a power ceiling of {}.0 W is within the power adapter's stored rating of 330.0 W, but \
             the system reserve is not known, so it is not shown to fit; the adapter budget's \
             calibration measures the system reserve",
            ceiling / 1000
        );
        assert_eq!(adapter_warning(&found), Some((said.as_str(), false)), "{ceiling}");
        assert!(!found.can_apply(), "it is a warning still, and needs acknowledging");
    }
    // Both missing: both named, and the calibration for the one it measures.
    let both = AdapterFigures { other_gpu_unknown: true, ..rated(Some(330_000)) };
    assert_eq!(
        text(200_000, both).as_deref(),
        Some(
            "a power ceiling of 200.0 W is within the power adapter's stored rating of 330.0 W, but \
             another GPU's highest power limit and the system reserve are not known, so it is not shown \
             to fit; the adapter budget's calibration measures the system reserve"
        )
    );
}

#[test]
fn the_machines_other_gpus_are_counted_at_their_highest_limits() {
    let two = AdapterFigures { other_gpus_mw: 115_000, ..measured() };
    // 185 W, 115 W and 31 W are 331 W.
    assert_eq!(
        text(185_000, two).as_deref(),
        Some(
            "a power ceiling of 185.0 W, the other GPUs' highest power limits of 115.0 W and the system \
             reserve of 31.0 W come to 331.0 W, 1.0 W above the power adapter's stored rating of 330.0 W"
        )
    );
    assert_eq!(text(124_000, two), None, "124 W, 115 W and 31 W leave the 60 W the CPU drew");
    // One whose highest limit is not known is named, and no calibration is
    // pointed to for it.
    let unknown = AdapterFigures { other_gpu_unknown: true, ..measured() };
    assert_eq!(
        text(185_000, unknown).as_deref(),
        Some(
            "a power ceiling of 185.0 W and the system reserve of 31.0 W come to 216.0 W, within the \
             power adapter's stored rating of 330.0 W, but another GPU's highest power limit is not \
             known, so it is not shown to fit"
        )
    );
    assert_eq!(
        text(300_000, unknown).as_deref(),
        Some(
            "a power ceiling of 300.0 W and the system reserve of 31.0 W come to 331.0 W, 1.0 W above \
             the power adapter's stored rating of 330.0 W, before another GPU's highest power limit, \
             which is not known, is counted"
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
         before the system reserve, which is not known, is counted"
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
