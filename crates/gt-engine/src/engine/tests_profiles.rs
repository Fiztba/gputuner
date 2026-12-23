//! Profiles through the engine: storing, listing, changing and deleting
//! them, and what an engine without a usable data folder does. Nothing is
//! applied here; no hardware is touched beyond the fake's ranges being read.

use std::fs;

use gt_core::{is_profile_id, Profile, ProfileDraft, ProfileState, TuningState, TuningValues};
use gt_platform::secure_dir::{self, Kind};

use super::tests::{temp_dir, test_trust};
use super::tests_tuning::{changes, engine_in, id, limit_gpu, limit_mc, rig, start_in, Rig};
use super::*;
use crate::baseline_store::BaselineStore;
use crate::events::EngineEvent;
use crate::profiles::store::{self, PROFILES_FILE};
use crate::profiles::ProfileError;
use crate::testing::{identity, Fake, FakeLimit, FakeSystem};
use crate::tuning::store::JOURNAL_FILE;
use crate::tuning::TuningError;

/// A draft of a new profile for `g0` that sets the temperature limit.
pub(super) fn draft(name: &str, mc: i32) -> ProfileDraft {
    ProfileDraft {
        id: None,
        name: name.into(),
        gpu: Some(id()),
        values: limit_mc(mc),
        automatic: gt_core::Automatic::NONE,
    }
}

/// The draft that changes `profile` into itself.
pub(super) fn change_of(profile: &Profile) -> ProfileDraft {
    ProfileDraft {
        id: Some(profile.id.clone()),
        name: profile.name.clone(),
        gpu: None,
        values: profile.values,
        automatic: profile.automatic,
    }
}

impl Rig {
    /// Stores a new profile for `g0`.
    pub(super) fn save(&self, name: &str, mc: i32) -> Profile {
        self.engine.put_profile(&draft(name, mc)).unwrap()
    }

    /// The profile with this id as the engine lists it now.
    pub(super) fn profile(&self, id: &str) -> Profile {
        let found = self.engine.profiles().into_iter().find(|profile| profile.id == id);
        found.expect("the profile is listed")
    }

    /// The state of the profile with this id, and its reason.
    pub(super) fn profile_state(&self, id: &str) -> (ProfileState, Option<String>) {
        let profile = self.profile(id);
        (profile.state, profile.state_detail)
    }

    /// What the profiles file holds.
    pub(super) fn stored_profiles(&self) -> Vec<Profile> {
        store::load_profiles(&self.dir, &test_trust()).unwrap()
    }
}

