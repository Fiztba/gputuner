//! Removing the override values that this app did not write, through the
//! engine: saved first, then deleted through a display class key held in
//! memory ([`CeilingRegistry`], over the fake backend's driver key), the
//! app's own values left alone. The data folder is a fresh folder under the
//! system temp directory. No registry value is created, changed or deleted
//! anywhere, and no hardware is touched.

use std::fs;
use std::path::Path;

use gt_core::{GpuError, OverrideStatus, OverrideValue};
use gt_platform::adapter_registry::BinaryValue;
use gt_platform::class_key::ClassKeyAdapter;

use super::tests_ceiling::{id, one_gpu};
use super::tests_override::{proof_value, Rig, MONDAY};
use super::*;
use crate::ceiling::offline::{SavedOverrides, SAVED_OVERRIDES_PREFIX};
use crate::ceiling::OverrideError;
use crate::testing::{fake_key_value, CeilingRegistry, FAKE_SUBKEY};
use crate::EngineEvent;

/// Two values of another tool's, beside the proof's.
fn theirs() -> Vec<OverrideValue> {
    vec![fake_key_value("romOverride01", 0x7000, 1), fake_key_value("romOverride02", 0x7004, 2)]
}

/// The files of saved values in `dir`, by name.
fn saved_files(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let names = entries.filter_map(|entry| entry.ok()?.file_name().into_string().ok());
    names.filter(|name| name.starts_with(SAVED_OVERRIDES_PREFIX)).collect()
}

fn read_saved(dir: &Path, name: &str) -> SavedOverrides {
    serde_json::from_str(&fs::read_to_string(dir.join(name)).unwrap()).unwrap()
}

/// [`Rig`], with the class key over its fake driver key given to its
/// engine. The registry's adapter has the GPU's PCI ids, 10de:2860.
fn rig_with_class_key(tag: &str) -> (Rig, Arc<CeilingRegistry>) {
    let mut rig = Rig::new(tag);
    let registry = Arc::new(CeilingRegistry::new(rig.ceiling.clone(), 0x10de, 0x2860, Some(MONDAY)));
    rig.engine.use_class_key(registry.clone());
    // Samples would push the few events a test looks at out of the queue.
    rig.engine.shutdown();
    (rig, registry)
}

fn override_events(events: &std::sync::mpsc::Receiver<EngineEvent>) -> Vec<gt_core::OverrideState> {
    let only = |event| match event {
        EngineEvent::Override { state } => Some(state),
        _ => None,
    };
    events.try_iter().filter_map(only).collect()
}

#[test]
fn another_tools_values_are_saved_first_then_deleted_and_the_apps_own_stay() {
    let (rig, registry) = rig_with_class_key("foreign-beside-own");
    rig.proof().unwrap();
    let mut key = vec![proof_value()];
    key.extend(theirs());
    rig.ceiling.set_key_values(key);
    // Before every deletion: the file is in the data folder, and it holds
    // both values.
    let dir = rig.dir.clone();
    registry.check_before_delete(Arc::new(move || {
        let files = saved_files(&dir);
        let [file] = &files[..] else { return false };
        let saved = read_saved(&dir, file);
        let names: Vec<&str> = saved.values.iter().map(|v| v.name.as_str()).collect();
        names == ["romOverride01", "romOverride02"]
    }));
    let events = rig.engine.subscribe_events();

    let done = rig.engine.remove_foreign_override(&id()).unwrap();
    let names: Vec<&str> = done.removed.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, ["romOverride01", "romOverride02"]);
    assert!(done.removed.iter().all(|value| !value.own));
    assert_eq!(done.removed[0].data_hex, theirs()[0].data_hex);
    assert_eq!(registry.checks(), [true, true], "saved before the first deletion");
    assert_eq!(registry.deleted(), ["romOverride01", "romOverride02"]);
    assert!(rig.ceiling.deletes().is_empty(), "the backend's deletion takes only the app's names");
    // The app's own value stays, and the state says so.
    assert_eq!(rig.ceiling.key_now(), [proof_value()]);
    assert_eq!(done.state.status, OverrideStatus::Written);
    assert!(done.state.key_values.iter().all(|value| value.own));
    assert_eq!(done.state, rig.state());
    // The file, in the form and with the name of `--all`.
    let file = done.saved_as.clone().unwrap();
    assert!(file.starts_with(SAVED_OVERRIDES_PREFIX) && file.ends_with(".json"), "{file}");
    assert_eq!(saved_files(&rig.dir), [file.clone()]);
    let saved = read_saved(&rig.dir, &file);
    assert_eq!(saved.boot_session, Some(MONDAY));
    let held: Vec<(&str, &str, &str)> = saved
        .values
        .iter()
        .map(|v| (v.subkey.as_str(), v.name.as_str(), v.data_hex.as_str()))
        .collect();
    let (a, b) = (theirs()[0].data_hex.clone(), theirs()[1].data_hex.clone());
    assert_eq!(held, [(FAKE_SUBKEY, "romOverride01", a.as_str()), (FAKE_SUBKEY, "romOverride02", b.as_str())]);
    // The clients are told.
    assert_eq!(override_events(&events), [done.state.clone()]);
}

