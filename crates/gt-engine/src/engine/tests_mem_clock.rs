//! The memory clock offset through the engine's one apply path, on fake
//! controls that live in memory: shown, checked, journaled first, written
//! last, read back, put back, watched and recovered at start like every
//! other control, with nothing special-cased. No hardware is touched.

use std::sync::{Arc, Mutex};

use gt_core::{
    ControlId, IncidentKind, ProfileDraft, ProfileState, TuningSource, TuningStatus, TuningValues,
};

use super::tests::test_trust;
use super::tests_power::{power_rig_over, PowerRig, BUDGET, LIMIT};
use super::tests_tuning::id;
use super::*;
use crate::profiles::ProfileError;
use crate::testing::FakeControls;
use crate::tuning::store::{self, Journal, Phase};
use crate::tuning::{TuningError, DROPPED_ON_TRIAL, UNVERIFIED_NOTE};

const MEM: ControlId = ControlId::MemClockOffset;

/// A set of values that names the memory clock offset alone, in kHz.
fn mem(khz: i32) -> TuningValues {
    TuningValues { mem_clock_offset_khz: Some(khz), ..TuningValues::default() }
}

/// The power limit, the platform power budget and the memory clock offset.
fn all_three(limit: u32, budget: u32, khz: i32) -> TuningValues {
    TuningValues {
        power_limit_mw: Some(limit),
        platform_envelope_mw: Some(budget),
        mem_clock_offset_khz: Some(khz),
        ..TuningValues::default()
    }
}

/// A rig over the development laptop's controls with a memory clock offset
/// of -2000 to +6000 MHz at 0.
fn mem_rig(name: &str) -> PowerRig {
    power_rig_over(name, FakeControls::laptop_with_mem_clock())
}

impl PowerRig {
    /// What the memory clock offset holds.
    fn offset(&self) -> Option<i64> {
        self.controls.mem_clock().current()
    }
}

/// A service run that set the offset to +150 MHz and then ended without
/// putting it back; the rig that comes back is the next run, before
/// recovery.
fn mem_after_a_crash(name: &str) -> PowerRig {
    let first = mem_rig(name);
    first.apply(mem(150_000)).unwrap();
    let next = first.restarted();
    next.written();
    next
}

#[test]
fn it_is_shown_last_in_signed_khz_with_the_library_range_and_starts_unverified() {
    let rig = mem_rig("mem-shown");
    let controls = rig.engine.controls(&id()).unwrap();
    let ids: Vec<ControlId> = controls.iter().map(|info| info.id).collect();
    assert_eq!(ids, [ControlId::GpuTempLimit, LIMIT, BUDGET, MEM], "in the order they are written in");
    let info = rig.control(MEM);
    assert_eq!(info.state, CapabilityState::Unverified);
    assert_eq!(info.note.as_deref(), Some(UNVERIFIED_NOTE));
    assert_eq!((info.min, info.max, info.step), (Some(-2_000_000), Some(6_000_000), Some(1_000)));
    assert_eq!((info.current, info.applied), (Some(0), None));
    assert!(!info.reduce_only && info.ceiling.is_none());
    rig.finish();
}

#[test]
fn it_is_journaled_before_its_write_written_last_read_back_and_confirmed() {
    let rig = mem_rig("mem-apply");
    let seen: Arc<Mutex<Vec<Journal>>> = Arc::default();
    let (dir, record) = (rig.dir.clone(), Arc::clone(&seen));
    rig.controls.mem_clock().on_write(move |_| {
        record.lock().unwrap().push(store::load_journal(&dir, &test_trust()).unwrap());
    });
    let applied = rig.apply(all_three(100_000, 200_000, -200_000)).unwrap();

    let seen = seen.lock().unwrap().clone();
    let [at_write] = &seen[..] else { panic!("one write of the offset: {seen:?}") };
    let entry = at_write.entry(&id()).expect("the entry was on disk when the write was called");
    assert_eq!(entry.phase, Phase::Pending);
    assert_eq!(entry.applied, all_three(100_000, 200_000, -200_000));
    assert_eq!(entry.before, all_three(175_000, 305_000, 0));
    // After the limits and the platform power budget, once each.
    assert_eq!(rig.written(), [(LIMIT, 100_000), (BUDGET, 200_000), (MEM, -200_000)]);
    assert_eq!(rig.offset(), Some(-200_000));
    assert_eq!(applied.first_confirmed, [LIMIT, BUDGET, MEM]);
    assert_eq!(applied.state.status, TuningStatus::Applied);
    let journal = rig.journal();
    let entry = journal.entry(&id()).expect("an entry");
    assert_eq!((entry.phase, entry.applied), (Phase::Applied, all_three(100_000, 200_000, -200_000)));
    // Confirmed for this GPU model and driver: available from now on.
    assert!(rig.confirmed().writes.iter().any(|write| write.control == MEM));
    assert_eq!(rig.control(MEM).state, CapabilityState::Available);
    assert_eq!(rig.control(MEM).applied, Some(-200_000));
    // Put back in the same order.
    assert_eq!(rig.engine.revert(&id()).unwrap().restored, all_three(175_000, 305_000, 0));
    assert_eq!(rig.written(), [(LIMIT, 175_000), (BUDGET, 305_000), (MEM, 0)]);
    assert_eq!(rig.offset(), Some(0));
    rig.finish();
}

