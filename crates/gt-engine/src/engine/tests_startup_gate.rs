//! When start-up apply leaves a GPU alone: no kept profile, values already
//! applied, a state that is not known; and that each GPU is decided on its
//! own. On fake temperature limits; no hardware is touched.

use gt_core::{IncidentKind, ProfileDraft, ProfileState, TuningSource, TuningStatus};

use super::tests::test_trust;
use super::tests_profiles::change_of;
use super::tests_startup::{kept_and_marked, service_run, MONDAY, TUESDAY};
use super::tests_tuning::{id, limit_mc, rig, Rig};
use super::tests_tuning_recovery::pending_entry;
use super::*;
use crate::profiles::store::{self, StartPhase, StartRecord, StartRecords};
use crate::profiles::Settle;
use crate::testing::FakeLimit;
use crate::tuning::store::{self as journal_store, Journal, JournalEntry, Phase};

use ProfileState::{Kept, Suspect};

#[test]
fn only_a_kept_profile_is_applied_at_start_and_never_on_top_of_other_values() {
    let first = rig("start-not-kept");
    // No profile is marked.
    let quiet = first.save("Quiet", 80_000);
    let Rig { dir, limit, engine } = first;
    drop(engine);
    let run = service_run(&dir, &limit, Some(MONDAY));
    assert_eq!(run.start(), "start-up apply: no profile is marked to be applied at start");
    // Marked, and not kept: untested, then on trial.
    let marked = ProfileDraft { automatic: gt_core::Automatic::BOTH, ..change_of(&quiet) };
    run.engine.put_profile(&marked).unwrap();
    let line = run.start();
    assert!(line.contains("is not applied: it is untested, and only a kept profile"), "{line}");
    run.apply_profile(&quiet.id);
    let line = run.start();
    assert!(line.contains("it is on_trial"), "{line}");
    assert_eq!(run.record(), None, "no record was started for any of this");
    assert_eq!(run.limit.writes(), [80_000], "only the apply the test made by hand");

    // Kept, with values already applied to the GPU: nothing on top.
    run.engine.keep(&id()).unwrap();
    let line = run.start();
    assert!(line.contains("is not applied: values are already applied to this GPU"), "{line}");
    assert_eq!(run.state().last_incident.unwrap().kind, IncidentKind::StartApplyRefused);
    assert_eq!(run.record(), None);
    assert_eq!(run.limit.writes(), [80_000]);
    run.engine.revert(&id()).unwrap();
    run.finish();
}

#[test]
fn nothing_is_applied_at_start_while_what_is_applied_is_not_known() {
    let (dir, limit, quiet) = kept_and_marked("start-unknown");
    // A journal entry from a run that ended without a word, and a GPU whose
    // limit cannot be read when this run sorts the journal out.
    let entry = JournalEntry { phase: Phase::Applied, ..pending_entry() };
    let mut journal = Journal::default();
    journal.set_entry(entry);
    journal_store::save_journal(&dir, &test_trust(), &journal).unwrap();
    limit.set_current(80_000);
    limit.fail_reads(Some(GpuError::DeviceNotFound));
    let run = service_run(&dir, &limit, Some(MONDAY));
    limit.fail_reads(None);
    assert_eq!(run.state().status, TuningStatus::Unknown);
    let writes = run.limit.writes();
    let line = run.start();
    assert!(line.contains("is not applied: what is applied to this GPU is not known"), "{line}");
    assert_eq!(run.limit.writes(), writes);
    assert_eq!(run.record(), None);
    // The reason the state shows is still why it is unknown.
    let state = run.state();
    assert_eq!(state.status, TuningStatus::Unknown);
    assert_eq!(state.last_incident.unwrap().kind, IncidentKind::UnknownAtStart);
    assert_eq!(run.profile(&quiet.id).state, Kept);
    // Once a later look has settled it, the next call applies the profile.
    run.engine.recover_tuning_at_start();
    assert_eq!(run.state().status, TuningStatus::None);
    assert!(run.start().contains("was applied"));
    run.stop();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn each_gpu_is_decided_on_its_own() {
    // Two GPUs of different models, each with a kept profile marked for start.
    let dir = super::tests::temp_dir("start-two-gpus");
    let (limit, other_limit) = (FakeLimit::laptop(), FakeLimit::laptop());
    let gpus = |limit: &FakeLimit, other_limit: &FakeLimit| {
        let fake = crate::testing::Fake { name: "fake", limit: Some(other_limit.clone()), ..Default::default() };
        let mut other = super::tests::gpu("g1", fake);
        other.identity.pci = other.identity.pci.map(|mut pci| {
            pci.device_id = 0x9999;
            pci
        });
        vec![super::tests_tuning::limit_gpu(limit), other]
    };
    let store = || crate::BaselineStore::Dir { dir: dir.clone(), trust: test_trust() };
    let g1 = GpuId::new("g1");
    let run = |session: u64| {
        let mut engine = super::tests_tuning::start_in(gpus(&limit, &other_limit), store());
        engine.set_boot_session_source(Arc::new(move || Some(session)));
        engine.recover_tuning_at_start();
        engine
    };
    let first = run(MONDAY);
    let mut ids = Vec::new();
    for gpu in [id(), g1.clone()] {
        let draft = ProfileDraft {
            id: None,
            name: "Quiet".into(),
            gpu: Some(gpu.clone()),
            values: limit_mc(80_000),
            automatic: gt_core::Automatic::BOTH,
        };
        let profile = first.put_profile(&draft).unwrap();
        first.apply_profile(&gpu, &profile.id, crate::ApplyLevel::Tune).unwrap();
        first.keep(&gpu).unwrap();
        first.revert(&gpu).unwrap();
        ids.push(profile.id);
    }
    drop(first);
    // The last start-up apply on g0 never ended; g1 has no record at all.
    let mut records = StartRecords::default();
    records.set(StartRecord {
        gpu: id(),
        profile: ids[0].clone(),
        boot_session: MONDAY,
        phase: StartPhase::InProgress,
        at_unix_s: 1,
        raised: false,
    });
    store::save_start_records(&dir, &test_trust(), &records).unwrap();

    let second = run(TUESDAY);
    let lines = second.start_up_apply();
    let [tripped, applied] = &lines[..] else { panic!("two lines: {lines:?}") };
    assert!(tripped.starts_with("start-up apply for g0: the boot guard tripped"), "{tripped}");
    assert!(applied.starts_with("start-up apply for g1: ") && applied.contains("was applied"), "{applied}");
    assert_eq!((limit.current(), other_limit.current()), (Some(87_000), Some(80_000)));
    let states: Vec<ProfileState> = second.profiles().iter().map(|p| p.state).collect();
    assert_eq!(states, [Suspect, Kept]);
    let records = store::load_start_records(&dir, &test_trust()).unwrap();
    assert!(records.record(&id()).is_none());
    assert_eq!(records.record(&g1).map(|r| (r.boot_session, r.phase)), Some((TUESDAY, StartPhase::InProgress)));
    assert_eq!(second.tuning_state(&g1).source, Some(TuningSource::StartUp));
    second.settle_start_up_apply(Settle::Stopped);
    second.revert(&g1).unwrap();
    drop(second);
    std::fs::remove_dir_all(&dir).unwrap();
}
