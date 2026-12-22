//! The safeguard through the engine (slice 6, part (b)): every case that
//! sets a limit above the factory maximum aside (a raised entry found at the
//! service's start, the watch that finds it changed, the boot guard, and the
//! hardware power brake or thermal slowdown), what each one does (the
//! put-back where the limit is still applied, the profile `suspect` and
//! without its mark, the incident and its detail, nothing applied at the
//! next start), and that none of it touches an apply at or below the
//! factory maximum. On the machine of `tests_ceiling_path`, whose power
//! limit lives in memory; no hardware is touched, and no registry value is
//! created, changed or deleted anywhere.

use gt_core::{
    IncidentKind, LimiterReason, LimiterReasons, Profile, ProfileState, TuningIncident,
    TuningStatus,
};

use super::tests_ceiling::id;
use super::tests_ceiling_path::{has, Machine, FRIDAY, SATURDAY};
use super::tests_override_after::THURSDAY;
use super::tests_raised_start::{draft, kept_and_marked, power_limit};
use crate::profiles::Settle;
use crate::testing::FakeWrite::{Policy, Target};
use crate::tuning::{BRAKE_SAMPLES, SET_ASIDE_PROFILE};
use crate::ApplyLevel::{Override, Tune};

/// A machine with a ceiling on trial and `Raised` kept and marked, applied
/// again by hand from the profile in THURSDAY.
fn raised_applied(tag: &str) -> (Machine, Profile) {
    let mut machine = Machine::new(tag);
    machine.ceiling_on_trial();
    let raised = kept_and_marked(&machine);
    machine.engine().apply_profile(&id(), &raised.id, Override).unwrap();
    assert_eq!(machine.limit.current(), Some(190_000));
    assert!(machine.engine().holds_raised_limit(&id()));
    (machine, raised)
}

fn incident(machine: &Machine) -> TuningIncident {
    machine.engine().tuning_state(&id()).last_incident.expect("an incident")
}

/// What the safeguard leaves behind on `raised`: the profile suspect and
/// without its mark, the incident `set_aside`, nothing applied; and at the
/// next start of Windows nothing is applied at start.
fn set_aside(machine: &mut Machine, raised: &Profile, seen: &str) {
    let after = machine.profile(&raised.id);
    assert_eq!((after.state, after.automatic.any()), (ProfileState::Suspect, false));
    let why = after.state_detail.expect("a reason");
    assert!(why.starts_with(SET_ASIDE_PROFILE) && why.contains(seen), "{why}");
    let incident = incident(machine);
    assert_eq!(incident.kind, IncidentKind::SetAside);
    for part in [
        "the power limit of 190.0 W, above its factory maximum of 175.0 W, was set aside: ",
        seen,
        &format!(
            "the profile `Raised` ({}) is suspect and is not applied at start again until it has \
             been applied and kept again by hand, as an elevated administrator",
            raised.id
        ),
    ] {
        assert!(incident.detail.contains(part), "{part:?} missing from {}", incident.detail);
    }
    assert_ne!(machine.engine().tuning_state(&id()).status, TuningStatus::Applied);
    machine.engine().settle_start_up_apply(Settle::Stopped);
    machine.service_start(SATURDAY, 200_000);
    let writes = machine.limit.writes();
    let lines = machine.engine().start_up_apply();
    assert_eq!(lines, ["start-up apply: no profile is marked to be applied at start"]);
    assert_eq!(machine.limit.writes(), writes);
}

