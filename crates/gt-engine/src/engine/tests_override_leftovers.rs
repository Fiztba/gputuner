//! Brief P45-O: five leftovers in the power-ceiling override. On the fake
//! backend, whose driver key is a list held in memory, and fresh folders
//! under the system temp directory. No registry value is created, changed
//! or deleted anywhere, and no hardware is touched.

use gt_core::{OverrideRequest, PlanBlockerId};

use super::tests_ceiling::id;
use super::tests_override::{WEDNESDAY, WHO};
use super::tests_override_after::After;
use crate::ceiling::{proofs, OverrideError};

fn has(lines: &[String], text: &str) -> bool {
    lines.iter().any(|line| line.contains(text))
}

/// Garbage in the place of the record of proofs: a file that is there and
/// cannot be read.
const GARBAGE: &[u8] = b"{ held by somebody, half written";

// ---- 1. A store of proofs that cannot be read is not "no record" ----

#[test]
fn a_record_of_proofs_that_cannot_be_read_blocks_every_plan_the_proofs_included() {
    let mut rig = After::new("p45-proofs-unread");
    // The proof fails, and that is recorded.
    rig.checked_with(175_000);
    rig.restart(WEDNESDAY);
    let first = |request: &OverrideRequest| rig_first(&rig, request);
    assert_eq!(first(&OverrideRequest::proof()).0, PlanBlockerId::ProofFailed);
    // The record cannot be read for a moment.
    let path = rig.dir.join(proofs::PROOFS_FILE);
    let kept = std::fs::read(&path).unwrap();
    std::fs::write(&path, GARBAGE).unwrap();
    for request in [OverrideRequest::proof(), super::tests_ceiling_path::ceiling_request()] {
        let (id, text) = rig_first(&rig, &request);
        assert_eq!(id, PlanBlockerId::ProofFailed, "{text}");
        assert!(text.starts_with("the record of proofs cannot be read ("), "{text}");
        assert!(text.contains("proofs.json"), "{text}");
        let plan = rig.engine().plan_override(&id_(), &request).unwrap();
        let ids: Vec<PlanBlockerId> = plan.blockers.iter().map(|b| b.id).collect();
        assert!(!ids.contains(&PlanBlockerId::ProofNeeded), "no proof is suggested: {ids:?}");
    }
    let error = rig.engine().apply_override(&id(), &OverrideRequest::proof(), WHO).unwrap_err();
    assert!(matches!(error, OverrideError::Blocked { first: PlanBlockerId::ProofFailed, .. }), "{error:?}");
    assert!(rig.ceiling.key_now().is_empty(), "nothing written");
    // Read again: the failure stands, by itself.
    std::fs::write(&path, &kept).unwrap();
    let (id, text) = rig_first(&rig, &OverrideRequest::proof());
    assert_eq!(id, PlanBlockerId::ProofFailed);
    assert!(text.contains("still reads 175.0 W"), "{text}");
}

#[test]
fn a_record_of_proofs_that_is_not_there_is_still_no_record() {
    let rig = After::new("p45-proofs-missing");
    assert!(!rig.dir.join(proofs::PROOFS_FILE).exists());
    let plan = rig.engine().plan_override(&id(), &OverrideRequest::proof()).unwrap();
    assert!(plan.blockers.iter().all(|b| b.id != PlanBlockerId::ProofFailed), "{:?}", plan.blockers);
    let plan = rig.engine().plan_override(&id(), &super::tests_ceiling_path::ceiling_request()).unwrap();
    assert_eq!(plan.blockers[0].id, PlanBlockerId::ProofNeeded);
}

#[test]
fn a_verdict_over_a_record_that_cannot_be_read_does_not_erase_it() {
    let mut rig = After::new("p45-proofs-writer");
    let path = rig.dir.join(proofs::PROOFS_FILE);
    std::fs::write(&path, GARBAGE).unwrap();
    let lines = rig.checked_with(174_000);
    assert!(has(&lines, "the proof passed, and its outcome could not be recorded"), "{lines:?}");
    assert_eq!(std::fs::read(&path).unwrap(), GARBAGE, "left as it was");
}

// ---- 3. The removal after a reload that failed sends the `override` event ----

/// The engine's `override` events since the last look, with its sampler
/// stopped first so that samples do not push them out of the queue.
fn listen(engine: &super::Engine) -> std::sync::mpsc::Receiver<crate::EngineEvent> {
    assert!(engine.shutdown_within(std::time::Duration::from_secs(10)), "the sampler stopped");
    engine.subscribe_events()
}

fn told(events: &std::sync::mpsc::Receiver<crate::EngineEvent>) -> Vec<gt_core::OverrideState> {
    events
        .try_iter()
        .filter_map(|event| match event {
            crate::EngineEvent::Override { state } => Some(state),
            _ => None,
        })
        .collect()
}

