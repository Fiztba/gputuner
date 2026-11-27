//! A reload of the driver after `remove_foreign_override` (brief P36-O,
//! item 2): the removal's entry in the override journal, the reload it
//! makes acceptable and the check after it against the firmware image, the
//! refusal beside an override of this app's, and a start of the service
//! with the entry in every state. On the fake backend of [`Machine`] and a
//! display class key held in memory over its driver key; no registry value
//! is created, changed or deleted anywhere, and no adapter is restarted.

use std::sync::Arc;
use std::time::Duration;

use gt_core::{MapError, OverrideStatus, PowerReading};

use crate::ceiling::journal::{self, Closing, ReloadPurpose};
use crate::ceiling::OverrideError;
use crate::engine::tests::test_trust;
use crate::engine::tests_ceiling::{id, image};
use crate::engine::tests_ceiling_path::{has, Machine};
use crate::engine::tests_override::{MONDAY, TUESDAY, WHO};
use crate::engine::tests_override_after::driver_with_max;
use crate::testing::{fake_key_value, fake_policies, CeilingRegistry};
use crate::EngineEvent;

/// The old tool's override: the board power maximum at 210 W.
fn old_tools() -> gt_core::OverrideValue {
    fake_key_value("romOverride00", 0x100A, 210_000)
}

impl Machine {
    /// The display class key in memory over the fake's driver key.
    fn class_key_p36(&mut self) -> Arc<CeilingRegistry> {
        let registry = Arc::new(CeilingRegistry::new(self.ceiling.clone(), 0x10de, 0x2860, Some(MONDAY)));
        self.engine_mut().use_class_key(registry.clone());
        registry
    }

    /// The display adapter is restarted and the driver loads again with
    /// `reading`; the engine of the discovery that the arrival brings takes
    /// the place of the closed one and makes its decisions.
    pub(crate) fn reloaded_p36(&mut self, reading: PowerReading) -> Vec<String> {
        self.engine().close_hardware(Duration::from_secs(3));
        self.ceiling.set_power(Some(reading));
        self.limit.drop_own_limit();
        let old = self.replace_beside(vec![self.whole()]);
        let mut lines = self.engine().hold_ceilings();
        lines.extend(self.engine().override_at_start(false));
        drop(old);
        lines
    }
}

/// A machine with the old tool's value in the key, loaded by the driver
/// (210 W), and the class key given.
fn old_tool_loaded(tag: &str) -> Machine {
    let mut machine = Machine::new(tag);
    machine.ceiling.set_key_values(vec![old_tools()]);
    machine.ceiling.set_power(Some(driver_with_max(210_000)));
    machine.class_key_p36();
    machine
}

#[test]
fn a_foreign_removal_offers_a_reload_whose_check_finds_the_factory_values() {
    let machine = old_tool_loaded("foreign-reload");
    let mut machine = machine;
    // Samples would push the few events looked at out of the queue.
    assert!(machine.engine().shutdown_within(Duration::from_secs(10)), "the sampler stopped");
    let events = machine.engine().subscribe_events();
    let done = machine.engine().remove_foreign_override_by(&id(), WHO).unwrap();
    assert_eq!(done.removed.len(), 1);
    assert!(done.load_needed);
    assert!(has(&done.lines, "the override journal records the removal, so the override is removal pending and a reload of the graphics driver lets go of them"), "{:?}", done.lines);
    assert!(machine.ceiling.key_now().is_empty());
    assert_eq!(done.state.status, OverrideStatus::RemovalPending);
    let foreign = done.state.foreign_removed.clone().expect("the state says so");
    assert_eq!((foreign.names, foreign.load_needed, foreign.after_load), (vec!["romOverride00".to_owned()], true, None));
    assert_eq!(done.state.check, None, "not a check of GPUTuner's values");
    let told: Vec<OverrideStatus> = events.try_iter().filter_map(|e| match e {
        EngineEvent::Override { state } => Some(state.status),
        _ => None,
    }).collect();
    assert_eq!(told.last(), Some(&OverrideStatus::RemovalPending), "{told:?}");
    // The entry: nothing written, the value deleted, after a possible load.
    let entry = machine.journal();
    assert!(entry.is_foreign_removal() && entry.written.is_empty());
    assert_eq!(entry.key_before, [old_tools()]);
    assert_eq!(entry.who, WHO);
    assert_eq!(entry.deleted_after_load.and_then(|d| d.in_session), Some(MONDAY));
    // Nothing of GPUTuner's is held: the raise is not this app's.
    machine.limit.drop_own_limit();
    assert!(machine.hold().is_empty());
    // A new override waits for the load, as after GPUTuner's own removal.
    machine.switch(true);
    assert_eq!(machine.apply(&gt_core::OverrideRequest::proof()).unwrap_err(), OverrideError::RestartNeeded);
    // The reload is accepted: to let go of them.
    let (begun, lines) = machine.begin();
    let begun = begun.unwrap_or_else(|error| panic!("refused: {error:?} {lines:?}"));
    assert_eq!(begun.purpose, ReloadPurpose::Unload);
    // The driver loads again at the image's factory values.
    let lines = machine.reloaded_p36(fake_policies());
    assert!(has(&lines, "it holds nothing of the values GPUTuner did not write any more, and their removal is complete; the override is none"), "{lines:?}");
    let state = machine.state();
    assert_eq!((state.status, state.reload_begun_at_unix_s), (OverrideStatus::None, None));
    let after = state.foreign_removed.expect("still named").after_load.expect("checked");
    assert!(after.at_factory, "{after:?}");
    assert!(machine.journal().reload.is_none() && machine.journal().deleted_after_load.is_none());
    assert!(machine.engine().wanted_reloads().is_empty());
    // And a new override can be written again.
    assert_eq!(machine.apply(&gt_core::OverrideRequest::proof()).unwrap().status, OverrideStatus::Written);
}