#[test]
fn a_raised_entry_still_on_the_hardware_at_start_is_put_back_and_set_aside() {
    let (mut machine, raised) = raised_applied("aside-start-there");
    // The service dies; it starts again in the same run of Windows, with
    // the limit still at 190 W and nobody watching it.
    machine.restart_with(THURSDAY, vec![machine.whole()]);
    assert_eq!(machine.limit.current(), Some(190_000));
    let lines = machine.engine().recover_tuning_at_start();
    assert!(has(&lines, "was still applied when the service started"), "{lines:?}");
    assert!(has(&lines, "safeguard for g0: the power limit of 190.0 W"), "{lines:?}");
    assert_eq!(machine.limit.current(), Some(175_000), "put back");
    let detail = incident(&machine).detail;
    assert!(detail.contains("it was found in the tuning journal when the service started"), "{detail}");
    assert!(detail.contains("at the service's start the power limit of 190.0 W was still applied"), "{detail}");
    set_aside(&mut machine, &raised, "found in the tuning journal when the service started");
}

#[test]
fn a_raised_entry_whose_values_are_gone_at_start_is_set_aside_with_nothing_written() {
    let (mut machine, raised) = raised_applied("aside-start-gone");
    // The machine went down; in the next run of Windows the policy holds
    // what was there before.
    machine.limit.set_current(175_000);
    machine.restart_with(FRIDAY, vec![machine.whole()]);
    let writes = machine.limit.writes();
    let lines = machine.engine().recover_tuning_at_start();
    assert!(has(&lines, "is gone (the power limit reads 175.0 W)"), "{lines:?}");
    assert!(has(&lines, "safeguard for g0"), "{lines:?}");
    assert_eq!(machine.limit.writes(), writes, "nothing was written");
    let detail = incident(&machine).detail;
    assert!(detail.contains("the journal entry was closed as lost and nothing was written"), "{detail}");
    set_aside(&mut machine, &raised, "found in the tuning journal when the service started");
}

#[test]
fn a_raised_entry_that_reads_something_else_at_start_is_set_aside_as_well() {
    let (mut machine, raised) = raised_applied("aside-start-other");
    // The next run of Windows under the ceiling: the policy holds no limit
    // of its own and reads the raised maximum.
    let lines = machine.service_start(FRIDAY, 200_000);
    assert!(has(&lines, "could not be accounted for at start"), "{lines:?}");
    assert!(has(&lines, "safeguard for g0"), "{lines:?}");
    // The hold, after recovery, puts the factory maximum back.
    assert_eq!(machine.limit.current(), Some(175_000));
    set_aside(&mut machine, &raised, "found in the tuning journal when the service started");
}

#[test]
fn the_watch_sets_a_raised_entry_aside_when_the_driver_was_reset() {
    let (mut machine, raised) = raised_applied("aside-watch");
    machine.limit.drop_own_limit();
    assert_eq!(machine.limit.current(), Some(200_000));
    let (dropped, lines) = machine.engine().check_applied_logged();
    assert_eq!(dropped.len(), 1);
    let [line] = &lines[..] else { panic!("one line: {lines:?}") };
    assert!(line.starts_with("safeguard for g0: the power limit of 190.0 W, above its factory maximum of 175.0 W, was set aside: what was applied changed behind GPUTuner's back while it was watched (the power limit reads 200.0 W where 190.0 W was applied"), "{line}");
    assert!(line.contains("what was applied was put back at once, to 175.0 W"), "{line}");
    assert_eq!(machine.limit.current(), Some(175_000));
    set_aside(&mut machine, &raised, "changed behind GPUTuner's back");
}

#[test]
fn the_watch_puts_the_target_back_first_on_a_laptop_with_a_controller() {
    let mut machine = Machine::with_controller("aside-watch-target", 175_000);
    machine.ceiling_on_trial();
    let platform = machine.platform.clone().expect("a controller");
    machine.engine().apply(&id(), &power_limit(190_000), Override).unwrap();
    // A driver reset clears the policy's limit; the target stays raised.
    machine.limit.drop_own_limit();
    platform.forget_writes();
    let (_, lines) = machine.engine().check_applied_logged();
    assert!(has(&lines, "it was applied by hand, not from a profile"), "{lines:?}");
    assert_eq!(platform.order(), [Target(175_000), Policy(175_000)]);
    assert_eq!((platform.target(), machine.limit.current()), (Some(175_000), Some(175_000)));
}