#[test]
fn the_removal_after_a_reload_that_failed_sends_the_state_afterwards() {
    use super::tests_ceiling_path::Machine;
    use crate::testing::CeilingRegistry;
    use gt_core::{BackendHealth, OverrideStatus};
    use std::sync::Arc;

    let mut machine = Machine::new("p45-reload-failed-event");
    machine.proof_written();
    machine.begin().0.unwrap();
    machine.engine().close_hardware(std::time::Duration::from_secs(3));
    // The adapter came back with the GPU unwell: an engine that is not
    // closed and has the GPU, but is not well for the reload.
    let degraded = machine.gpu_with(BackendHealth::Degraded("nvml.dll could not be loaded".into()));
    drop(machine.replace_beside(vec![degraded]));
    let registry = Arc::new(CeilingRegistry::new(machine.ceiling.clone(), 0x10de, 0x2860, Some(MONDAY_)));
    machine.engine_mut().use_class_key(registry.clone());
    let events = listen(machine.engine());
    let done = machine.engine().reload_not_back(&id());
    assert!(done.restart_again, "{:?}", done.lines);
    assert_eq!(registry.deleted(), ["romOverride00"]);
    let sent = told(&events);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].status, OverrideStatus::ReloadFailed);
    assert_eq!(sent[0], machine.state(), "the state as get_override gives it");
    // An engine that is closed touches no backend, and sends nothing.
    let mut machine = Machine::new("p45-reload-failed-closed");
    machine.proof_written();
    let registry = Arc::new(CeilingRegistry::new(machine.ceiling.clone(), 0x10de, 0x2860, Some(MONDAY_)));
    machine.engine_mut().use_class_key(registry.clone());
    machine.begin().0.unwrap();
    let events = listen(machine.engine());
    machine.engine().close_hardware(std::time::Duration::from_secs(3));
    let done = machine.engine().reload_not_back(&id());
    assert!(done.restart_again, "{:?}", done.lines);
    assert!(told(&events).is_empty());
}

const MONDAY_: u64 = super::tests_override::MONDAY;

// ---- 4. An owed deletion on a closed journal of a GPU that is missing ----

/// The proof's journal closed as `removed_externally` with its deletion
/// owed, as a removal of a partly removed override that failed part way
/// leaves it; its value is still in the key byte for byte.
fn closed_with_a_deletion_owed(rig: &After) {
    use crate::ceiling::journal::{self, Closing, JournalStatus, Owed};
    let trust = super::tests::test_trust();
    let mut entry = rig.journal();
    let detail = "somebody else changed romOverride01, which GPUTuner wrote".to_owned();
    entry.status = JournalStatus::Closed { closed_at_unix_s: 5, how: Closing::RemovedExternally, detail };
    let reason = "a client removed the override after somebody else had removed or changed part of it".to_owned();
    entry.owed = Some(Owed { how: Closing::RemovedExternally, reason });
    journal::save(&rig.dir, &trust, &entry).unwrap();
}

#[test]
fn an_owed_deletion_on_a_closed_journal_of_a_missing_gpu_is_decided_by_the_rule_of_an_open_one() {
    use super::tests_override::TUESDAY;
    use crate::ceiling::journal::Closing;
    let mut rig = After::new("p45-owed-closed-missing");
    closed_with_a_deletion_owed(&rig);
    rig.restart_with(TUESDAY, Vec::new());
    let lines = rig.engine().override_at_start(false);
    assert!(has(&lines, "a client removed the override after somebody else had removed or changed part of it, so the values GPUTuner wrote (romOverride00) are deleted and the override journal is closed as removed externally"), "{lines:?}");
    assert!(has(&lines, "override on GPU g0: nothing was deleted, because the GPU was not found; the deletion is owed, and is made at a later start of the service"), "{lines:?}");
    assert_eq!(rig.ceiling.key_now().len(), 1, "nothing could be deleted");
    assert!(rig.journal().owed.is_some(), "still owed");
    assert_eq!(rig.closed_how(), Some(Closing::RemovedExternally), "still closed as it was");
    // Found again: the deletion is made, and the journal stays closed so.
    let lines = rig.restart(TUESDAY);
    assert!(has(&lines, "deleted romOverride00 = 01000000000a10000004b0a70200"), "{lines:?}");
    assert!(rig.ceiling.key_now().is_empty());
    assert_eq!(rig.journal().owed, None);
    assert_eq!(rig.closed_how(), Some(Closing::RemovedExternally));
}

/// The first blocker of a plan of `request` on `g0`, with its sentence.
fn rig_first(rig: &After, request: &OverrideRequest) -> (PlanBlockerId, String) {
    let plan = rig.engine().plan_override(&id(), request).unwrap();
    let first = plan.blockers.first().expect("a blocker");
    (first.id, first.text.clone())
}

fn id_() -> gt_core::GpuId {
    id()
}
