//! A limit above the factory maximum at the service's start (slice 6, part
//! (b)): the mark of a profile that holds one (who may make it, on which
//! profile, and what becomes of it when the values change), and the
//! start-up apply that brings it back while the override is in force, and
//! passes over it otherwise. On the machine of `tests_ceiling_path`: the
//! fake backend's driver key is a list held in memory and its power limit
//! lives in memory and follows the board power maximum the fake driver
//! reports (200 W under the ceiling, 175 W at factory); the data folder is a
//! fresh folder under the system temp directory. No registry value is
//! created, changed or deleted anywhere, and no hardware is touched.

use gt_core::{
    IncidentKind, OverrideStatus, Profile, ProfileDraft, ProfileState, TuningSource,
    TuningStatus, TuningValues,
};

use super::tests::test_trust;
use super::tests_ceiling::id;
use super::tests_ceiling_path::{has, Machine, FRIDAY, SATURDAY};
use super::tests_override::WHO;
use super::tests_profiles::change_of;
use crate::profiles::Settle;
use crate::ceiling::journal;
use crate::profiles::store::{load_start_records, load_stored, save_stored, StartPhase};
use crate::profiles::ProfileError;
use crate::testing::FakeWrite::{Policy, Target};
use crate::ApplyLevel::{Override, Tune};

pub(super) fn power_limit(mw: u32) -> TuningValues {
    TuningValues { power_limit_mw: Some(mw), ..TuningValues::default() }
}

pub(super) fn draft(name: &str, mw: u32, apply_at_start: bool) -> ProfileDraft {
    ProfileDraft { id: None, name: name.into(), gpu: Some(id()), values: power_limit(mw), automatic: apply_at_start.into() }
}

/// The draft that changes nothing about `profile` but its mark.
pub(super) fn marked(profile: &Profile, apply_at_start: bool) -> ProfileDraft {
    ProfileDraft { automatic: apply_at_start.into(), ..change_of(profile) }
}

/// The profile `Raised` (190 W on the factory 175 W), stored, applied with
/// `override`, kept, passed, marked with `override`, and its values put back: what
/// a user leaves who wants it in force after every start.
pub(super) fn kept_and_marked(machine: &Machine) -> Profile {
    let engine = machine.engine();
    let raised = engine.put_profile_as(&draft("Raised", 190_000, false), Override).unwrap();
    engine.apply_profile(&id(), &raised.id, Override).unwrap();
    let (kept, _) = engine.keep(&id()).unwrap();
    assert_eq!(kept.state, ProfileState::Kept);
    engine.pass_stability_test(&id());
    let raised = engine.put_profile_as(&marked(&kept, true), Override).unwrap();
    assert_eq!((raised.state, raised.automatic.any()), (ProfileState::Kept, true));
    engine.revert(&id()).unwrap();
    raised
}

impl Machine {
    /// A start of the service in a new run of Windows `marker`, as the
    /// service makes it: the driver reports the board power maximum at
    /// `max_mw` and the power limit holds none of its own; then tuning
    /// recovery, the override's decisions and the hold, in that order.
    /// Returns their lines.
    pub(super) fn service_start(&mut self, marker: u64, max_mw: u32) -> Vec<String> {
        self.ceiling.set_power(Some(super::tests_override_after::driver_with_max(max_mw)));
        self.limit.drop_own_limit();
        self.restart_with(marker, vec![self.whole()]);
        let mut lines = self.engine().recover_tuning_at_start();
        lines.extend(self.engine().override_at_start(false));
        lines.extend(self.engine().hold_ceilings());
        lines
    }

    pub(super) fn profile(&self, id: &str) -> Profile {
        let profiles = self.engine().profiles();
        profiles.into_iter().find(|profile| profile.id == id).expect("stored")
    }

    /// The record of the start-up apply on `g0`: its phase, and whether it
    /// was of a raised limit.
    pub(super) fn start_record(&self) -> Option<(StartPhase, bool)> {
        let records = load_start_records(&self.dir, &test_trust()).unwrap();
        records.record(&id()).map(|record| (record.phase, record.raised))
    }
}