#[test]
fn with_nothing_foreign_nothing_is_deleted_and_no_file_is_written() {
    let (rig, registry) = rig_with_class_key("foreign-none");
    let events = rig.engine.subscribe_events();
    let empty = rig.engine.remove_foreign_override(&id()).unwrap();
    assert_eq!((empty.removed.len(), empty.saved_as.clone()), (0, None));
    assert_eq!(empty.state, rig.state());
    rig.proof().unwrap();
    let _ = override_events(&events);
    let own_only = rig.engine.remove_foreign_override(&id()).unwrap();
    assert!(own_only.removed.is_empty() && own_only.saved_as.is_none());
    assert_eq!(rig.ceiling.key_now(), [proof_value()]);
    assert!(registry.deleted().is_empty() && saved_files(&rig.dir).is_empty());
    assert_eq!(override_events(&events), [], "nothing changed");
}

#[test]
fn a_file_that_cannot_be_written_deletes_nothing() {
    let (rig, registry) = rig_with_class_key("foreign-unsaved");
    // More than a file of the data folder may hold.
    let long = "ab".repeat(200_000);
    let values: Vec<OverrideValue> = (0..3)
        .map(|n| OverrideValue { name: format!("romOverride{n:02X}"), data_hex: long.clone(), record: None })
        .collect();
    rig.ceiling.set_key_values(values.clone());
    let events = rig.engine.subscribe_events();
    let error = rig.engine.remove_foreign_override(&id()).unwrap_err();
    let OverrideError::NotRemoved(text) = &error else { panic!("{error:?}") };
    assert!(text.starts_with("nothing was deleted: the values could not be saved to "), "{text}");
    assert!(registry.deleted().is_empty());
    assert_eq!(rig.ceiling.key_now(), values);
    assert!(saved_files(&rig.dir).is_empty());
    assert_eq!(override_events(&events), []);
}

#[test]
fn a_deletion_that_fails_part_way_says_what_went_and_what_stayed() {
    let (rig, registry) = rig_with_class_key("foreign-part");
    rig.ceiling.set_key_values(theirs());
    registry.fail_deleting("romOverride02");
    let events = rig.engine.subscribe_events();
    let error = rig.engine.remove_foreign_override(&id()).unwrap_err();
    let OverrideError::ReadbackMismatch(text) = &error else { panic!("{error:?}") };
    let file = saved_files(&rig.dir).pop().expect("saved first");
    let (a, b) = (theirs()[0].data_hex.clone(), theirs()[1].data_hex.clone());
    let expected = format!(
        "not every override value that GPUTuner did not write could be deleted. They were saved \
         first to {file} in the data folder. Deleted: romOverride01 = {a}. Not deleted: \
         romOverride02 = {b} (the deletion failed (access to the value romOverride02 in driver key \
         0000 was denied)). The key now holds romOverride02 = {b}"
    );
    assert_eq!(*text, expected);
    assert_eq!(rig.ceiling.key_now(), [theirs()[1].clone()]);
    // The state changed: the clients are told.
    assert_eq!(override_events(&events), [rig.state()]);
}