#[test]
fn the_boot_guard_sets_aside_a_raised_start_up_apply_that_did_not_survive() {
    let mut machine = Machine::new("aside-survival");
    machine.ceiling_on_trial();
    let raised = kept_and_marked(&machine);
    machine.service_start(FRIDAY, 200_000);
    assert!(has(&machine.engine().start_up_apply(), "was applied"));
    // Within the two minutes another program moves the limit, before the
    // watch has looked.
    machine.limit.set_current(185_000);
    let lines = machine.engine().settle_start_up_apply(Settle::Survived);
    assert!(has(&lines, "is not recorded as survived: the power limit reads 185.0 W where 190.0 W was applied; the safeguard sets it aside"), "{lines:?}");
    assert!(has(&lines, "did not survive its two minutes"), "{lines:?}");
    assert_eq!(machine.limit.current(), Some(175_000), "put back");
    assert_eq!(machine.start_record(), None, "the record is cleared");
    set_aside(&mut machine, &raised, "did not survive its two minutes");
}

#[test]
fn the_boot_guard_sets_aside_a_raised_start_up_apply_found_unsettled_at_a_later_start() {
    let mut machine = Machine::new("aside-guard");
    machine.ceiling_on_trial();
    let raised = kept_and_marked(&machine);
    machine.service_start(FRIDAY, 200_000);
    assert!(has(&machine.engine().start_up_apply(), "was applied"));
    assert_eq!(machine.start_record(), Some((crate::profiles::StartPhase::InProgress, true)));
    // A freeze, ended with the power button: the next start of Windows.
    machine.limit.set_current(175_000);
    machine.restart_with(SATURDAY, vec![machine.whole()]);
    let writes = machine.limit.writes();
    let lines = machine.engine().start_up_apply();
    assert!(has(&lines, "safeguard for g0: a limit above the factory maximum was set aside: the boot guard found that the start-up apply which brought it at an earlier start of Windows did not end in an orderly way"), "{lines:?}");
    assert!(has(&lines, "nothing was applied at this start"), "{lines:?}");
    assert_eq!(machine.limit.writes(), writes);
    assert_eq!(machine.start_record(), None, "the record is cleared");
    let after = machine.profile(&raised.id);
    assert_eq!((after.state, after.automatic.any()), (ProfileState::Suspect, false));
    assert_eq!(incident(&machine).kind, IncidentKind::SetAside);
}

fn braking() -> LimiterReasons {
    LimiterReasons::new([LimiterReason::Power, LimiterReason::PowerBrake], 0)
}

fn slowing() -> LimiterReasons {
    LimiterReasons::new([LimiterReason::ThermalHardware], 0)
}

fn clean() -> LimiterReasons {
    LimiterReasons::new([LimiterReason::Power], 0)
}

#[test]
fn five_braking_samples_in_a_row_set_a_raised_limit_aside() {
    let (mut machine, raised) = raised_applied("aside-brake");
    let engine = machine.engine();
    let writes = machine.limit.writes();
    // Four do nothing.
    for _ in 1..BRAKE_SAMPLES {
        assert!(engine.brake_sample(&id(), Some(&braking())).is_empty());
    }
    assert_eq!(machine.limit.writes(), writes);
    assert!(engine.holds_raised_limit(&id()));
    // The fifth, a thermal slowdown this time, sets it aside.
    let lines = engine.brake_sample(&id(), Some(&slowing()));
    let [line] = &lines[..] else { panic!("one line: {lines:?}") };
    assert!(line.contains("was set aside: the GPU reported a hardware power brake or a hardware thermal slowdown in 5 samples in a row; what was applied was put back at once, to 175.0 W"), "{line}");
    assert_eq!(machine.limit.current(), Some(175_000));
    assert!(!machine.engine().holds_raised_limit(&id()));
    set_aside(&mut machine, &raised, "in 5 samples in a row");
}

