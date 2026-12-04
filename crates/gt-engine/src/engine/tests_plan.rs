//! The plan of an override through the engine, on a fake backend: with and
//! without an image, with values in the key and with a key that could not
//! be read, in the service's engine and in direct mode. Nothing but
//! temporary folders is touched, and a plan writes nothing at all.

use std::fs;

use gt_core::{
    GpuError, MapError, OverrideRequest, OverrideWarningId, PlanBlockerId, PowerPolicyRole,
};

use super::tests::{gpu, temp_dir};
use super::tests_ceiling::{id, image, one_gpu};
use super::tests_ceiling_store::{in_dir, names, reader, service};
use super::*;
use crate::ceiling::plan::{PROOF_NEEDED, UNVALIDATED_NOT_ALLOWED};
use crate::ceiling::{PlanError, NO_IMAGE};
use crate::testing::{fake_current_map, fake_key_value, Fake, FakeCeiling};

fn ids(plan: &gt_core::OverridePlan) -> Vec<PlanBlockerId> {
    plan.blockers.iter().map(|blocker| blocker.id).collect()
}

/// What the old app applied: 250 W, 270 A and 17.8 A, acknowledging the
/// soft limit a power ceiling passes while the adapter budget's numbers
/// are not there to show that it fits.
fn three_ceilings() -> OverrideRequest {
    OverrideRequest {
        power_ceiling_mw: Some(250_000),
        core_rail_ceiling_ma: Some(270_000),
        input_current_ceiling_ma: Some(17_800),
        acknowledged: vec![OverrideWarningId::AdapterRating],
        ..OverrideRequest::default()
    }
}

#[test]
fn an_unknown_gpu_and_a_request_of_no_meaning_are_refused_before_anything_is_read() {
    let (engine, ceiling) = one_gpu();
    let nobody = GpuId::new("nope");
    let refused = engine.plan_override(&nobody, &OverrideRequest::proof()).unwrap_err();
    assert_eq!(refused, PlanError::UnknownGpu(nobody));
    assert_eq!(refused.to_string(), "there is no GPU with the id `nope`");
    let refused = engine.plan_override(&id(), &OverrideRequest::default()).unwrap_err();
    let text = "the request names neither the proof nor a ceiling";
    assert_eq!(refused, PlanError::Invalid(text.into()));
    assert_eq!(ceiling.key_reads(), 0);
    assert!(ceiling.handed().is_empty() && ceiling.encoded().is_empty());
}

#[test]
fn without_an_image_there_is_no_map_and_the_key_is_still_read() {
    let (engine, ceiling) = one_gpu();
    let plan = engine.plan_override(&id(), &three_ceilings()).unwrap();
    assert!(plan.values.is_empty() && plan.warnings.is_empty());
    use PlanBlockerId::*;
    assert_eq!(ids(&plan), [NoMap, ProofNeeded, UnvalidatedNotAllowed]);
    assert_eq!(plan.blockers[0].text, NO_IMAGE);
    assert_eq!(ceiling.key_reads(), 1, "a fresh read of the key");
    assert!(ceiling.encoded().is_empty(), "nothing to encode without a map");

    // An image that does not reconcile: the reason is the backend's.
    let bytes = image(3, 128);
    let why = "the image does not reconcile with what the driver reports";
    ceiling.set_map(&bytes, Err(MapError::DoesNotReconcile(why.into())));
    engine.put_firmware_image(&id(), &bytes).unwrap();
    let plan = engine.plan_override(&id(), &OverrideRequest::proof()).unwrap();
    assert_eq!(ids(&plan), [NoMap]);
    assert_eq!(plan.blockers[0].text, why);
}