#[test]
fn an_offset_off_the_mhz_grid_or_outside_the_range_is_refused_and_nothing_is_written() {
    let rig = mem_rig("mem-refused-values");
    let refused = |values: TuningValues, text: &str| {
        let error = rig.apply(values).unwrap_err();
        assert!(matches!(error, TuningError::OutOfRange(_)), "{error:?}");
        assert_eq!(error.to_string(), text);
    };
    refused(
        mem(150_500),
        "+150.5 MHz is not a whole multiple of 1 MHz, the step of the memory clock offset",
    );
    refused(
        mem(6_001_000),
        "+6001 MHz is outside the -2000 MHz to +6000 MHz this GPU allows for the memory clock offset",
    );
    refused(
        mem(-2_001_000),
        "-2001 MHz is outside the -2000 MHz to +6000 MHz this GPU allows for the memory clock offset",
    );
    assert!(rig.controls.writes().is_empty());
    assert_eq!(rig.state().status, TuningStatus::None);
    // The ends themselves, and 0, are accepted.
    rig.apply(mem(6_000_000)).unwrap();
    rig.apply(mem(-2_000_000)).unwrap();
    rig.engine.revert(&id()).unwrap();
    rig.finish();
}

#[test]
fn a_failed_offset_write_puts_the_earlier_controls_back() {
    let rig = mem_rig("mem-refused-write");
    let refused = GpuError::vendor_call("NVML", 3);
    rig.controls.mem_clock().fail_next_writes(1, refused.clone());
    let error = rig.apply(all_three(100_000, 200_000, 150_000)).unwrap_err();
    assert!(matches!(&error, TuningError::Backend(e) if *e == refused), "{error:?}");
    // The offset never moved, so only the two before it are written back.
    assert_eq!(
        rig.written(),
        [(LIMIT, 100_000), (BUDGET, 200_000), (MEM, 150_000), (LIMIT, 175_000), (BUDGET, 305_000)]
    );
    assert_eq!((rig.held(), rig.offset()), ((Some(175_000), Some(305_000)), Some(0)));
    let state = rig.state();
    assert_eq!(state.status, TuningStatus::None);
    let incident = state.last_incident.expect("the failure is recorded");
    assert_eq!(incident.kind, IncidentKind::ApplyFailed);
    assert!(
        incident.detail.starts_with("the memory clock offset could not be set to +150 MHz: ")
            && incident.detail.ends_with("; what was there before was put back and nothing stays applied"),
        "{}",
        incident.detail
    );
    assert!(rig.journal().entries.is_empty());
    // The offset is read-only for the rest of this run.
    assert_eq!(rig.control(MEM).state, CapabilityState::ReadOnly);
    rig.finish();
}

#[test]
fn an_offset_that_reads_back_otherwise_is_put_back() {
    let rig = mem_rig("mem-mismatch");
    rig.controls.mem_clock().next_write_lands_on(100_000);
    let error = rig.apply(mem(150_000)).unwrap_err();
    assert!(matches!(error, TuningError::ReadbackMismatch(_)), "{error:?}");
    assert_eq!(
        error.to_string(),
        "the memory clock offset was written as +150 MHz but reads back as +100 MHz; it was put \
         back and nothing stays applied"
    );
    assert_eq!(rig.written(), [(MEM, 150_000), (MEM, 0)]);
    assert_eq!(rig.offset(), Some(0));
    assert_eq!(rig.state().status, TuningStatus::None);
    rig.finish();
}