#[test]
fn a_raised_profile_is_marked_only_by_override_and_only_once_kept_and_passed() {
    let mut machine = Machine::new("raised-mark");
    machine.ceiling_on_trial();
    let engine = machine.engine();
    let raised = engine.put_profile_as(&draft("Raised", 190_000, false), Override).unwrap();
    // A `tune` client: access denied, and nothing changes.
    let error = engine.put_profile_as(&marked(&raised, true), Tune).unwrap_err();
    let ProfileError::NeedsOverride(text) = &error else { panic!("{error:?}") };
    assert_eq!(error.wire_code(), "access_denied");
    assert_eq!(
        text,
        "nothing was stored: this profile holds the power limit of 190.0 W, above its factory \
         maximum of 175.0 W, and marking a limit above the factory maximum to be applied automatically \
         needs an elevated administrator (the `override` access level, held by a \
         terminal opened with \"Run as administrator\")"
    );
    // An `override` client, on a profile that is not kept: refused, with
    // the sentence that says it has to be applied and kept first.
    let error = engine.put_profile_as(&marked(&raised, true), Override).unwrap_err();
    let ProfileError::Invalid(text) = &error else { panic!("{error:?}") };
    assert_eq!(
        text,
        "nothing was stored: this profile holds the power limit of 190.0 W, above its factory \
         maximum of 175.0 W, and a profile with a limit above the factory maximum is marked to be \
         applied automatically only once it has been applied and kept; it is untested. \
         Apply it as an elevated administrator, keep it, and mark it then"
    );
    // A new profile neither.
    let error = engine.put_profile_as(&draft("New", 190_000, true), Override).unwrap_err();
    assert!(matches!(error, ProfileError::Invalid(_)), "{error:?}");
    // On trial is not kept either.
    engine.apply_profile(&id(), &raised.id, Override).unwrap();
    let on_trial = machine.profile(&raised.id);
    assert_eq!(on_trial.state, ProfileState::OnTrial);
    let error = engine.put_profile_as(&marked(&on_trial, true), Override).unwrap_err();
    assert!(error.to_string().contains("it is on_trial"), "{error}");
    assert!(engine.profiles().iter().all(|profile| !profile.automatic.any()));
    // Kept, by `override`: allowed, and the mark records the level.
    let (kept, _) = engine.keep(&id()).unwrap();
    let error = engine.put_profile_as(&marked(&kept, true), Tune).unwrap_err();
    assert!(matches!(error, ProfileError::NeedsOverride(_)), "kept is not enough for tune");
    // Kept, and never tested: refused with the sentence that says so.
    let error = engine.put_profile_as(&marked(&kept, true), Override).unwrap_err();
    assert!(error.to_string().contains("only once it has passed the stability test"), "{error}");
    let passed = engine.pass_stability_test(&id());
    assert_eq!(passed.figures.ending.unwrap().raised_power_limit_mw, Some(190_000));
    let marked_now = engine.put_profile_as(&marked(&kept, true), Override).unwrap();
    assert_eq!((marked_now.state, marked_now.automatic.any()), (ProfileState::Kept, true));
    let stored = load_stored(&machine.dir, &test_trust()).unwrap();
    assert_eq!(stored.override_marks, [raised.id.clone()]);
    // A new name keeps the mark and its level, whoever renames it.
    let renamed = ProfileDraft { name: "Raised high".into(), ..marked(&marked_now, true) };
    let renamed = engine.put_profile_as(&renamed, Tune).unwrap();
    assert!(renamed.automatic.any());
    assert_eq!(load_stored(&machine.dir, &test_trust()).unwrap().override_marks, [raised.id.clone()]);
    // Changed values lose the state and the mark, whatever the draft says.
    let changed = ProfileDraft { values: power_limit(185_000), ..marked(&renamed, true) };
    let changed = engine.put_profile_as(&changed, Override).unwrap();
    assert_eq!((changed.state, changed.automatic.any()), (ProfileState::Untested, false));
    assert!(load_stored(&machine.dir, &test_trust()).unwrap().override_marks.is_empty());
    // Taking the mark off takes the level with it.
    engine.revert(&id()).unwrap();
}

#[test]
fn values_at_or_below_the_factory_maximum_are_marked_as_before() {
    let mut machine = Machine::new("raised-mark-within");
    machine.ceiling_on_trial();
    let engine = machine.engine();
    // Untested, with `tune`, as milestone 2 allows: the mark is the `tune`
    // level's, and changed values keep the mark the draft asks for.
    let within = engine.put_profile(&draft("Within", 170_000, true)).unwrap();
    assert!(within.automatic.any());
    let changed = ProfileDraft { values: power_limit(165_000), ..marked(&within, true) };
    let changed = engine.put_profile(&changed).unwrap();
    assert_eq!((changed.state, changed.automatic.any()), (ProfileState::Untested, true));
    assert!(load_stored(&machine.dir, &test_trust()).unwrap().override_marks.is_empty());
}

