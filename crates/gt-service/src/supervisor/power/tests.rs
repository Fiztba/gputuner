//! The discovery log's line about each GPU's power: the words, and that the
//! supervisor writes it once, after the other discovery lines. The GPUs are
//! on the engine crate's fake backend: nothing here touches hardware.

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use gt_core::{
    GpuError, GpuId, Partial, PlatformPowerReading, PowerLimitSource, PowerPolicyEntry,
    PowerPolicyRole, PowerPolicyUnit, PowerReading,
};

use super::power_line;
use crate::log;
use crate::supervisor::discovery_report;
use crate::supervisor::tests::{fast, Rig};
use crate::testing::{engine_with_gpus, power_gpu, unique_gpu, wait_for};

/// A policy at `index` holding `role`, with made-up values.
fn policy(index: u32, role: PowerPolicyRole, placeholder: bool) -> PowerPolicyEntry {
    PowerPolicyEntry {
        index,
        policy_type: 0,
        unit: PowerPolicyUnit::Milliwatt,
        min_raw: Some(5_000),
        default_raw: Some(150_000),
        max_raw: Some(175_000),
        current_raw: None,
        channel: Some(0),
        monitor_kind: Some(1),
        monitor_id: Some(245),
        role,
        placeholder,
    }
}

/// What the development laptop reported, in outline: 13 policies, three of
/// them with a role, the limit in force from the platform controller. (The
/// positions are made up: the laptop's table has gaps.)
fn laptop() -> PowerReading {
    let roles = [
        (2, PowerPolicyRole::TotalBoardPower),
        (9, PowerPolicyRole::BoardInputCurrent),
        (12, PowerPolicyRole::CoreRail),
    ];
    let policies = (0..13)
        .map(|index| match roles.iter().find(|(at, _)| *at == index) {
            Some((_, role)) => policy(index, *role, false),
            None => policy(index, PowerPolicyRole::Other, index % 2 == 0),
        })
        .collect();
    PowerReading {
        policies,
        platform: Some(PlatformPowerReading {
            envelope_mw: Some(305_000),
            target_mw: Some(175_000),
            target_low_mw: Some(150_000),
            target_high_mw: Some(175_000),
        }),
        limit_mw: Some(175_000),
        limit_source: Some(PowerLimitSource::PlatformController),
        enforced_limit_mw: Some(175_000),
    }
}

#[test]
fn the_line_names_the_limit_its_source_the_budget_and_the_roles() {
    let gpu = GpuId::new("nvidia:2757:0");
    assert_eq!(
        power_line(&gpu, &Partial::complete(laptop())),
        "GPU nvidia:2757:0: power limit in force 175.0 W (platform controller's GPU target); \
         platform budget 305.0 W, GPU target 175.0 W; 13 power policies (roles: \
         total_board_power, board_input_current, core_rail)"
    );

    // No platform controller: no budget. A value that is missing is n/a.
    let mut desktop = laptop();
    desktop.platform = None;
    desktop.limit_mw = Some(250_500);
    desktop.limit_source = Some(PowerLimitSource::Policy);
    desktop.policies.truncate(1);
    desktop.policies[0].role = PowerPolicyRole::Other;
    let mut reading = Partial::complete(desktop);
    reading.push_error("power_monitors", GpuError::other("the driver refused the version"));
    assert_eq!(
        power_line(&gpu, &reading),
        "GPU nvidia:2757:0: power limit in force 250.5 W (total_board_power policy's own \
         limit); 1 power policy (no roles); errors: power_monitors: the driver refused the \
         version"
    );
    let mut half = laptop();
    half.platform = Some(PlatformPowerReading { envelope_mw: None, ..half.platform.unwrap() });
    half.limit_mw = None;
    half.limit_source = None;
    half.policies.clear();
    assert_eq!(
        power_line(&gpu, &Partial::complete(half)),
        "GPU nvidia:2757:0: power limit in force: none could be read; platform budget n/a, GPU \
         target 175.0 W; no power policies"
    );
}

#[test]
fn when_nothing_could_be_read_the_line_says_so_with_the_first_error() {
    let gpu = GpuId::new("g0");
    let mut failed: Partial<PowerReading> =
        Partial::failed("power_policies", GpuError::not_supported("reading the power policies"));
    let first = failed.errors[0].to_string();
    let alone = format!("GPU g0: nothing about power could be read: {first}");
    assert_eq!(power_line(&gpu, &failed), alone);
    failed.push_error("platform_power_budget", GpuError::other("not initialised"));
    failed.push_error("power_limit", GpuError::other("no limit"));
    assert_eq!(
        power_line(&gpu, &failed),
        format!("GPU g0: nothing about power could be read: {first} (and 2 more)")
    );
    assert_eq!(
        power_line(&gpu, &Partial::complete(PowerReading::default())),
        "GPU g0: nothing about power could be read; no error was reported"
    );
}

#[test]
fn the_supervisor_logs_the_line_once_per_gpu_after_the_other_discovery_lines() {
    let (with, without) = (unique_gpu("power-log-with"), unique_gpu("power-log-without"));
    let (a, b) = (with.clone(), without.clone());
    let rig = Rig::start(fast(), move || {
        Ok(engine_with_gpus(vec![
            power_gpu(&a, Some(Partial::complete(laptop()))),
            power_gpu(&b, None),
        ]))
    });
    let logged = |gpu: &str| log::capture::containing(&format!("discovery: GPU {gpu}: "));
    wait_for("the power lines", || logged(&with).len() >= 2 && logged(&without).len() >= 2);
    // Several refreshes of the baselines later, nothing was logged again.
    thread::sleep(Duration::from_millis(300));
    let expected = [
        (&with, power_line(&GpuId::new(with.as_str()), &Partial::complete(laptop()))),
        (
            &without,
            format!("GPU {without}: nothing about power could be read; no error was reported"),
        ),
    ];
    for (gpu, power) in expected {
        let lines = logged(gpu);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].contains(&format!("discovery: GPU {gpu}: backend fake")), "{lines:?}");
        assert!(lines[1].ends_with(&format!(" gputuner-service discovery: {power}")), "{lines:?}");
    }
    // In the report the power lines follow the engine's own lines.
    let engine: Arc<_> = rig.slot.get().unwrap();
    let report = discovery_report(&engine, &["GPU x: power".to_owned()]);
    let at = report.iter().position(|line| line == "discovery: GPU x: power").unwrap();
    assert_eq!(at, engine.discovery_lines().len());
    drop(engine);
    rig.end();
}