/// The profile lists published since the last look.
pub(super) fn profile_events(events: &Receiver<EngineEvent>) -> Vec<Vec<Profile>> {
    let lists = |event| match event {
        EngineEvent::Profiles { profiles } => Some(profiles),
        EngineEvent::Sample(_)
        | EngineEvent::Tuning { .. }
        | EngineEvent::Override { .. }
        | EngineEvent::CpuCap { .. }
        | EngineEvent::Budget { .. }
        | EngineEvent::Test { .. } | EngineEvent::Search { .. } => None,
    };
    events.try_iter().filter_map(lists).collect()
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

#[test]
fn a_profile_is_stored_listed_changed_and_deleted_and_every_change_is_announced() {
    let rig = rig("profiles-basic");
    let events = rig.engine.subscribe_events();
    assert!(rig.engine.profiles().is_empty());
    assert_eq!(rig.engine.profiles_unreadable(), None);
    assert!(!rig.dir.join(PROFILES_FILE).exists(), "listing created nothing");

    let started = unix_now();
    let quiet = rig.save("  Quiet ", 80_000);
    assert!(is_profile_id(&quiet.id), "{}", quiet.id);
    assert_eq!(quiet.name, "Quiet");
    assert_eq!(Some(quiet.gpu_model), identity("g0", 0x10de, "1.0").pci, "the model of the GPU named");
    assert_eq!(quiet.values, limit_mc(80_000));
    assert_eq!((quiet.state, quiet.state_detail.clone()), (ProfileState::Untested, None));
    assert!(!quiet.automatic.any() && quiet.can_apply_automatically);
    assert!(quiet.created_at_unix_s >= started && quiet.created_at_unix_s <= unix_now());
    assert_eq!(quiet.updated_at_unix_s, quiet.created_at_unix_s);
    assert_eq!(quiet.last_applied_at_unix_s, None);
    // It is listed, on disk, and the listeners were sent the whole list.
    assert_eq!(rig.engine.profiles(), [quiet.clone()]);
    assert_eq!(rig.stored_profiles(), [quiet.clone()]);
    assert_eq!(profile_events(&events), [vec![quiet.clone()]]);
    // Storing a profile touches no hardware beyond reading the ranges, and
    // neither applies nor journals anything.
    assert!(rig.limit.writes().is_empty());
    assert!(!rig.dir.join(JOURNAL_FILE).exists());
    assert_eq!(rig.state(), TuningState::none(id()));

    // A second one gets an id of its own; the list is oldest first.
    let cool = rig.save("Cool", 78_000);
    assert_ne!(cool.id, quiet.id);
    assert_eq!(rig.engine.profiles(), [quiet.clone(), cool.clone()]);
    assert_eq!(profile_events(&events), [vec![quiet.clone(), cool.clone()]]);

    // A change names the profile by its id.
    let renamed = ProfileDraft { name: "Evening".into(), ..change_of(&quiet) };
    let evening = rig.engine.put_profile(&renamed).unwrap();
    assert_eq!((evening.id.as_str(), evening.name.as_str()), (quiet.id.as_str(), "Evening"));
    assert_eq!(evening.created_at_unix_s, quiet.created_at_unix_s);
    assert_eq!(rig.stored_profiles(), [evening.clone(), cool.clone()]);
    assert_eq!(profile_events(&events).len(), 1);
    // A draft that says what the profile already says changes nothing:
    // nothing is written, nobody is told, and the hardware is not asked.
    let (bytes, reads) = (fs::read(rig.dir.join(PROFILES_FILE)).unwrap(), rig.limit.reads());
    assert_eq!(rig.engine.put_profile(&change_of(&evening)).unwrap(), evening);
    assert_eq!(fs::read(rig.dir.join(PROFILES_FILE)).unwrap(), bytes);
    assert_eq!(rig.limit.reads(), reads);
    assert!(changes(&events).is_empty());

    // Deleting gives back what was deleted.
    assert_eq!(rig.engine.delete_profile(&cool.id).unwrap(), cool);
    assert_eq!(rig.engine.profiles(), [evening.clone()]);
    assert_eq!(rig.stored_profiles(), [evening.clone()]);
    assert_eq!(profile_events(&events), [vec![evening.clone()]]);
    // What is not there is not found, in the words of the wire example.
    for missing in [cool.id.as_str(), "p-0000000000000000", "not an id"] {
        let gone = rig.engine.delete_profile(missing).unwrap_err();
        assert!(matches!(&gone, ProfileError::NotFound(id) if id == missing), "{gone:?}");
        assert_eq!(gone.to_string(), format!("there is no profile with the id {missing}"));
        assert_eq!(gone.wire_code(), "not_found");
        let draft = ProfileDraft { id: Some(missing.to_owned()), ..draft("x", 80_000) };
        let gone = rig.engine.put_profile(&draft).unwrap_err();
        assert!(matches!(gone, ProfileError::NotFound(_)), "{gone:?}");
    }
    assert!(changes(&events).is_empty(), "a refusal tells nobody anything");
    rig.finish();
}

#[test]
fn a_new_engine_reads_the_profiles_the_last_one_stored() {
    let first = rig("profiles-restart");
    let quiet = first.save("Quiet", 80_000);
    let Rig { dir, limit, engine } = first;
    drop(engine);
    let second = Rig { engine: engine_in(&dir, &limit), dir, limit };
    assert_eq!(second.engine.profiles(), [quiet.clone()]);
    // An engine that takes the place of one still running shares its list.
    let replacement = engine_in(&second.dir, &second.limit);
    let cool = second.save("Cool", 78_000);
    assert_eq!(replacement.profiles(), [quiet, cool]);
    drop(replacement);
    second.finish();
}

#[test]
fn values_are_checked_against_the_ranges_read_now_and_nothing_is_written() {
    let rig = rig("profiles-values");
    let refused = |mc: i32| rig.engine.put_profile(&draft("Quiet", mc)).unwrap_err();
    // The same sentences an apply refuses with.
    for (mc, text) in [
        (74_000, "74.0 C is outside the 75.0 to 87.0 C this GPU allows for its temperature limit"),
        (88_000, "88.0 C is outside the 75.0 to 87.0 C this GPU allows for its temperature limit"),
        (80_500, "80.5 C is not a whole multiple of 1.0 C, the step of the GPU temperature limit"),
    ] {
        let error = refused(mc);
        assert!(matches!(error, ProfileError::OutOfRange(_)), "{error:?}");
        assert_eq!((error.to_string().as_str(), error.wire_code()), (text, "out_of_range"));
    }
    // Values that cannot be checked here are not stored either.
    rig.limit.set_range(None, None, None);
    let error = refused(80_000);
    assert!(matches!(error, ProfileError::NotAvailable(_)), "{error:?}");
    assert_eq!(
        error.to_string(),
        "the GPU temperature limit cannot be changed here: the driver does not report its range"
    );
    rig.limit.set_range(Some(75_000), Some(87_000), Some(87_000));
    rig.limit.fail_reads(Some(GpuError::DeviceNotFound));
    let error = refused(80_000);
    assert!(matches!(&error, ProfileError::NotAvailable(text) if text.contains("could not be read")));
    rig.limit.fail_reads(None);
    // A profile that sets nothing, and one for a GPU that is not there.
    let nothing = ProfileDraft { values: TuningValues::default(), ..draft("Quiet", 80_000) };
    let error = rig.engine.put_profile(&nothing).unwrap_err();
    assert_eq!(error.to_string(), "a profile has to set at least one value");
    assert_eq!(error.wire_code(), "invalid_params");
    let nobody = ProfileDraft { gpu: Some(GpuId::new("nope")), ..draft("Quiet", 80_000) };
    let error = rig.engine.put_profile(&nobody).unwrap_err();
    assert!(matches!(&error, ProfileError::UnknownGpu(gpu) if gpu.as_str() == "nope"), "{error:?}");
    assert_eq!(error.wire_code(), "invalid_params");
    let no_gpu = ProfileDraft { gpu: None, ..draft("Quiet", 80_000) };
    let error = rig.engine.put_profile(&no_gpu).unwrap_err();
    assert_eq!(error.to_string(), "a new profile has to name the GPU it is for");

    // Nothing was stored, and nothing was written to the hardware.
    assert!(rig.engine.profiles().is_empty() && !rig.dir.join(PROFILES_FILE).exists());
    assert!(rig.limit.writes().is_empty());
    // A control that cannot be written right now does not stop a profile
    // from being stored: whether it can be applied is asked when it is.
    rig.limit.set_writable(false);
    let stored = rig.save("Quiet", 80_000);
    rig.limit.set_writable(true);
    // Changed values are checked again; a refusal leaves the profile as it was.
    let hotter = ProfileDraft { values: limit_mc(90_000), ..change_of(&stored) };
    let error = rig.engine.put_profile(&hotter).unwrap_err();
    assert!(matches!(error, ProfileError::OutOfRange(_)), "{error:?}");
    assert_eq!(rig.engine.profiles(), [stored]);
    rig.finish();
}

#[test]
fn names_the_limit_and_the_start_mark_obey_the_rules_through_the_engine() {
    let rig = rig("profiles-rules");
    let quiet = rig.save("Quiet", 80_000);
    let invalid = |draft: &ProfileDraft| {
        let error = rig.engine.put_profile(draft).unwrap_err();
        assert!(matches!(error, ProfileError::Invalid(_)), "{error:?}");
        assert_eq!(error.wire_code(), "invalid_params");
        error.to_string()
    };
    assert_eq!(invalid(&draft("", 80_000)), "a profile needs a name");
    assert_eq!(
        invalid(&draft(&"x".repeat(65), 80_000)),
        "the name is 65 characters long; a profile's name may have at most 64"
    );
    assert_eq!(
        invalid(&draft("quiet ", 79_000)),
        "this GPU model already has a profile named `quiet`"
    );
    // "Apply at start" moves from one profile of the model to the next,
    // and the listeners see both change in one list.
    let events = rig.engine.subscribe_events();
    let marked = ProfileDraft { automatic: gt_core::Automatic::BOTH, ..change_of(&quiet) };
    assert!(rig.engine.put_profile(&marked).unwrap().automatic.any());
    let cool = rig.engine.put_profile(&ProfileDraft { automatic: gt_core::Automatic::BOTH, ..draft("Cool", 78_000) });
    assert!(cool.unwrap().automatic.any());
    let marks: Vec<bool> = rig.engine.profiles().iter().map(|p| p.automatic.any()).collect();
    assert_eq!(marks, [false, true]);
    let lists = profile_events(&events);
    assert_eq!(lists.len(), 2);
    assert_eq!(lists[1], rig.engine.profiles());
    assert_eq!(rig.stored_profiles(), rig.engine.profiles());
    // Marking changes no state: a profile is applied at start only once kept.
    assert!(rig.engine.profiles().iter().all(|p| p.state == ProfileState::Untested));

    // At most 64 profiles.
    for index in rig.engine.profiles().len()..gt_core::MAX_PROFILES {
        rig.save(&format!("profile {index}"), 80_000);
    }
    assert_eq!(
        invalid(&draft("one too many", 80_000)),
        "there are already 64 profiles, which is the most that are kept; delete one first"
    );
    assert_eq!(rig.engine.profiles().len(), 64);
    rig.finish();
}

#[test]
fn a_profile_belongs_to_one_gpu_model() {
    // Two GPUs of different models, each with a limit of its own.
    let dir = temp_dir("profiles-models");
    let (limit, other_limit) = (FakeLimit::laptop(), FakeLimit::new(60_000, 90_000, 95_000));
    let mut other = super::tests::gpu(
        "g1",
        Fake { name: "fake", limit: Some(other_limit.clone()), ..Fake::default() },
    );
    other.identity.pci = other.identity.pci.map(|mut pci| {
        pci.device_id = 0x9999;
        pci
    });
    let store = BaselineStore::Dir { dir: dir.clone(), trust: test_trust() };
    let engine = start_in(vec![limit_gpu(&limit), other], store);
    let rig = Rig { dir, limit, engine };
    let g1 = GpuId::new("g1");

    // The values are checked against the GPU the profile is for: 90 C is
    // within the second GPU's range and outside the first one's.
    let for_g1 = ProfileDraft { gpu: Some(g1.clone()), ..draft("Hot", 90_000) };
    let hot = rig.engine.put_profile(&for_g1).unwrap();
    assert_eq!(hot.gpu_model.device_id, 0x9999);
    assert!(matches!(rig.engine.put_profile(&draft("Hot", 90_000)), Err(ProfileError::OutOfRange(_))));
    // The same name is free on the other model.
    let quiet = rig.save("Hot", 80_000);
    assert_ne!(quiet.gpu_model, hot.gpu_model);

    // A change may name a GPU, which must be of the profile's model.
    let wrong = ProfileDraft { gpu: Some(id()), values: limit_mc(85_000), ..change_of(&hot) };
    let error = rig.engine.put_profile(&wrong).unwrap_err();
    assert!(matches!(error, ProfileError::GpuMismatch(_)), "{error:?}");
    assert_eq!(error.to_string(), "the profile `Hot` was made for a different GPU model than GPU g0");
    assert_eq!(error.wire_code(), "gpu_mismatch");
    // Without one, the values are checked against a GPU of its model: 62 C
    // is within the second GPU's range and below the first one's.
    let cooler = ProfileDraft { values: limit_mc(62_000), ..change_of(&hot) };
    assert_eq!(rig.engine.put_profile(&cooler).unwrap().values, limit_mc(62_000));

    // It is never applied to a GPU of another model.
    let error = rig.engine.apply_profile(&id(), &hot.id, crate::ApplyLevel::Tune).unwrap_err();
    assert!(matches!(error, TuningError::GpuMismatch(_)), "{error:?}");
    assert_eq!(
        error.to_string(),
        "these values were made for a different GPU model and are not applied to this one"
    );
    assert!(rig.limit.writes().is_empty() && other_limit.writes().is_empty());
    assert!(!rig.dir.join(JOURNAL_FILE).exists(), "refused before the journal was written");
    // On its own model it applies.
    let applied = rig.engine.apply_profile(&g1, &hot.id, crate::ApplyLevel::Tune).unwrap();
    assert_eq!(applied.state.profile.as_deref(), Some(hot.id.as_str()));
    assert_eq!(other_limit.current(), Some(62_000));
    assert_eq!(rig.limit.current(), Some(87_000));
    rig.engine.revert(&g1).unwrap();
    rig.finish();
}

#[test]
fn without_a_data_folder_profiles_cannot_be_stored_and_no_backend_is_asked() {
    let limit = FakeLimit::laptop();
    let engine = start_in(vec![limit_gpu(&limit)], BaselineStore::Memory);
    let events = engine.subscribe_events();
    assert!(engine.profiles().is_empty());
    assert_eq!(engine.profiles_unreadable(), None);
    let reads = limit.reads();
    let error = engine.put_profile(&draft("Quiet", 80_000)).unwrap_err();
    assert!(matches!(error, ProfileError::NotAvailable(_)), "{error:?}");
    let text = error.to_string();
    assert!(text.starts_with("profiles cannot be stored here: "), "{text}");
    assert!(text.contains("started without a folder"), "{text}");
    assert!(text.contains("installed service"), "{text}");
    assert_eq!(error.wire_code(), "not_available");
    let error = engine.delete_profile("p-0000000000000000").unwrap_err();
    assert!(matches!(error, ProfileError::NotAvailable(_)), "{error:?}");
    // There is no profile to apply or to keep, and nothing was asked of the GPU.
    let error = engine.apply_profile(&id(), "p-0000000000000000", crate::ApplyLevel::Tune).unwrap_err();
    assert!(matches!(error, TuningError::NoSuchProfile(_)), "{error:?}");
    assert_eq!(error.to_string(), "there is no profile with the id p-0000000000000000");
    assert!(matches!(engine.keep(&id()), Err(TuningError::NotAvailable(_))));
    assert_eq!(limit.reads(), reads, "no backend call");
    assert!(engine.profiles().is_empty() && changes(&events).is_empty());
    // Nothing is applied at start, and there is nothing to settle.
    let [line] = &engine.start_up_apply()[..] else { panic!("one line") };
    assert!(line.contains("nothing is applied at start") && line.contains("without a folder"), "{line}");
    assert!(engine.settle_start_up_apply(crate::Settle::Stopped).is_empty());
    assert_eq!(limit.reads(), reads);
}

#[test]
fn an_engine_that_only_reads_lists_the_profiles_and_changes_nothing() {
    let service = rig("profiles-read-only");
    let quiet = service.save("Quiet", 80_000);
    let Rig { dir, limit, engine } = service;
    drop(engine);

    let system = Arc::new(FakeSystem::default());
    let store = BaselineStore::Dir { dir: dir.clone(), trust: test_trust() };
    let (journal, config) = (JournalFinding::default(), SamplerConfig::new(5_000));
    let discovery = super::tests::discovery_of(vec![limit_gpu(&limit)]);
    let engine = Engine::read_only_with(discovery, store, journal, config, system).unwrap();
    assert_eq!(engine.profiles(), [quiet.clone()]);
    let before = fs::read(dir.join(PROFILES_FILE)).unwrap();
    for error in [
        engine.put_profile(&draft("Cool", 78_000)).unwrap_err(),
        engine.put_profile(&ProfileDraft { name: "Evening".into(), ..change_of(&quiet) }).unwrap_err(),
        engine.delete_profile(&quiet.id).unwrap_err(),
    ] {
        assert!(matches!(&error, ProfileError::NotAvailable(text) if text.contains("only reads")), "{error:?}");
    }
    // It applies nothing, at a client's word or at start.
    let refused = engine.apply_profile(&id(), &quiet.id, crate::ApplyLevel::Tune).unwrap_err();
    assert!(matches!(&refused, TuningError::NotAvailable(text) if text.contains("only reads")));
    assert!(engine.start_up_apply()[0].contains("only reads"));
    assert!(limit.writes().is_empty());
    assert_eq!(fs::read(dir.join(PROFILES_FILE)).unwrap(), before);
    assert_eq!(engine.profiles(), [quiet]);
    drop(engine);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_profiles_file_that_cannot_be_read_lists_nothing_and_is_never_rewritten() {
    let dir = temp_dir("profiles-corrupt");
    let limit = FakeLimit::laptop();
    drop(engine_in(&dir, &limit));
    secure_dir::write_file(&dir, PROFILES_FILE, &test_trust(), Kind::Data, b"{broken").unwrap();

    let rig = Rig { engine: engine_in(&dir, &limit), dir, limit };
    assert!(rig.engine.profiles().is_empty());
    let unreadable = rig.engine.profiles_unreadable().expect("the reason");
    assert!(unreadable.reason.contains(PROFILES_FILE), "{}", unreadable.reason);
    assert!(unreadable.reason.contains("left untouched"), "{}", unreadable.reason);
    assert!(!unreadable.needs_administrator_rights);
    // Nothing is stored over it, nothing can be applied from it, and
    // nothing is applied at start.
    let error = rig.engine.put_profile(&draft("Quiet", 80_000)).unwrap_err();
    assert!(matches!(&error, ProfileError::NotAvailable(text) if text.contains(PROFILES_FILE)), "{error:?}");
    assert!(!error.to_string().to_lowercase().contains("repair"), "{error}");
    let error = rig.engine.apply_profile(&id(), "p-0000000000000000", crate::ApplyLevel::Tune).unwrap_err();
    assert!(matches!(&error, TuningError::NotAvailable(text) if text.contains("cannot be read")), "{error:?}");
    let [line] = &rig.engine.start_up_apply()[..] else { panic!("one line") };
    assert!(line.contains("the stored profiles cannot be read"), "{line}");
    assert_eq!(fs::read(rig.dir.join(PROFILES_FILE)).unwrap(), b"{broken");
    // Values named by hand do not need the profiles.
    rig.apply(80_000).unwrap();
    rig.engine.revert(&id()).unwrap();

    // An administrator removes the file: the same engine stores again.
    fs::remove_file(rig.dir.join(PROFILES_FILE)).unwrap();
    let quiet = rig.save("Quiet", 80_000);
    assert_eq!(rig.engine.profiles_unreadable(), None);
    assert_eq!(rig.stored_profiles(), [quiet]);
    rig.finish();
}