#[test]
fn a_clean_or_unreadable_sample_starts_the_count_again() {
    let (machine, raised) = raised_applied("aside-brake-reset");
    let engine = machine.engine();
    for between in [Some(clean()), None] {
        for _ in 1..BRAKE_SAMPLES {
            assert!(engine.brake_sample(&id(), Some(&braking())).is_empty());
        }
        assert!(engine.brake_sample(&id(), between.as_ref()).is_empty(), "{between:?}");
    }
    for _ in 1..BRAKE_SAMPLES {
        assert!(engine.brake_sample(&id(), Some(&braking())).is_empty());
    }
    assert_eq!(machine.limit.current(), Some(190_000), "still applied");
    assert_eq!(machine.profile(&raised.id).state, ProfileState::Kept);
    assert!(!engine.brake_sample(&id(), Some(&braking())).is_empty());
}

#[test]
fn a_raised_limit_applied_by_hand_is_put_back_and_the_incident_recorded() {
    let mut machine = Machine::new("aside-by-hand");
    machine.ceiling_on_trial();
    let engine = machine.engine();
    engine.apply(&id(), &power_limit(190_000), Override).unwrap();
    let mut lines = Vec::new();
    for _ in 0..BRAKE_SAMPLES {
        lines.extend(engine.brake_sample(&id(), Some(&braking())));
    }
    assert!(has(&lines, "it was applied by hand, not from a profile"), "{lines:?}");
    assert_eq!(machine.limit.current(), Some(175_000));
    assert_eq!(engine.tuning_state(&id()).status, TuningStatus::None);
    assert_eq!(incident(&machine).kind, IncidentKind::SetAside);
}

#[test]
fn nothing_of_this_touches_an_apply_at_or_below_the_factory_maximum() {
    let mut machine = Machine::new("aside-within");
    machine.ceiling_on_trial();
    let engine = machine.engine();
    // A kept profile at 170 W, marked with `tune`, applied at start.
    let within = engine.put_profile(&draft("Within", 170_000, false)).unwrap();
    engine.apply_profile(&id(), &within.id, Tune).unwrap();
    engine.keep(&id()).unwrap();
    let within = engine.put_profile(&super::tests_raised_start::marked(&machine.profile(&within.id), true)).unwrap();
    assert!(!engine.holds_raised_limit(&id()));
    // Braking samples count nothing.
    for _ in 0..BRAKE_SAMPLES * 3 {
        assert!(engine.brake_sample(&id(), Some(&braking())).is_empty());
    }
    assert_eq!(machine.limit.current(), Some(170_000));
    // Found changed by the watch: dropped, as milestone 2 says; nothing is
    // written, and a kept profile stays kept and marked.
    machine.limit.set_current(160_000);
    let (dropped, lines) = machine.engine().check_applied_logged();
    assert_eq!((dropped.len(), lines.len()), (1, 0));
    assert_eq!(incident(&machine).kind, IncidentKind::Dropped);
    assert_eq!(machine.limit.current(), Some(160_000), "nothing was written");
    let after = machine.profile(&within.id);
    assert_eq!((after.state, after.automatic.any()), (ProfileState::Kept, true));
    // Applied at start with `tune`, and left at the start after a crash as
    // milestone 2 leaves it: lost, the profile kept and marked.
    machine.service_start(FRIDAY, 200_000);
    let lines = machine.engine().start_up_apply();
    assert!(has(&lines, "was applied: the power limit of 170.0 W; before: 175.0 W"), "{lines:?}");
    assert!(!lines.iter().any(|line| line.contains("override")), "{lines:?}");
    machine.limit.set_current(175_000);
    machine.restart_with(SATURDAY, vec![machine.whole()]);
    let lines = machine.engine().recover_tuning_at_start();
    assert!(!has(&lines, "safeguard"), "{lines:?}");
    assert_eq!(incident(&machine).kind, IncidentKind::Lost);
    let after = machine.profile(&within.id);
    assert_eq!((after.state, after.automatic.any()), (ProfileState::Kept, true));
}
