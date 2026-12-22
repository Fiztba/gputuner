//! A draft that marks a raised profile "apply at start" and changes its
//! values in the same save. Changed values lose a raised profile's mark
//! (it has to be kept again before it may be marked), so the mark does not
//! stand; the other profiles of that GPU model keep theirs, and the answer
//! says why the mark was not given. On the machine of `tests_ceiling_path`
//! (fake backend, data folder under the system temp directory); no registry
//! value is touched and no hardware is written but the fake's.

use gt_core::{ProfileDraft, ProfileState};

use super::tests::test_trust;
use super::tests_ceiling::id;
use super::tests_ceiling_path::Machine;
use super::tests_raised_start::{draft, marked, power_limit};
use crate::profiles::store::load_stored;
use crate::profiles::MARK_LOST_WITH_VALUES;
use crate::ApplyLevel::Override;

#[test]
fn a_mark_lost_with_changed_values_leaves_the_other_profiles_marked_and_says_why() {
    let mut machine = Machine::new("raised-draft-mark");
    machine.ceiling_on_trial();
    let engine = machine.engine();
    // "Within" (170 W, at or below the factory 175 W) is marked for start.
    let within = engine.put_profile(&draft("Within", 170_000, true)).unwrap();
    assert!(within.automatic.any());
    // "Raised" (190 W) is applied with `override` and kept, not marked.
    let raised = engine.put_profile_as(&draft("Raised", 190_000, false), Override).unwrap();
    engine.apply_profile(&id(), &raised.id, Override).unwrap();
    let (raised, _) = engine.keep(&id()).unwrap();
    engine.revert(&id()).unwrap();
    let stored_before = load_stored(&machine.dir, &test_trust()).unwrap();

    // One save: new values, and "apply at start" ticked.
    let edit = ProfileDraft { values: power_limit(185_000), ..marked(&raised, true) };
    let answer = engine.put_profile_as(&edit, Override).unwrap();
    // The values are stored; the mark is not given, and the answer says why.
    assert_eq!(answer.values, power_limit(185_000));
    assert_eq!((answer.state, answer.automatic.any()), (ProfileState::Untested, false));
    // The profile that was marked keeps its mark, untouched.
    let profiles = engine.profiles();
    let within_now = profiles.iter().find(|profile| profile.id == within.id).unwrap();
    assert!(within_now.automatic.any(), "the other profile lost its mark");
    assert_eq!(answer.state_detail.as_deref(), Some(MARK_LOST_WITH_VALUES));
    assert_eq!(within_now.updated_at_unix_s, within.updated_at_unix_s);
    let stored = load_stored(&machine.dir, &test_trust()).unwrap();
    let within_stored = stored.profiles.iter().find(|profile| profile.id == within.id).unwrap();
    assert!(within_stored.automatic.any());
    assert_eq!(stored.override_marks, stored_before.override_marks);
    // So a profile of that model is still applied at start.
    assert_eq!(profiles.iter().filter(|profile| profile.automatic.any()).count(), 1);
}

#[test]
fn a_mark_that_stands_still_unmarks_the_other_profiles() {
    let mut machine = Machine::new("raised-draft-stands");
    machine.ceiling_on_trial();
    let engine = machine.engine();
    let within = engine.put_profile(&draft("Within", 170_000, true)).unwrap();
    let raised = engine.put_profile_as(&draft("Raised", 190_000, false), Override).unwrap();
    engine.apply_profile(&id(), &raised.id, Override).unwrap();
    let (raised, _) = engine.keep(&id()).unwrap();
    engine.pass_stability_test(&id());
    engine.revert(&id()).unwrap();
    // The same values, marked by `override`: the mark stands, and the
    // other profile of the model loses its own, as before.
    let answer = engine.put_profile_as(&marked(&raised, true), Override).unwrap();
    assert!(answer.automatic.any());
    assert_eq!(answer.state_detail, None);
    let profiles = engine.profiles();
    let within_now = profiles.iter().find(|profile| profile.id == within.id).unwrap();
    assert!(!within_now.automatic.any());
    // And a mark at the `tune` level on changed values at or below the
    // factory maximum stands as well, and unmarks the raised one.
    let edit = ProfileDraft { values: power_limit(165_000), ..marked(within_now, true) };
    let answer = engine.put_profile(&edit).unwrap();
    assert!(answer.automatic.any());
    assert_eq!(answer.state_detail, None);
    let raised_now = engine.profiles().into_iter().find(|profile| profile.id == raised.id).unwrap();
    assert!(!raised_now.automatic.any());
}