#[test]
fn a_profile_holds_it_on_trial_kept_and_dropped_and_is_never_applied_at_start() {
    let rig = mem_rig("mem-profile");
    let fast = rig.save("Fast", mem(150_000));
    assert_eq!(fast.values, mem(150_000));
    assert_eq!((fast.state, fast.can_apply_at_start), (ProfileState::Untested, false));
    // Checked the way an apply checks it.
    let draft = |values: TuningValues, apply_at_start: bool| ProfileDraft {
        id: None,
        name: "Other".into(),
        gpu: Some(id()),
        values,
        apply_at_start,
    };
    let error = rig.engine.put_profile(&draft(mem(150_500), false)).unwrap_err();
    assert!(matches!(error, ProfileError::OutOfRange(_)), "{error:?}");
    // On trial.
    let applied = rig.engine.apply_profile(&id(), &fast.id, crate::ApplyLevel::Tune).unwrap();
    assert_eq!(applied.state.source, Some(TuningSource::Profile));
    assert_eq!(rig.written(), [(MEM, 150_000)]);
    assert_eq!(rig.profile_state(&fast.id), (ProfileState::OnTrial, None));
    // Dropped while on trial: the profile fails, nothing is written.
    rig.controls.mem_clock().set_current(0);
    let dropped = rig.engine.check_applied();
    assert_eq!(dropped[0].last_incident.as_ref().unwrap().kind, IncidentKind::Dropped);
    assert_eq!(rig.profile_state(&fast.id), (ProfileState::Failed, Some(DROPPED_ON_TRIAL.to_owned())));
    assert!(rig.written().is_empty());
    // Applied again, kept; a later drop leaves it kept.
    rig.engine.apply_profile(&id(), &fast.id, crate::ApplyLevel::Tune).unwrap();
    let (kept, _) = rig.engine.keep(&id()).unwrap();
    assert_eq!(kept.state, ProfileState::Kept);
    // Even kept, it may not be marked to apply at start.
    let marked = ProfileDraft {
        id: Some(kept.id.clone()),
        name: kept.name.clone(),
        gpu: None,
        values: kept.values.clone(),
        apply_at_start: true,
    };
    let error = rig.engine.put_profile(&marked).unwrap_err();
    assert!(matches!(error, ProfileError::Invalid(_)), "{error:?}");
    // The sentence every profile not safe at start is refused with.
    assert_eq!(
        error.to_string(),
        "this profile cannot be applied when the service starts: only values that cannot make \
         the GPU unstable, such as a lower temperature limit, are applied at start"
    );
    rig.controls.mem_clock().set_current(0);
    rig.written();
    assert_eq!(rig.engine.check_applied().len(), 1);
    assert_eq!(rig.profile_state(&fast.id), (ProfileState::Kept, None));
    assert_eq!(rig.state().status, TuningStatus::None);
    assert!(rig.written().is_empty(), "nothing is applied again by itself");
    rig.finish();
}

#[test]
fn an_offset_still_applied_at_start_is_put_back() {
    let rig = mem_after_a_crash("mem-recover-still-there");
    assert_eq!(rig.offset(), Some(150_000));
    rig.recover();
    let detail = rig.closed_with(IncidentKind::RevertedAtStart);
    assert_eq!(
        detail,
        "the memory clock offset of +150 MHz was still applied when the service started, with \
         nobody watching it; it was put back to 0 MHz"
    );
    assert_eq!(rig.written(), [(MEM, 0)]);
    assert_eq!(rig.offset(), Some(0));
    rig.finish();
}

#[test]
fn an_offset_gone_at_start_closes_the_entry_and_nothing_is_written() {
    let rig = mem_after_a_crash("mem-recover-lost");
    // Windows restarted: the offset is back at 0.
    rig.controls.mem_clock().set_current(0);
    rig.recover();
    assert_eq!(
        rig.closed_with(IncidentKind::Lost),
        "the memory clock offset of +150 MHz, applied earlier, is gone (the memory clock offset \
         reads 0 MHz): Windows or the driver restarted; the journal entry was closed as lost and \
         nothing was written"
    );
    assert!(rig.written().is_empty());
    rig.finish();
}