#[test]
fn with_an_image_the_plan_is_built_from_a_fresh_map_and_the_backends_encoding() {
    let (engine, ceiling) = one_gpu();
    let bytes = image(1, 256);
    ceiling.set_map(&bytes, Ok(fake_current_map()));
    engine.put_firmware_image(&id(), &bytes).unwrap();
    let handed = ceiling.handed().len();
    let plan = engine.plan_override(&id(), &three_ceilings()).unwrap();
    assert_eq!(ceiling.handed().len(), handed + 1, "the map is built again for the plan");
    assert_eq!(ceiling.encoded(), [vec![(0x100A, 250_000), (0x104A, 270_000), (0x108A, 17_800)]]);
    assert_eq!(plan.gpu, id());
    assert!(!plan.proof);
    let names: Vec<_> = plan.values.iter().map(|value| value.name.as_str()).collect();
    assert_eq!(names, ["romOverride00", "romOverride01", "romOverride02"]);
    // The fake's encoding: version 1.0, the offset, a length of 4, 250 W.
    assert_eq!(plan.values[0].data_hex, "01000000000a1000000490d00300");
    let roles: Vec<_> = plan.values.iter().map(|value| value.touches.role).collect();
    let expected =
        [PowerPolicyRole::TotalBoardPower, PowerPolicyRole::CoreRail, PowerPolicyRole::BoardInputCurrent];
    assert_eq!(roles, expected);
    // No adapter rating is stored: the one warning, acknowledged.
    let warned: Vec<_> = plan.warnings.iter().map(|w| (w.id, w.acknowledged)).collect();
    assert_eq!(warned, [(OverrideWarningId::AdapterRating, true)], "{plan:?}");
    // In this build no proof has passed and the switch is off, always.
    let texts: Vec<_> = plan.blockers.iter().map(|blocker| blocker.text.as_str()).collect();
    assert_eq!(texts, [PROOF_NEEDED, UNVALIDATED_NOT_ALLOWED]);

    // The proof has neither, and so nothing stands in its way.
    let proof = engine.plan_override(&id(), &OverrideRequest::proof()).unwrap();
    assert!(proof.proof && proof.can_apply(), "{proof:?}");
    assert_eq!(proof.values[0].value, 174_000);

    // A warning, acknowledged or not.
    let far = OverrideRequest { power_ceiling_mw: Some(300_000), ..OverrideRequest::default() };
    let plan = engine.plan_override(&id(), &far).unwrap();
    assert_eq!(plan.warnings[0].id, OverrideWarningId::FarAboveFactory);
    assert_eq!(ids(&plan).last(), Some(&PlanBlockerId::UnacknowledgedWarning));
    let both = vec![OverrideWarningId::FarAboveFactory, OverrideWarningId::AdapterRating];
    let acknowledged = OverrideRequest { acknowledged: both, ..far };
    let plan = engine.plan_override(&id(), &acknowledged).unwrap();
    assert_eq!(ids(&plan), [PlanBlockerId::ProofNeeded, PlanBlockerId::UnvalidatedNotAllowed]);

    // The errors of the rules, and a backend that refuses to encode.
    let low = OverrideRequest { power_ceiling_mw: Some(170_000), ..OverrideRequest::default() };
    assert!(matches!(engine.plan_override(&id(), &low), Err(PlanError::OutOfRange(_))));
    ceiling.refuse_encoding(Some(GpuError::other("the firmware version cannot be encoded")));
    let refused = engine.plan_override(&id(), &OverrideRequest::proof()).unwrap_err();
    assert_eq!(refused, PlanError::Invalid("the firmware version cannot be encoded".into()));
}

#[test]
fn values_in_the_key_and_a_key_that_could_not_be_read_stand_in_the_way() {
    let (engine, ceiling) = one_gpu();
    let bytes = image(2, 256);
    ceiling.set_map(&bytes, Ok(fake_current_map()));
    engine.put_firmware_image(&id(), &bytes).unwrap();
    ceiling.set_key_values(vec![
        fake_key_value("romOverride00", 0x100A, 250_000),
        fake_key_value("romOverride01", 0x104A, 270_000),
    ]);
    let plan = engine.plan_override(&id(), &OverrideRequest::proof()).unwrap();
    assert_eq!(ids(&plan), [PlanBlockerId::ForeignValues]);
    assert!(plan.blockers[0].text.starts_with("the GPU's driver key holds 2 override values"));
    assert_eq!(plan.values.len(), 1, "the plan is still worked out");

    ceiling.fail_key(GpuError::AccessDenied { what: "the GPU's driver key".into() });
    let plan = engine.plan_override(&id(), &OverrideRequest::proof()).unwrap();
    assert_eq!(ids(&plan), [PlanBlockerId::ForeignValues]);
    let text = "the GPU's driver key could not be read (access denied: the GPU's driver key), so \
                it is not known whether it holds override values that GPUTuner did not write; \
                GPUTuner writes none until the key can be read";
    assert_eq!(plan.blockers[0].text, text);
}

