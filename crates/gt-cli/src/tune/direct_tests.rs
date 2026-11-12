//! `tune` through the in-process engine, over the engine's fake backend: a
//! GPU temperature limit that lives in memory. No hardware is touched, and
//! the data folder is one of this test run's own under the temp directory.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gt_core::{CpuInfo, GpuId, MachineInfo, PowerSource, SystemInfo, TuningSource};
use gt_engine::discovery::{DiscoveredGpu, Discovery, Guarded};
use gt_engine::testing::{identity, Fake as FakeBackend, FakeLimit, FakeSystem};
use gt_engine::tuning::{store, Journal, JournalEntry, Phase, JOURNAL_FILE};
use gt_engine::{BaselineStore, Engine, JournalFinding, SamplerConfig};
use gt_platform::secure_dir::{self, Kind, Trust};

use super::tests::{limit, tune, NOW};
use super::*;
use crate::source::Direct;

/// A folder name under the temp directory that belongs to this test run.
/// The folder itself is not created.
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gt-cli-tune-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// The machine's rule plus the account the tests run as.
fn trust() -> Trust {
    Trust::with_current_user().unwrap()
}

/// Direct mode over one GPU, `g0`, whose temperature limit is `limit`, with
/// `dir` as its data folder: an engine that only reads, as the command line
/// starts it.
fn direct(dir: &Path, limit: &FakeLimit) -> Direct {
    let limit = Some(limit.clone());
    let backend = FakeBackend { name: "fake", limit, ..FakeBackend::default() };
    let gpu = DiscoveredGpu {
        identity: identity("g0", 0x10de, "1.0"),
        backend: Guarded::new(Box::new(backend)),
        fallback_reason: None,
        identity_errors: Vec::new(),
    };
    let cpu = CpuInfo { vendor: None, name: None, physical_cores: None, logical_processors: None };
    let system = SystemInfo {
        machine: MachineInfo::default(),
        cpu,
        power_source: PowerSource::Unknown,
        gpus: vec![gpu.identity.clone()],
    };
    let discovery = Discovery { system, gpus: vec![gpu], errors: Vec::new() };
    let store = BaselineStore::Dir { dir: dir.to_path_buf(), trust: trust() };
    let (journal, config) = (JournalFinding::default(), SamplerConfig::new(5_000));
    let system = Arc::new(FakeSystem::default());
    let engine = Engine::read_only_with(discovery, store, journal, config, system).unwrap();
    Direct::over(engine, &trust())
}

fn shown(source: &mut Direct, json: bool) -> String {
    run_at(source, &tune(Action::Show, None), json, NOW).unwrap()
}

#[test]
fn direct_mode_shows_the_control_read_only_and_neither_applies_nor_reverts() {
    let dir = temp_dir("show");
    let hardware = FakeLimit::laptop();
    let mut source = direct(&dir, &hardware);

    let text = shown(&mut source, false);
    assert!(
        text.starts_with("GPUTuner tuning (source: direct)\nThe in-process engine only reads: "),
        "{text}"
    );
    for part in [
        "\nGPU g0 (g0)\n  controls:\n    GPU temperature limit:\n",
        // Shown, and not offered: this engine cannot apply anything.
        "      state: read_only (nothing can be applied here: ",
        "Applying needs the installed service",
        "      now: 87.0 C\n      applied by GPUTuner: nothing\n      range: 75.0 C to 87.0 C\n",
        "      step: 1.0 C\n",
        // No journal in this folder: nothing was ever applied from it.
        "  applied: nothing\n  last incident: none\n",
    ] {
        assert!(text.contains(part), "{part:?} missing from:\n{text}");
    }
    let json: Value = serde_json::from_str(&shown(&mut source, true)).unwrap();
    assert_eq!(json["source"], "direct");
    let control = &json["gpus"][0]["controls"][0];
    assert_eq!(control["id"], "gpu_temp_limit");
    assert_eq!(control["state"], "read_only");
    assert_eq!((&control["min"], &control["max"]), (&json!(75_000), &json!(87_000)));
    assert_eq!(json["gpus"][0]["state"]["status"], "none");
    assert_eq!(json["gpus"][0]["state_error"], Value::Null);

    // The two methods that change hardware are refused by the source
    // itself, whatever they are called with, and the engine is not asked.
    let reads = hardware.reads();
    let values = json!({ "gpu": "g0", "values": { "gpu_temp_limit_mc": 80_000 } });
    for (method, command) in [(Method::Apply, "tune set"), (Method::Revert, "tune revert")] {
        let refused = source.call(method, values.clone()).unwrap_err();
        assert!(matches!(refused, CliError::TuningNeedsService(c) if c == command), "{refused:?}");
    }
    // The commands end the same way.
    for action in [limit(80), Action::Revert] {
        let refused = run_at(&mut source, &tune(action, None), false, NOW).unwrap_err();
        assert!(matches!(refused, CliError::TuningNeedsService(_)), "{refused:?}");
        assert!(refused.to_string().contains("needs the installed GPUTuner service"));
    }
    assert_eq!(hardware.reads(), reads, "the control was not even read");
    assert!(hardware.writes().is_empty(), "{:?}", hardware.writes());
    assert_eq!(hardware.current(), Some(87_000));
    // Nothing was created either: the data folder is still not there.
    drop(source);
    assert!(!dir.exists(), "{}", dir.display());
}

