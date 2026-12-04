//! `cpu-cap` through the in-process engine, over the engine's fake backend
//! and a fake power plan that lives in memory and refuses every write. No
//! power plan and no hardware is touched; the data folder is one of this
//! test run's own under the temp directory, and is never created.

use std::path::PathBuf;
use std::sync::Arc;

use gt_core::cpu_cap::{ClassCaps, PlanCaps, EVERY_CLASS_PRESENT};
use gt_core::{CpuInfo, MachineInfo, PowerSource, SystemInfo};
use gt_engine::discovery::Discovery;
use gt_engine::testing::FakeSystem;
use gt_engine::{BaselineStore, Engine, JournalFinding, PowerPlan, SamplerConfig};
use gt_platform::secure_dir::Trust;

use super::*;
use crate::source::Direct;
use crate::tune::tests::NOW;

const PLAN: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";

/// A power plan in memory: one active plan holding `caps` on mains.
struct FakePlan {
    caps: ClassCaps,
}

impl PowerPlan for FakePlan {
    fn active_plan(&self) -> Result<String, String> {
        Ok(PLAN.to_owned())
    }

    fn mains_caps(&self, _: &str) -> Result<PlanCaps, String> {
        Ok(PlanCaps::new(self.caps, EVERY_CLASS_PRESENT))
    }

    fn write_mains_caps(&self, _: &str, _: &PlanCaps) -> Result<(), String> {
        panic!("direct mode must never write the power plan")
    }

    fn nominal_mhz(&self) -> Option<u32> {
        Some(2_400)
    }

    fn core_groups(&self) -> Result<Vec<gt_core::cpu_cap::CoreGroup>, String> {
        Ok(gt_engine::testing::laptop_groups())
    }

    fn top_mhz(&self, _: usize) -> Option<u32> {
        None
    }
}

/// Direct mode with no GPU, over `plan`: an engine that only reads, as the
/// command line starts it.
fn direct(plan: FakePlan) -> Direct {
    let dir: PathBuf =
        std::env::temp_dir().join(format!("gt-cli-cpu-cap-{}-direct", std::process::id()));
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
    let mut engine =
        Engine::read_only_with(discovery, store, journal, config, Arc::new(FakeSystem::default()))
            .unwrap();
    engine.use_power_plan(Arc::new(plan));
    Direct::over(engine, &trust)
}

#[test]
fn direct_mode_shows_what_the_engine_answers_and_sets_no_cap() {
    let mut source = direct(FakePlan { caps: [0, 0, 0] });
    let json: Value =
        serde_json::from_str(&run_at(&mut source, Action::Show, true, NOW).unwrap()).unwrap();
    assert_eq!(json["source"], "direct");
    assert_eq!(json["action"], "show");
    let state = &json["state"];
    // The engine of the command line has no data folder it writes: it
    // answers `unavailable`, with its reason, and nothing applied.
    assert_eq!(state["status"], "unavailable", "{state}");
    assert!(state["reason"].as_str().is_some_and(|reason| !reason.is_empty()), "{state}");
    assert!(state["applied_mhz"].is_null(), "{state}");

    let text = run_at(&mut source, Action::Show, false, NOW).unwrap();
    assert_eq!(text, text::show("direct", state, NOW));
    assert!(text.contains(text::DIRECT_NOTE), "{text}");
    let reason = state["reason"].as_str().unwrap();
    assert!(text.contains(&format!("\n  status: unavailable: {reason}\n")), "{text}");
    assert!(!text.contains("a request may name"), "{text}");

    // Set and clear are refused by the source itself, too: the engine is
    // never asked, and the fake plan's write would panic.
    for action in [Action::Set(2_000), Action::Clear] {
        let refused = run_at(&mut source, action, false, NOW).unwrap_err();
        assert!(matches!(refused, CliError::CpuCapNeedsService(_)), "{refused:?}");
    }
}