#[test]
fn a_kept_marked_raised_profile_is_applied_at_start_with_the_override_in_force() {
    let mut machine = Machine::new("raised-start");
    machine.ceiling_on_trial();
    let raised = kept_and_marked(&machine);
    // The next start of Windows: the override is still on trial, and the
    // hold has put the factory maximum there before the apply.
    let lines = machine.service_start(FRIDAY, 200_000);
    assert_eq!(machine.state().status, OverrideStatus::OnTrial, "{lines:?}");
    assert_eq!(machine.limit.current(), Some(175_000), "held: {lines:?}");
    let lines = machine.engine().start_up_apply();
    assert_eq!(
        lines,
        [format!(
            "start-up apply for g0: the profile `Raised` ({}) was applied: the power limit of \
             190.0 W; before: 175.0 W; above the factory maximum, with the `override` level its \
             mark was made with: the power limit of 190.0 W, above its factory maximum of 175.0 W",
            raised.id
        )]
    );
    assert_eq!(machine.limit.current(), Some(190_000));
    let state = machine.engine().tuning_state(&id());
    assert_eq!((state.status, state.source), (TuningStatus::Applied, Some(TuningSource::StartUp)));
    assert_eq!(state.before.and_then(|before| before.power_limit_mw), Some(175_000));
    assert!(machine.engine().holds_raised_limit(&id()));
    assert_eq!(machine.start_record(), Some((StartPhase::InProgress, true)));
    // The hold does not interfere while it is applied.
    let writes = machine.limit.writes();
    assert!(machine.hold().is_empty());
    assert_eq!(machine.limit.writes(), writes);
    // Two minutes later, still in place: survived.
    let settled = machine.engine().settle_start_up_apply(Settle::Survived);
    assert!(has(&settled, "is recorded as survived"), "{settled:?}");
    assert_eq!(machine.start_record(), Some((StartPhase::Survived, true)));
    assert_eq!(machine.profile(&raised.id).state, ProfileState::Kept);
    // An orderly stop puts it back; the next start applies it again.
    machine.engine().revert(&id()).unwrap();
    machine.service_start(SATURDAY, 200_000);
    let lines = machine.engine().start_up_apply();
    assert!(has(&lines, "was applied: the power limit of 190.0 W"), "{lines:?}");
}

#[test]
fn on_a_laptop_with_a_platform_controller_the_target_is_written_first() {
    let mut machine = Machine::with_controller("raised-start-target", 175_000);
    machine.ceiling_on_trial();
    let platform = machine.platform.clone().expect("a controller");
    kept_and_marked(&machine);
    machine.service_start(FRIDAY, 200_000);
    platform.forget_writes();
    let lines = machine.engine().start_up_apply();
    assert!(has(&lines, "was applied: the power limit of 190.0 W"), "{lines:?}");
    assert_eq!(platform.order(), [Target(190_000), Policy(190_000)]);
    assert_eq!(machine.engine().platform_target_before(&id()), Some(175_000));
}

/// A machine with `Raised` kept and marked, started anew in FRIDAY after
/// `before` changed what the override is; returns the start-up apply's
/// lines, after checking that nothing was written and nothing recorded.
fn passed_over(tag: &str, before: impl FnOnce(&mut Machine)) -> (Vec<String>, Profile, Machine) {
    let mut machine = Machine::new(tag);
    machine.ceiling_on_trial();
    let raised = kept_and_marked(&machine);
    before(&mut machine);
    let writes = machine.limit.writes();
    let lines = machine.engine().start_up_apply();
    assert_eq!(machine.limit.writes(), writes, "nothing was written");
    assert_eq!(machine.engine().tuning_state(&id()).status, TuningStatus::None);
    assert_eq!(machine.start_record(), None, "no record of a start-up apply");
    // The profile and its mark stay as they are.
    let after = machine.profile(&raised.id);
    assert_eq!((after.state, after.automatic.any()), (ProfileState::Kept, true));
    (lines, raised, machine)
}