#[test]
fn a_driver_that_still_does_not_report_the_image_after_the_reload_needs_a_restart_after_all() {
    let mut machine = old_tool_loaded("foreign-reload-held");
    machine.engine().remove_foreign_override_by(&id(), WHO).unwrap();
    machine.begin().0.unwrap();
    let lines = machine.reloaded_p36(driver_with_max(210_000));
    assert!(has(&lines, "the maximum of policy 0 reads 210.0 W, where the firmware image holds 175.0 W; the removal stays removal pending, and a restart of Windows is needed after all"), "{lines:?}");
    let state = machine.state();
    assert_eq!((state.status, state.reload_begun_at_unix_s), (OverrideStatus::RemovalPending, None));
    assert!(machine.journal().reload.is_none());
    assert!(machine.engine().wanted_reloads().is_empty(), "no second restart");
}

#[test]
fn without_a_map_of_the_image_the_reload_is_made_and_nothing_is_said_to_be_at_factory() {
    let mut machine = old_tool_loaded("foreign-reload-unchecked");
    machine.ceiling.set_map(&image(5, 4096), Err(MapError::NotSupported("this backend builds no map".into())));
    let done = machine.engine().remove_foreign_override_by(&id(), WHO).unwrap();
    assert!(done.load_needed, "not to be checked: the driver may hold them");
    assert_eq!(done.state.status, OverrideStatus::RemovalPending);
    machine.begin().0.unwrap();
    let lines = machine.reloaded_p36(fake_policies());
    assert!(has(&lines, "whether it reports the factory values cannot be checked: the firmware image held for this GPU gives no map of its power policies (this backend builds no map)"), "{lines:?}");
    assert!(!has(&lines, "removal is complete"), "{lines:?}");
    let state = machine.state();
    assert_eq!(state.status, OverrideStatus::None, "the driver loaded again: no load is waited for");
    let after = state.foreign_removed.unwrap().after_load.unwrap();
    assert!(!after.at_factory);
    assert!(machine.journal().reload.is_none());
}

#[test]
fn a_driver_at_factory_right_after_the_removal_needs_no_load_and_leaves_no_entry() {
    let machine = old_tool_loaded("foreign-not-loaded");
    machine.ceiling.set_power(Some(fake_policies()));
    let done = machine.engine().remove_foreign_override_by(&id(), WHO).unwrap();
    assert!(!done.load_needed);
    assert_eq!(done.state.status, OverrideStatus::None);
    assert!(journal::load(&machine.dir, &test_trust(), &id()).unwrap().is_none());
    assert!(matches!(machine.begin().0, Err(OverrideError::NothingToReload(_))));
}

#[test]
fn beside_an_override_of_this_apps_no_entry_is_made_and_the_reload_stays_as_it_was() {
    // On trial (the proof) with another tool's value beside it.
    let mut machine = Machine::new("foreign-beside-on-trial");
    machine.proof_on_trial();
    let mut key = machine.ceiling.key_now();
    key.push(fake_key_value("romOverride05", 0x104A, 210_000));
    machine.ceiling.set_key_values(key);
    machine.class_key_p36();
    let done = machine.engine().remove_foreign_override_by(&id(), WHO).unwrap();
    assert!(done.load_needed, "the driver reports the proof's 174 W, not the image");
    assert!(has(&done.lines, "an override of GPUTuner's stands in the override journal beside them, so a restart of Windows lets go of them"), "{:?}", done.lines);
    assert_eq!(done.state.status, OverrideStatus::OnTrial);
    assert!(done.state.foreign_removed.is_none());
    assert!(machine.journal().is_written());
    assert!(matches!(machine.begin().0, Err(OverrideError::NothingToReload(_))), "refused, as before");
    // Written and not loaded: the reload that loads it, as before.
    let mut machine = Machine::new("foreign-beside-written");
    machine.proof_written();
    let mut key = machine.ceiling.key_now();
    key.push(fake_key_value("romOverride05", 0x104A, 210_000));
    machine.ceiling.set_key_values(key);
    machine.ceiling.set_power(Some({
        let mut reading = fake_policies();
        reading.policies[1].max_raw = Some(210_000);
        reading
    }));
    machine.class_key_p36();
    let done = machine.engine().remove_foreign_override_by(&id(), WHO).unwrap();
    assert!(done.load_needed);
    assert_eq!(done.state.status, OverrideStatus::Written);
    assert_eq!(machine.begin().0.unwrap().purpose, ReloadPurpose::Load);
}

