//! The override after a start of Windows in Safe Mode, as an engine sees it
//! at the next start: the removal in Safe Mode closes the journal as
//! `removed_in_safe_mode`, which the state shows until the next apply, the
//! removal answers with the state, and an apply is made from it as from the
//! other closed states. On the fake backend and a class key in memory over
//! its driver key: no registry value is created, changed or deleted
//! anywhere.

use gt_core::{OverrideRequest, OverrideStatus};

use super::tests::test_trust;
use super::tests_ceiling::id;
use super::tests_override::{proof_value, TUESDAY, WEDNESDAY, WHO};
use super::tests_override_after::{After, THURSDAY};
use crate::ceiling::journal::Closing;
use crate::ceiling::remove_overrides_in_safe_mode;
use crate::testing::CeilingRegistry;

#[test]
fn an_override_removed_in_safe_mode_shows_so_until_the_next_apply() {
    let mut rig = After::new("safe-mode-closure");
    assert_eq!(rig.ceiling.key_now(), [proof_value()]);
    // Windows starts in Safe Mode on TUESDAY: no engine, no backend.
    let registry = CeilingRegistry::new(rig.ceiling.clone(), 0x10DE, 0x2860, Some(TUESDAY));
    let report = remove_overrides_in_safe_mode(&rig.dir, &test_trust(), &registry);
    assert!(report.is_complete(), "{:?}", report.lines());
    assert_eq!(registry.deleted(), ["romOverride00"]);
    assert!(rig.ceiling.key_now().is_empty());
    assert_eq!(rig.closed_how(), Some(Closing::RemovedInSafeMode));

    // The next normal start: the state says what happened, the decisions at
    // start have nothing to do, and a removal answers with the state.
    let lines = rig.restart(WEDNESDAY);
    assert!(lines.is_empty(), "{lines:?}");
    assert_eq!(rig.state().status, OverrideStatus::RemovedInSafeMode);
    let (state, left) = rig.engine().remove_override(&id(), WHO).unwrap();
    assert_eq!((state.status, left.len()), (OverrideStatus::RemovedInSafeMode, 0));
    assert!(rig.engine().keep_override(&id(), WHO).is_err(), "nothing to keep");

    // An apply is made from it, as from the other closed states.
    rig.restart(THURSDAY);
    let state = rig.engine().apply_override(&id(), &OverrideRequest::proof(), WHO).unwrap();
    assert_eq!(state.status, OverrideStatus::Written);
    assert_eq!(rig.ceiling.key_now(), [proof_value()]);
}
