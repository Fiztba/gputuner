//! What an engine reports about its own start, and how it stops.

use gt_core::BackendHealth;

use super::tests::{discovery_of, gpu};
use super::tests_store::{baseline_line, start, time_passes};
use super::*;
use crate::baseline_store::BaselineStore;
use crate::discovery::NVIDIA_BACKEND_ITEM;
use crate::testing::{identity, Fake, FakeSystem};

fn memory(gpus: Vec<DiscoveredGpu>) -> Engine {
    start(gpus, BaselineStore::Memory, JournalFinding::default())
}

fn nvml_missing() -> GpuError {
    GpuError::LibraryUnavailable { library: "nvml.dll".into() }
}

#[test]
fn an_engine_can_be_shared_between_threads() {
    fn shared<T: Send + Sync>() {}
    shared::<Engine>();
}

#[test]
fn a_whole_discovery_is_not_degraded_and_an_empty_one_is() {
    let healthy = memory(vec![gpu("g0", Fake { name: "fake", ..Fake::default() })]);
    assert_eq!(healthy.degraded(), None);
    assert_eq!(healthy.discovery_lines()[0], "GPU g0: backend fake; no errors");

    let empty = memory(Vec::new());
    assert_eq!(empty.degraded().as_deref(), Some("no GPU was found"));
    assert_eq!(empty.discovery_lines()[0], "no GPU was found");
}

#[test]
fn a_fallback_a_missing_library_and_a_dropped_candidate_each_degrade() {
    // A GPU on the generic backend because its vendor backend did not start.
    let mut fallen = gpu("g0", Fake { name: "generic", ..Fake::default() });
    fallen.fallback_reason = Some(nvml_missing());
    let engine = memory(vec![fallen, gpu("g1", Fake { name: "generic", ..Fake::default() })]);
    let reason = engine.degraded().expect("degraded");
    assert!(reason.starts_with("g0 runs on the generic backend because"), "{reason}");
    assert!(!reason.contains("g1"), "{reason}");
    let lines = engine.discovery_lines();
    let expected = "GPU g0: backend generic; fell back from its vendor backend (vendor library \
                    not available: nvml.dll); no errors";
    assert_eq!(lines[0], expected);
    assert_eq!(lines[1], "GPU g1: backend generic; no errors");

    // A backend that is usable but lacks one of its two libraries. Both
    // GPUs share the libraries, so the reason is given once.
    let incomplete = "the NVIDIA backend is incomplete: nvml.dll did not load or start (x)";
    let sick = || Fake {
        name: "nvidia",
        health: BackendHealth::Degraded(incomplete.to_string()),
        ..Fake::default()
    };
    let engine = memory(vec![gpu("g0", sick()), gpu("g1", sick())]);
    assert_eq!(engine.degraded().as_deref(), Some(incomplete));
    let line = &engine.discovery_lines()[1];
    assert_eq!(line, &format!("GPU g1: backend nvidia; {incomplete}; no errors"));

    // A candidate discovery had to drop: another GPU was found, yet the
    // result is one to improve on, and the reason is not lost.
    let mut found = discovery_of(vec![gpu("g0", Fake { name: "generic", ..Fake::default() })]);
    found.errors.push(ItemError::new(NVIDIA_BACKEND_ITEM, nvml_missing()));
    let (journal, config) = (JournalFinding::default(), SamplerConfig::fast(5));
    let system = Arc::new(FakeSystem::default());
    let engine = Engine::start_with(found, BaselineStore::Memory, journal, config, system).unwrap();
    let reason = engine.degraded().expect("degraded");
    let dropped = "nvidia_backend: vendor library not available: nvml.dll";
    assert_eq!(reason, format!("discovery was incomplete ({dropped})"));
    assert!(engine.discovery_lines().contains(&format!("discovery: {dropped}")));
    assert_eq!(engine.errors(), [ItemError::new(NVIDIA_BACKEND_ITEM, nvml_missing())]);
}

#[test]
fn the_lines_name_identity_errors_and_every_gpu_gets_a_baseline_line() {
    let mut partial = gpu("g0", Fake { name: "fake", ..Fake::default() });
    partial.identity_errors.push(ItemError::new("vbios_version", GpuError::DeviceNotFound));
    let unsupported = Fake {
        name: "fake",
        limits_error: Some(GpuError::not_supported("NVML query")),
        ..Fake::default()
    };
    // Another driver, so another baseline key: two GPUs of one model,
    // VBIOS and driver share a baseline.
    let mut other = gpu("g1", unsupported);
    other.identity = identity("g1", 0x10de, "2.0");
    let engine = memory(vec![partial, other]);
    let lines = engine.discovery_lines();
    assert_eq!(lines[0], "GPU g0: backend fake; errors: identity vbios_version: GPU not found");
    let expected = "GPU g1: backend fake; errors: baseline limits: not supported on this \
                    hardware: NVML query";
    assert_eq!(lines[1], expected);
    // "Not on this hardware" is an answer: g1's baseline is complete.
    assert!(lines[3].starts_with("baseline for g1: kept in memory and not stored: this engine"), "{}", lines[3]);
    assert!(lines[2].starts_with("baseline for g0: ") && lines[2].ends_with("; trusted"), "{}", lines[2]);
    assert_eq!(lines[4], "the previous app's journal: none found");
    assert_eq!(lines.len(), 5);
    assert!(lines.iter().all(|line| !line.contains('\n')));
    // An identity error alone does not ask for another discovery.
    assert_eq!(engine.degraded(), None);
}