fn pass_over_line(raised: &Profile, status: &str) -> String {
    format!(
        "start-up apply for g0: the profile `Raised` ({}) is not applied: it holds the power limit \
         of 190.0 W, above its factory maximum of 175.0 W, and a limit above the factory maximum \
         is applied at start only while a power ceiling of GPUTuner's is on trial or kept on this \
         GPU: the override on this GPU is `{status}`. The profile and its mark stay as they are, \
         and a later start applies it once the ceiling is in force",
        raised.id
    )
}

#[test]
fn a_mark_from_before_the_rule_waits_for_the_stability_test() {
    let (lines, _raised, _machine) = passed_over("raised-start-untested", |machine| {
        // As a version up to 2026-12-21 left it: marked, and never tested.
        let mut stored = load_stored(&machine.dir, &test_trust()).unwrap();
        for profile in &mut stored.profiles {
            profile.tests = Default::default();
        }
        save_stored(&machine.dir, &test_trust(), &stored.profiles, &stored.override_marks).unwrap();
        machine.service_start(FRIDAY, 200_000);
    });
    assert!(has(&lines, "only once it has passed the stability test"), "{lines:?}");
}

#[test]
fn it_is_passed_over_while_the_override_is_only_written() {
    let (lines, raised, _machine) = passed_over("raised-start-written", |machine| {
        // The journal as it stands before the check of a new run: written.
        let mut written = machine.journal();
        written.check = None;
        journal::save(&machine.dir, &test_trust(), &written).unwrap();
        machine.restart_with(FRIDAY, vec![machine.whole()]);
        assert_eq!(machine.state().status, OverrideStatus::Written);
    });
    assert_eq!(lines, [pass_over_line(&raised, "written")]);
}

#[test]
fn it_is_passed_over_once_the_override_is_removed() {
    let (lines, raised, mut machine) = passed_over("raised-start-removed", |machine| {
        machine.engine().remove_override(&id(), WHO).unwrap();
        assert_eq!(machine.state().status, OverrideStatus::RemovalPending);
    });
    assert_eq!(lines, [pass_over_line(&raised, "removal_pending")]);
    // And at the next start of Windows, with the override gone.
    machine.service_start(FRIDAY, 175_000);
    let lines = machine.engine().start_up_apply();
    assert_eq!(lines, [pass_over_line(&raised, "none")]);
}

#[test]
fn it_is_passed_over_when_the_override_is_closed() {
    let (lines, raised, _machine) = passed_over("raised-start-closed", |machine| {
        // Somebody else took the values out of the key: the decision at
        // start closes the journal, before the start-up apply.
        machine.ceiling.set_key_values(Vec::new());
        machine.service_start(FRIDAY, 175_000);
        assert_eq!(machine.state().status, OverrideStatus::None);
        assert_eq!(machine.closed_how(), Some(journal::Closing::RemovedExternally));
    });
    assert_eq!(lines, [pass_over_line(&raised, "none")]);
}

#[test]
fn the_override_decisions_come_first_then_the_boot_guard_then_the_apply() {
    // The decisions at start: a driver key that no longer holds the values
    // has the override closed first, so the start-up apply that follows
    // passes over the profile (the test above). The boot guard before the
    // apply: a raised start-up apply that never ended trips it, and nothing
    // is applied, although the override is still on trial.
    let mut machine = Machine::new("raised-start-order");
    machine.ceiling_on_trial();
    let raised = kept_and_marked(&machine);
    machine.service_start(FRIDAY, 200_000);
    assert!(has(&machine.engine().start_up_apply(), "was applied"));
    // The machine goes down within the two minutes.
    let lines = machine.service_start(SATURDAY, 200_000);
    assert!(has(&lines, "safeguard for g0"), "recovery sets the entry aside: {lines:?}");
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
    let writes = machine.limit.writes();
    let lines = machine.engine().start_up_apply();
    // Set aside once, by recovery (`tests_raised_start_aside`).
    assert!(has(&lines, "the boot guard tripped on the record of"), "{lines:?}");
    assert!(has(&lines, "was set aside already at this start"), "{lines:?}");
    assert_eq!(machine.limit.writes(), writes, "nothing was applied");
    let after = machine.profile(&raised.id);
    assert_eq!((after.state, after.automatic.any()), (ProfileState::Suspect, false));
    assert_eq!(machine.start_record(), None, "the record is cleared");
    let incident = machine.engine().tuning_state(&id()).last_incident.expect("an incident");
    assert_eq!(incident.kind, IncidentKind::SetAside);
}