#[test]
fn another_offset_at_start_is_left_alone() {
    let rig = mem_after_a_crash("mem-recover-other");
    rig.controls.mem_clock().set_current(500_000);
    rig.recover();
    assert_eq!(
        rig.closed_with(IncidentKind::UnresolvedAtStart),
        "the memory clock offset of +150 MHz, applied earlier, could not be accounted for at \
         start: the memory clock offset reads +500 MHz, which is neither what was applied \
         (+150 MHz) nor what was there before (0 MHz); nothing was written and the journal entry \
         was closed"
    );
    assert!(rig.written().is_empty());
    assert_eq!(rig.offset(), Some(500_000));
    rig.finish();
}

#[test]
fn a_gpu_without_the_offset_or_without_a_way_to_set_it_refuses_it_with_the_reason() {
    let sentence = "this graphics driver does not offer the call that reads the memory clock offset";
    let controls = FakeControls::laptop().without(MEM, GpuError::not_supported(sentence));
    let rig = power_rig_over("mem-unavailable", controls);
    assert_eq!(rig.control(MEM).state, CapabilityState::unavailable(sentence));
    let error = rig.apply(mem(150_000)).unwrap_err();
    assert!(matches!(error, TuningError::NotAvailable(_)), "{error:?}");
    assert!(error.to_string().ends_with(sentence), "{error}");
    assert!(rig.controls.writes().is_empty());
    rig.finish();

    let rig = mem_rig("mem-read-only");
    rig.controls.mem_clock().set_writable(false);
    assert_eq!(rig.control(MEM).state, CapabilityState::ReadOnly);
    let error = rig.apply(mem(150_000)).unwrap_err();
    assert!(error.to_string().ends_with("this graphics driver offers no way to set it"), "{error}");
    assert!(rig.controls.writes().is_empty());
    rig.finish();

    // A machine whose fake has no offset at all has no such control.
    let rig = power_rig_over("mem-absent", FakeControls::laptop());
    let ids: Vec<ControlId> = rig.engine.controls(&id()).unwrap().iter().map(|i| i.id).collect();
    assert!(!ids.contains(&MEM));
    rig.finish();
}

/// Seen on the development laptop on 2026-12-08: a write of 0 MHz over
/// 0 MHz counted as the control's first confirmed write. A value that was
/// already there reads back whether or not the driver takes values.
#[test]
fn a_write_of_the_value_already_there_confirms_nothing() {
    let rig = mem_rig("mem-same-value");
    let same = rig.apply(mem(0)).unwrap();

    // It is written, read back and applied like any other.
    assert_eq!(rig.written(), [(MEM, 0)]);
    assert_eq!(same.state.status, TuningStatus::Applied);
    assert_eq!(rig.control(MEM).applied, Some(0));
    // And it shows nothing: the control is as unverified as before.
    assert!(same.first_confirmed.is_empty());
    assert!(rig.confirmed().writes.is_empty());
    let info = rig.control(MEM);
    assert_eq!(info.state, CapabilityState::Unverified);
    assert_eq!(info.note.as_deref(), Some(UNVERIFIED_NOTE));

    // The first write that changes the value is the control's test.
    let changed = rig.apply(mem(100_000)).unwrap();
    assert_eq!(changed.first_confirmed, [MEM]);
    assert_eq!(rig.control(MEM).state, CapabilityState::Available);
    rig.finish();
}

/// Of several controls written together, only those whose value changes
/// are confirmed.
#[test]
fn only_the_controls_whose_value_changes_are_confirmed() {
    let rig = mem_rig("mem-some-change");
    // The power limit moves; the budget and the offset are written as they are.
    let applied = rig.apply(all_three(100_000, 305_000, 0)).unwrap();
    assert_eq!(applied.first_confirmed, [LIMIT]);
    assert_eq!(rig.control(LIMIT).state, CapabilityState::Available);
    assert_eq!(rig.control(BUDGET).state, CapabilityState::Unverified);
    assert_eq!(rig.control(MEM).state, CapabilityState::Unverified);
    rig.finish();
}
