//! A second cap that fails part way and whose put-back fails too, through
//! the engine, on a power plan in memory: the journal's entry remembers
//! every value of this app's that may be in the plan, across a restart, so
//! that the next start puts back a class that still holds the first cap.
//! No real power plan is read or written.

use std::fs;

use super::tests::test_trust;
use super::tests_cpu_cap::{cap_engine, CapRig, WHO};
use crate::cpu_cap::journal::{self, CapFile};
use crate::testing::{FakePlanWrite, FakePowerPlan, BALANCED};
use crate::tuning::store::Phase;

/// A first cap of 3000 MHz; a second of 2500 MHz written to class 0 only,
/// then refused; its put-back refused as well. Class 1 and 2 still hold the
/// first cap. Until 2026-12-02 the entry kept only the second value, and
/// the next start put back class 0 alone: the first cap stayed in classes
/// 1 and 2 with nobody watching.
#[test]
fn a_second_cap_that_failed_part_way_is_put_back_whole_at_the_next_start() {
    let rig = CapRig::new("cap-second-part-way", FakePowerPlan::laptop());
    rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    rig.plan.script_writes(vec![
        FakePlanWrite::Partly(1),
        FakePlanWrite::Refused("access is denied".into()),
    ]);
    let error = rig.engine.set_cpu_cap(2_500, WHO).unwrap_err();
    assert!(error.to_string().contains("could not be put back"), "{error}");
    let left = [2_500, 3_000, 3_000];
    assert_eq!(rig.plan.caps(BALANCED), Some(left));
    let mut file: CapFile = rig.journal();
    let entry = file.entry.as_mut().expect("the entry stays");
    assert_eq!((entry.phase, entry.applied_mhz), (Phase::Pending, 2_500));

    // The service ends there; the next start is another process. The plan
    // is as the failure left it.
    let CapRig { dir, plan, mut engine, .. } = rig;
    engine.shutdown();
    drop(engine);
    entry.process = 2;
    journal::save(&dir, &test_trust(), &file).unwrap();
    plan.set_caps(BALANCED, left);
    let mut engine = cap_engine(&dir, &plan);
    let lines = engine.cpu_cap_at_start();
    // Every class is put back, the first cap's too ...
    assert!(lines[0].contains("2500 MHz / 3000 MHz / 3000 MHz -> no cap"), "{lines:?}");
    // ... and then the user's stored limit, the first cap's 3000 MHz (the
    // second was never stored), is applied again (since 2026-12-03).
    assert_eq!(plan.caps(BALANCED), Some([3_000; 3]), "{lines:?}");
    let entry = journal::load(&dir, &test_trust()).unwrap().entry.expect("the stored limits' entry");
    assert_eq!((entry.applied_mhz, entry.before_mhz), (3_000, [0; 3]));
    engine.shutdown();
    drop(engine);
    let _ = fs::remove_dir_all(&dir);
}

/// The values the entry remembers: none beside its own for a first cap and
/// once a second has read back whole; and a journal of an older build,
/// without the field, reads as "only the one value".
#[test]
fn the_entry_forgets_the_first_cap_once_the_second_has_read_back() {
    let rig = CapRig::new("cap-second-whole", FakePowerPlan::laptop());
    rig.engine.set_cpu_cap(3_000, WHO).unwrap();
    assert!(rig.journal().entry.unwrap().earlier_mhz.is_empty());
    rig.engine.set_cpu_cap(2_500, WHO).unwrap();
    let entry = rig.journal().entry.unwrap();
    assert_eq!((entry.applied_mhz, entry.phase), (2_500, Phase::Applied));
    assert!(entry.earlier_mhz.is_empty(), "{:?}", entry.earlier_mhz);
    // An older build's journal.
    let mut older = serde_json::to_value(rig.journal()).unwrap();
    older["entry"].as_object_mut().unwrap().remove("earlier_mhz");
    let read: CapFile = serde_json::from_value(older).unwrap();
    assert_eq!(read, rig.journal());
    rig.finish();
}
