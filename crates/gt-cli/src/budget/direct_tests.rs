//! `budget` through the in-process engine, over the engine's fake backend.
//! No power plan, battery or hardware is touched; the data folder is one of
//! this test run's own under the temp directory, and is never created.

use std::path::PathBuf;
use std::sync::Arc;

use gt_core::{CpuInfo, MachineInfo, PowerSource, SystemInfo};
use gt_engine::discovery::Discovery;
use gt_engine::testing::FakeSystem;
use gt_engine::{BaselineStore, Engine, JournalFinding, SamplerConfig};
use gt_platform::secure_dir::Trust;

use super::watch_tests::{Script, TestWorld, BEGAN};
use super::*;
use crate::source::Direct;

/// Direct mode with no GPU: an engine that only reads, as the command line
/// starts it.
fn direct() -> Direct {
    let dir: PathBuf =
        std::env::temp_dir().join(format!("gt-cli-budget-{}-direct", std::process::id()));
    let trust = Trust::with_current_user().unwrap();
    let cpu = CpuInfo { vendor: None, name: None, physical_cores: None, logical_processors: None };
    let system = SystemInfo {
        machine: MachineInfo::default(),
        cpu,
        power_source: PowerSource::Unknown,
        gpus: Vec::new(),
    };
    let discovery = Discovery { system, gpus: Vec::new(), errors: Vec::new() };
    let store = BaselineStore::Dir { dir, trust: trust.clone() };
    let (journal, config) = (JournalFinding::default(), SamplerConfig::new(5_000));
    let engine =
        Engine::read_only_with(discovery, store, journal, config, Arc::new(FakeSystem::default()))
            .unwrap();
    Direct::over(engine, &trust)
}

fn run(source: &mut Direct, action: Action, json: bool) -> Result<String, CliError> {
    run_in(source, action, json, &mut TestWorld(Script::new()))
}

#[test]
fn direct_mode_shows_what_the_engine_answers() {
    let mut source = direct();
    let printed = run(&mut source, Action::Show, true).unwrap();
    let printed: Value = serde_json::from_str(&printed).unwrap();
    assert_eq!(printed["source"], "direct");
    assert_eq!(printed["action"], "show");
    let state: BudgetState = serde_json::from_value(printed["state"].clone()).unwrap();
    // This engine runs no calibration, and its data folder (never created)
    // holds no numbers.
    assert_eq!(state.calibration, None, "{printed}");
    assert_eq!(state.last_calibration, None, "{printed}");
    assert_eq!((state.reserve, state.cpu_minimum), (None, None), "{printed}");

    let text = run(&mut source, Action::Show, false).unwrap();
    assert_eq!(text, text::show("direct", &state, BEGAN));
    assert!(text.contains(text::DIRECT_NOTE), "{text}");
    assert!(text.contains("\n  calibration under way: none\n"), "{text}");
    assert!(text.contains("'gputuner budget calibrate cpu-minimum'"), "{text}");
}

#[test]
fn direct_mode_refuses_every_change_in_the_source_itself() {
    // The command line refuses them before the engine is started; the
    // source refuses them too, and the engine is never asked.
    let mut source = direct();
    for (action, typed) in [
        (Action::Calibrate { step: CalibrationStep::CpuMinimum, yes: true }, CALIBRATE_CPU),
        (Action::Calibrate { step: CalibrationStep::Reserve, yes: true }, CALIBRATE_RESERVE),
        (Action::Cancel, CANCEL),
        (Action::Reserve(Some(35_000)), RESERVE),
        (Action::Reserve(None), RESERVE),
    ] {
        let refused = if let Action::Calibrate { step, .. } = action {
            let script = Script::new();
            watch::calibrate(&mut source, step, false, &mut TestWorld(script)).unwrap_err()
        } else {
            run(&mut source, action, true).unwrap_err()
        };
        assert!(
            matches!(refused, CliError::BudgetNeedsService(name) if name == typed),
            "{refused:?}"
        );
    }
}

#[test]
fn direct_mode_refuses_the_clamps_changes_and_shows_the_budget_as_the_engine_has_it() {
    let mut source = direct();
    for (action, typed) in [
        (Action::Enable(true), ON),
        (Action::Enable(false), OFF),
        (Action::Limit(Some(300_000)), LIMIT),
        (Action::Limit(None), LIMIT),
    ] {
        for json in [false, true] {
            let refused = run(&mut source, action, json).unwrap_err();
            assert!(
                matches!(refused, CliError::BudgetNeedsService(name) if name == typed),
                "{refused:?}"
            );
        }
    }
    // What the engine answers is shown with the clamp's lines, and nothing
    // in it is made up: its JSON is the engine's state.
    let printed: Value = serde_json::from_str(&run(&mut source, Action::Show, true).unwrap()).unwrap();
    let state: BudgetState = serde_json::from_value(printed["state"].clone()).unwrap();
    let text = run(&mut source, Action::Show, false).unwrap();
    assert_eq!(text, text::show("direct", &state, BEGAN));
    assert!(text.contains("\n  clamp: "), "{text}");
    assert!(text.contains("\n  allowance for the CPU and the GPUs: "), "{text}");
}

#[test]
fn direct_mode_refuses_budget_forget_in_the_source_itself() {
    // The engine has no operation to forget a learned limit, and stores
    // nothing: the service alone forgets it.
    let mut source = direct();
    for json in [false, true] {
        let refused = run(&mut source, Action::Forget, json).unwrap_err();
        assert!(matches!(refused, CliError::BudgetNeedsService(name) if name == FORGET), "{refused:?}");
    }
}