#[test]
fn a_backend_with_no_override_plans_nothing() {
    let engine = super::tests_store::start(
        vec![gpu("g0", Fake { name: "generic", ..Fake::default() })],
        crate::baseline_store::BaselineStore::Memory,
        JournalFinding::default(),
    );
    let plan = engine.plan_override(&id(), &OverrideRequest::proof()).unwrap();
    assert!(plan.values.is_empty());
    assert_eq!(ids(&plan), [PlanBlockerId::NoMap, PlanBlockerId::ForeignValues]);
}

#[test]
fn a_plan_works_in_direct_mode_from_an_image_given_to_that_engine_and_writes_nothing() {
    let dir = temp_dir("plan-direct");
    let ceiling = FakeCeiling::new();
    let (stored, given) = (image(1, 4_096), image(2, 6_000));
    ceiling.set_map(&stored, Ok(fake_current_map()));
    let mut other = fake_current_map();
    other.policies[0].max.factory = 180_000;
    ceiling.set_map(&given, Ok(other));
    // The service keeps an image in the data folder, and plans from it.
    let engine = service(in_dir(&dir), &ceiling);
    engine.put_firmware_image(&id(), &stored).unwrap();
    let files = names(&dir);
    let plan = engine.plan_override(&id(), &three_ceilings()).unwrap();
    assert_eq!(plan.values[0].touches.factory, 175_000);
    assert_eq!(names(&dir), files, "a plan writes nothing");
    drop(engine);

    // Direct mode stores nothing: it plans from the stored image, and from
    // an image given to it once it has one.
    let direct = reader(in_dir(&dir), &ceiling);
    let plan = direct.plan_override(&id(), &three_ceilings()).unwrap();
    assert_eq!(plan.values[0].touches.factory, 175_000);
    direct.put_firmware_image(&id(), &given).unwrap();
    let plan = direct.plan_override(&id(), &three_ceilings()).unwrap();
    assert_eq!(plan.values[0].touches.factory, 180_000);
    assert_eq!(names(&dir), files);
    drop(direct);

    // With no folder at all, from what it holds in memory.
    let direct = reader(crate::baseline_store::BaselineStore::Memory, &ceiling);
    let plan = direct.plan_override(&id(), &three_ceilings()).unwrap();
    assert_eq!(plan.blockers[0].id, PlanBlockerId::NoMap);
    direct.put_firmware_image(&id(), &given).unwrap();
    let plan = direct.plan_override(&id(), &OverrideRequest::proof()).unwrap();
    assert_eq!(plan.values[0].value, 179_000);
    drop(direct);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_plan_reads_the_adapter_rating_stored_now() {
    let (engine, ceiling) = one_gpu();
    let bytes = image(4, 256);
    ceiling.set_map(&bytes, Ok(fake_current_map()));
    engine.put_firmware_image(&id(), &bytes).unwrap();
    let request = OverrideRequest { power_ceiling_mw: Some(200_000), ..OverrideRequest::default() };
    let text = |engine: &Engine| {
        let plan = engine.plan_override(&id(), &request).unwrap();
        let found = plan.warnings.iter().find(|w| w.id == OverrideWarningId::AdapterRating);
        found.map(|w| w.text.clone()).unwrap()
    };
    assert!(text(&engine).starts_with("no power adapter rating is stored for this machine"));
    engine.set_adapter_rating(Some(180_000)).unwrap();
    assert!(text(&engine).starts_with("a power ceiling of 200.0 W is 20.0 W above"), "{}", text(&engine));
    engine.set_adapter_rating(Some(330_000)).unwrap();
    assert!(text(&engine).contains("is within the power adapter's stored rating of 330.0 W"));
    engine.set_adapter_rating(None).unwrap();
    assert!(text(&engine).starts_with("no power adapter rating is stored"));
}

#[test]
fn the_plan_counts_the_budgets_numbers_as_they_are_stored_now() {
    use crate::budget::{file, BudgetFile};
    let dir = temp_dir("plan-adapter-fit");
    // No reserve is stored yet, and the CPU's draw was not read.
    file::save(&dir, &super::tests::test_trust(), &BudgetFile::default()).unwrap();
    let ceiling = FakeCeiling::new();
    let bytes = image(4, 256);
    ceiling.set_map(&bytes, Ok(fake_current_map()));
    let engine = service(in_dir(&dir), &ceiling);
    engine.put_firmware_image(&id(), &bytes).unwrap();
    engine.set_adapter_rating(Some(330_000)).unwrap();
    let request = |mw| OverrideRequest { power_ceiling_mw: Some(mw), ..OverrideRequest::default() };
    let warned = |mw| {
        let plan = engine.plan_override(&id(), &request(mw)).unwrap();
        let found = plan.warnings.iter().find(|w| w.id == OverrideWarningId::AdapterRating);
        found.map(|w| w.text.clone())
    };
    assert_eq!(
        warned(200_000).as_deref(),
        Some(
            "a power ceiling of 200.0 W is within the power adapter's stored rating of 330.0 W, but \
             the system reserve is not known, so it is not shown to fit; the adapter budget's \
             calibration measures the system reserve"
        )
    );
    // With a reserve of 31 W the sum is known, but what the CPU draws is not.
    engine.set_system_reserve(Some(31_000), "a test").unwrap();
    assert_eq!(
        warned(200_000).as_deref(),
        Some(
            "a power ceiling of 200.0 W and the system reserve of 31.0 W come to 231.0 W; that leaves \
             99.0 W of the total draw limit of 330.0 W for the CPU, whose draw since the service \
             started is not known"
        )
    );
    // The CPU drew at most 90 W since the service started: 99 W is enough,
    // and the warning is gone, with its blocker.
    let cpu = |mw: u32| {
        let sample = SystemSample { on_ac: Some(true), cpu_package_power_mw: Some(mw), ..SystemSample::empty(0) };
        engine.calibration_sample(&SampleEvent::System { sample });
    };
    cpu(90_000);
    cpu(40_000);
    assert_eq!(warned(200_000), None);
    let plan = engine.plan_override(&id(), &request(200_000)).unwrap();
    assert!(!ids(&plan).contains(&PlanBlockerId::UnacknowledgedWarning), "{plan:?}");
    // Once it drew 120 W, 99 W is not.
    cpu(120_000);
    assert_eq!(
        warned(200_000).as_deref(),
        Some(
            "a power ceiling of 200.0 W and the system reserve of 31.0 W come to 231.0 W; that leaves \
             99.0 W of the total draw limit of 330.0 W for the CPU, which has drawn up to 120.0 W since \
             the service started"
        )
    );
    // The user's own limit of 250 W is the one in use.
    engine.set_total_draw_limit(Some(250_000), "a test").unwrap();
    assert_eq!(
        warned(200_000).as_deref(),
        Some(
            "a power ceiling of 200.0 W and the system reserve of 31.0 W come to 231.0 W; that leaves \
             19.0 W of the total draw limit of 250.0 W set for this machine for the CPU, which has drawn \
             up to 120.0 W since the service started"
        )
    );
    assert_eq!(
        warned(240_000).as_deref(),
        Some(
            "a power ceiling of 240.0 W and the system reserve of 31.0 W come to 271.0 W, 21.0 W above \
             the total draw limit of 250.0 W set for this machine"
        )
    );
    // The sum is checked: 231 W and 19 W are the 250 W.
    assert_eq!(231_000 + 19_000, 250_000);
    // Planning wrote nothing but what the test stored itself.
    assert!(ceiling.writes().is_empty(), "a plan writes nothing to the key");
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}