#[test]
fn a_start_of_the_service_with_the_entry_in_every_state() {
    // Pending, a new process in the same run of Windows: the driver still
    // reports the old tool's raise, and nothing changes.
    let mut machine = old_tool_loaded("foreign-start");
    machine.engine().remove_foreign_override_by(&id(), WHO).unwrap();
    machine.restart_with(MONDAY, vec![machine.whole()]);
    let lines = machine.engine().override_at_start(false);
    assert!(lines.iter().all(|line| !line.contains("override on GPU")), "{lines:?}");
    assert_eq!(machine.state().status, OverrideStatus::RemovalPending);
    // Somebody else restarted the adapter: the driver reports the image's
    // values, and the removal is complete.
    machine.ceiling.set_power(Some(fake_policies()));
    let lines = machine.engine().override_at_start(false);
    assert!(has(&lines, "their removal is complete"), "{lines:?}");
    assert_eq!(machine.state().status, OverrideStatus::None);

    // A later run of Windows: none, and nothing is done.
    let mut machine = old_tool_loaded("foreign-start-later");
    machine.engine().remove_foreign_override_by(&id(), WHO).unwrap();
    machine.ceiling.set_power(Some(driver_with_max(210_000)));
    machine.restart_with(TUESDAY, vec![machine.whole()]);
    assert!(machine.engine().override_at_start(false).iter().all(|line| !line.contains("override on GPU")));
    let state = machine.state();
    assert_eq!(state.status, OverrideStatus::None);
    assert!(!state.foreign_removed.unwrap().load_needed);

    // A reload record left by a process that ended in the middle: what the
    // driver reports decides.
    let mut machine = old_tool_loaded("foreign-start-record");
    machine.engine().remove_foreign_override_by(&id(), WHO).unwrap();
    machine.begin().0.unwrap();
    let mut entry = machine.journal();
    entry.reload.as_mut().unwrap().process ^= 0xFFFF;
    journal::save(&machine.dir, &test_trust(), &entry).unwrap();
    machine.ceiling.set_power(Some(fake_policies()));
    machine.restart_with(MONDAY, vec![machine.whole()]);
    let lines = machine.engine().override_at_start(false);
    assert!(has(&lines, "their removal is complete"), "{lines:?}");
    assert!(machine.journal().reload.is_none());

    // The adapter that does not come back: closed as reload failed, with one
    // more restart, and nothing to delete.
    let mut machine = old_tool_loaded("foreign-not-back");
    let registry = machine.class_key_p36();
    machine.engine().remove_foreign_override_by(&id(), WHO).unwrap();
    let deleted = registry.deleted().len();
    machine.begin().0.unwrap();
    machine.engine().close_hardware(Duration::from_secs(3));
    let done = machine.engine().reload_not_back(&id());
    assert!(done.restart_again, "{:?}", done.lines);
    assert_eq!(registry.deleted().len(), deleted, "nothing more deleted");
    assert_eq!(machine.closed_how(), Some(Closing::ReloadFailed));
    assert_eq!(machine.state().status, OverrideStatus::ReloadFailed);
}

#[test]
fn an_earlier_closed_journal_is_replaced_and_a_second_removal_keeps_what_is_waited_for() {
    // The proof removed in the run it was written in: a closed journal of
    // an earlier override.
    let mut machine = Machine::new("foreign-replaces");
    machine.proof_written();
    machine.engine().remove_override(&id(), WHO).unwrap();
    assert_eq!(machine.closed_how(), Some(Closing::Removed));
    machine.ceiling.set_key_values(vec![old_tools()]);
    machine.ceiling.set_power(Some(driver_with_max(210_000)));
    machine.class_key_p36();
    machine.engine().remove_foreign_override_by(&id(), WHO).unwrap();
    assert!(machine.journal().is_foreign_removal());
    // Somebody writes another value before the reload; its removal keeps
    // the first one's name.
    machine.ceiling.set_key_values(vec![fake_key_value("romOverride03", 0x104A, 1)]);
    machine.engine().remove_foreign_override_by(&id(), WHO).unwrap();
    let names: Vec<String> = machine.state().foreign_removed.unwrap().names;
    assert_eq!(names, ["romOverride00", "romOverride03"]);
}