#[test]
fn the_journal_is_a_note_on_new_baselines_and_a_folder_that_was_not_opened_is_none() {
    let hint = baseline_store::summarise_legacy_journal(Path::new("old.json"), b"[1,2]");
    let journal = JournalFinding { hint: Some(hint.clone()), notes: Vec::new() };
    let engine = start(vec![gpu("g0", Fake::default())], BaselineStore::Memory, journal);
    assert_eq!(engine.legacy_journal().hint, Some(hint.clone()));
    // The baseline the engine hands out shows the note, and is trusted: the
    // journal says what the old app once did, not how the machine is now.
    let baseline = engine.baseline(&GpuId::new("g0")).unwrap();
    assert!(baseline.is_trusted());
    assert!(baseline.modifications.is_empty());
    assert_eq!(baseline.notes, [hint.clone()]);
    assert_eq!(engine.report("t").gpus[0].baseline_trusted, Some(true));
    assert!(baseline_line(&engine).ends_with("; trusted"), "{}", baseline_line(&engine));
    let lines = engine.discovery_lines();
    // The note is named, with its evidence, after the baseline's own line.
    let at = lines.iter().position(|line| line.starts_with("baseline for g0: ")).unwrap();
    let named = format!("baseline for g0: note: {} ({})", hint.description, hint.evidence);
    assert_eq!(lines[at + 1], named);
    assert!(lines[at + 1].contains("proves nothing about the machine as it is now"));
    let expected = "the previous app's journal: old.json (5 bytes, JSON array with 2 entries); \
                    it is a note on the baselines taken from now on and makes none of them \
                    untrusted";
    assert_eq!(lines.last().unwrap(), expected);
    // Every line is one line, with no run of spaces a broken string leaves.
    assert!(lines.iter().all(|line| !line.contains('\n') && !line.contains("  ")), "{lines:?}");

    // Override values that are in the key still make the baseline
    // untrusted, and the journal is a note beside them.
    let found = ExternalModification {
        kind: gt_core::ModificationKind::RomOverridePresent,
        description: "Override values are in this GPU's driver key.".into(),
        evidence: "2 value(s): romOverride00, romOverride01".into(),
    };
    let modified = Fake { modifications: vec![found.clone()], ..Fake::default() };
    let journal = JournalFinding { hint: Some(hint.clone()), notes: Vec::new() };
    let engine = start(vec![gpu("g0", modified)], BaselineStore::Memory, journal);
    let baseline = engine.baseline(&GpuId::new("g0")).unwrap();
    assert!(!baseline.is_trusted());
    assert_eq!(baseline.modifications, [found]);
    assert_eq!(baseline.notes, [hint]);
    assert!(baseline_line(&engine).ends_with("not trusted (1 finding)"));

    // A folder of the old app's name that failed the check was never
    // opened: it is logged and proves nothing.
    let note = "C:\\ProgramData\\NvVoltApp was not opened as the previous app's folder: it is \
                owned by S-1-5-21-1. It proves nothing and is no note on any baseline";
    let journal = JournalFinding { hint: None, notes: vec![note.to_string()] };
    let engine = start(vec![gpu("g0", Fake::default())], BaselineStore::Memory, journal);
    let baseline = engine.baseline(&GpuId::new("g0")).unwrap();
    assert!(baseline.is_trusted() && baseline.notes.is_empty());
    let lines = engine.discovery_lines();
    assert_eq!(lines.last().unwrap(), &format!("the previous app's journal: {note}"));
    assert!(!lines.iter().any(|line| line.contains("none found")));
    assert!(!lines.iter().any(|line| line.contains(": note: ")));
}

#[test]
fn the_engine_reports_its_sampler_and_stops_within_a_limit() {
    let engine = memory(vec![gpu("g0", Fake { name: "fake", ..Fake::default() })]);
    let id = GpuId::new("g0");
    let deadline = Instant::now() + Duration::from_secs(10);
    while engine.latest(&id).is_none() {
        assert!(Instant::now() < deadline, "sampler too slow");
        std::thread::sleep(Duration::from_millis(2));
    }
    let age = engine.last_pass_age().expect("a running sampler has an age");
    assert!(age < Duration::from_secs(10), "{age:?}");
    assert_eq!(engine.sampler_panics(), PassPanics::default());
    time_passes(&engine);
    let began = Instant::now();
    assert!(engine.shutdown_within(Duration::from_secs(5)));
    assert!(began.elapsed() < Duration::from_secs(2));
    // Told to stop: no pass is expected, so there is nothing to call stalled.
    assert_eq!(engine.last_pass_age(), None);
    assert!(engine.shutdown_within(Duration::ZERO), "asking again is harmless");
    // Everything but sampling still answers.
    assert!(engine.baseline(&id).is_some());
}

/// Live smoke test of the direct mode on this machine: real discovery and
/// sampling, the real data folder and the old app's folders, all read-only.
/// Prints what the service would log.
#[test]
#[ignore = "reads this machine's GPUs and data folder (read-only)"]
fn live_read_only_start_prints_the_discovery_lines() {
    let began = Instant::now();
    let engine = Engine::start_read_only(SamplerConfig::default()).unwrap();
    println!("started in {:?}", began.elapsed());
    println!("degraded: {:?}", engine.degraded());
    for line in engine.discovery_lines() {
        println!("{line}");
    }
    for failure in engine.settings_failures() {
        println!("settings: {failure}");
    }
    assert!(engine.shutdown_within(Duration::from_secs(10)));
}