#[test]
fn only_this_gpus_adapter_is_touched_and_one_that_cannot_be_told_apart_is_refused() {
    let (rig, registry) = rig_with_class_key("foreign-adapter");
    rig.ceiling.set_key_values(theirs());
    let held = |name: &str, value: &OverrideValue| BinaryValue {
        name: name.to_owned(),
        data: (0..value.data_hex.len() / 2)
            .map(|i| u8::from_str_radix(&value.data_hex[2 * i..2 * i + 2], 16).unwrap())
            .collect(),
    };
    // Another GPU model with the same values: left alone.
    let other = ClassKeyAdapter {
        subkey: "0001".into(),
        matching_device_id: r"pci\ven_10de&dev_2757&subsys_00000000".into(),
        driver_desc: "Another NVIDIA adapter".into(),
        override_values: theirs().iter().map(|v| held(&v.name, v)).collect(),
    };
    registry.add_adapter(other.clone());
    let done = rig.engine.remove_foreign_override(&id()).unwrap();
    assert_eq!(done.removed.len(), 2);
    assert_eq!(registry.other_adapters(), [other]);

    // A second adapter of this model with the same values: which is this
    // GPU's cannot be told, and nothing is deleted.
    rig.ceiling.set_key_values(theirs());
    let twin = ClassKeyAdapter {
        subkey: "0002".into(),
        matching_device_id: r"pci\ven_10de&dev_2860&subsys_00000000".into(),
        driver_desc: "A second NVIDIA adapter".into(),
        override_values: theirs().iter().map(|v| held(&v.name, v)).collect(),
    };
    registry.add_adapter(twin);
    let files = saved_files(&rig.dir).len();
    let deleted = registry.deleted().len();
    let error = rig.engine.remove_foreign_override(&id()).unwrap_err();
    let text = "nothing was deleted: 2 NVIDIA display adapters with the vendor id 10de and the \
                device id 2860 under the display class key hold these values, so it cannot be told \
                which one is this GPU's";
    assert_eq!(error, OverrideError::NotRemoved(text.into()));
    assert_eq!((saved_files(&rig.dir).len(), registry.deleted().len()), (files, deleted));
    assert_eq!(rig.ceiling.key_now(), theirs());
}

#[test]
fn each_refusal_says_why_and_deletes_nothing() {
    // No data folder: direct mode, or an engine that holds what it has in
    // memory.
    let (mut engine, ceiling) = one_gpu();
    ceiling.set_key_values(theirs());
    let registry = Arc::new(CeilingRegistry::new(ceiling.clone(), 0x10de, 0x1234, None));
    engine.use_class_key(registry.clone());
    let error = engine.remove_foreign_override(&id()).unwrap_err();
    assert!(matches!(error, OverrideError::NoJournal(_)), "{error:?}");
    assert!(registry.deleted().is_empty());

    // No class key given.
    let rig = Rig::new("foreign-no-key");
    rig.ceiling.set_key_values(theirs());
    let error = rig.engine.remove_foreign_override(&id()).unwrap_err();
    assert_eq!(error, OverrideError::NotRemoved(NO_CLASS_KEY.into()));
    assert_eq!(
        NO_CLASS_KEY,
        "nothing was deleted: this engine cannot reach the display adapters' driver keys; values \
         GPUTuner did not write are removed through the installed service"
    );
    drop(rig);

    // An unknown GPU; a key that cannot be read; a journal that cannot be
    // read; no adapter of this model under the class key.
    let (rig, registry) = rig_with_class_key("foreign-refusals");
    rig.ceiling.set_key_values(theirs());
    let nobody = GpuId::new("nope");
    assert_eq!(rig.engine.remove_foreign_override(&nobody).unwrap_err(), OverrideError::UnknownGpu(nobody));
    rig.ceiling.fail_key(GpuError::AccessDenied { what: "the GPU's driver key".into() });
    let error = rig.engine.remove_foreign_override(&id()).unwrap_err();
    assert!(matches!(&error, OverrideError::KeyUnreadable(_)), "{error:?}");
    rig.ceiling.set_key_values(theirs());
    let journal_file = rig.dir.join(crate::ceiling::journal_file_name(&id()));
    fs::write(&journal_file, b"not json").unwrap();
    let error = rig.engine.remove_foreign_override(&id()).unwrap_err();
    assert!(matches!(&error, OverrideError::StateUnknown(_)), "{error:?}");
    fs::remove_file(&journal_file).unwrap();
    assert!(registry.deleted().is_empty() && saved_files(&rig.dir).is_empty());

    let mut elsewhere = Rig::new("foreign-elsewhere");
    let registry = Arc::new(CeilingRegistry::new(elsewhere.ceiling.clone(), 0x10de, 0x2757, None));
    elsewhere.engine.use_class_key(registry.clone());
    elsewhere.ceiling.set_key_values(theirs());
    let error = elsewhere.engine.remove_foreign_override(&id()).unwrap_err();
    let text = "nothing was deleted: no NVIDIA display adapter with the vendor id 10de and the \
                device id 2860 under the display class key holds these values as the GPU's driver \
                reports them";
    assert_eq!(error, OverrideError::NotRemoved(text.into()));
    assert!(registry.deleted().is_empty() && saved_files(&elsewhere.dir).is_empty());
    assert_eq!(elsewhere.ceiling.key_now(), theirs());
}