#[test]
fn direct_mode_shows_what_the_journal_holds_and_says_when_it_cannot_be_read() {
    let dir = temp_dir("journal");
    let trust = trust();
    secure_dir::ensure_dir(&dir, &trust, Kind::Data).unwrap();
    // As the service leaves it: 80 C applied where 87 C was.
    let hardware = FakeLimit::laptop();
    hardware.set_current(80_000);
    let mut journal = Journal::default();
    journal.set_entry(JournalEntry {
        gpu: GpuId::new("g0"),
        pci: identity("g0", 0x10de, "1.0").pci,
        phase: Phase::Applied,
        applied: TuningValues { gpu_temp_limit_mc: Some(80_000) },
        before: TuningValues { gpu_temp_limit_mc: Some(87_000) },
        applied_at_unix_s: 1_762_790_401,
        source: TuningSource::Manual,
        boot_session: None,
    });
    store::save_journal(&dir, &trust, &journal).unwrap();

    let mut source = direct(&dir, &hardware);
    let text = shown(&mut source, false);
    for part in [
        "      now: 80.0 C\n      applied by GPUTuner: 80.0 C\n",
        "  applied: GPU temperature limit 80.0 C\n    \
         before GPUTuner's first change: GPU temperature limit 87.0 C\n    \
         since: 2025-11-10 16:00:01 UTC (12 min ago)\n    requested: by hand (manual)\n  \
         last incident: none\n",
    ] {
        assert!(text.contains(part), "{part:?} missing from:\n{text}");
    }
    // Looking put nothing back.
    assert!(hardware.writes().is_empty());
    drop(source);

    // A journal that is there and cannot be used: what is applied is not
    // known, which is said, and never shown as "nothing".
    secure_dir::write_file(&dir, JOURNAL_FILE, &trust, Kind::Data, b"not a journal").unwrap();
    let mut source = direct(&dir, &hardware);
    let text = shown(&mut source, false);
    assert!(text.contains("  applied: n/a ("), "{text}");
    assert!(text.contains(JOURNAL_FILE) && text.contains("cannot be used"), "{text}");
    assert!(!text.contains(": nothing") && !text.contains("last incident"), "{text}");
    // The controls are still read and shown, without a claim about what
    // this app applied.
    assert!(text.contains("      now: 80.0 C\n      applied by GPUTuner: n/a\n"), "{text}");
    let json: Value = serde_json::from_str(&shown(&mut source, true)).unwrap();
    assert_eq!(json["gpus"][0]["state"], Value::Null);
    assert!(json["gpus"][0]["state_error"].as_str().is_some_and(|why| why.contains(JOURNAL_FILE)));
    let refused = source.call(Method::GetTuningState, json!({ "gpu": "g0" })).unwrap_err();
    assert!(matches!(refused, CliError::StateUnknown(_)), "{refused:?}");
    assert!(hardware.writes().is_empty());
    drop(source);
    std::fs::remove_dir_all(&dir).unwrap();
}
