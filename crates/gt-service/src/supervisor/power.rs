//! The discovery log's line about each GPU's power: the power limit in
//! force and where it was read, the platform power budget when there is
//! one, and how many power policies were found with which roles. Beside
//! them, one line on whether the CPU package's draw can be read.
//!
//! The power is read once per discovery, on the discovery's helper thread
//! (so that a driver call that hangs is caught by the discovery limit), and
//! never again for the log: a read costs about two milliseconds, and the
//! platform controller's values move from moment to moment, which would
//! otherwise put a new line in the log at every refresh.

use gt_core::{GpuId, Partial, PowerLimitSource, PowerPolicyRole, PowerReading};
use gt_engine::Engine;

/// One line per GPU of `engine`, without the `discovery: ` prefix, from a
/// fresh read of each. Read-only.
pub(super) fn power_lines(engine: &Engine) -> Vec<String> {
    engine
        .system()
        .gpus
        .iter()
        .filter_map(|gpu| engine.power(&gpu.id).map(|reading| power_line(&gpu.id, &reading)))
        .collect()
}

/// The line, without the `discovery: ` prefix, on whether the CPU package's
/// draw can be read, from what opening its meter came to when the engine
/// started. Pure.
pub(super) fn cpu_power_line(at_start: &Result<(), String>) -> String {
    match at_start {
        Ok(()) => "CPU package's draw: read from Windows' energy meter".to_owned(),
        Err(reason) => format!("CPU package's draw cannot be read: {reason}"),
    }
}

/// Milliwatts as watts with one decimal, for example `175.0 W`.
fn watts(mw: u32) -> String {
    format!("{:.1} W", f64::from(mw) / 1000.0)
}

/// Watts, or `n/a` for a value that is missing.
fn watts_or_na(mw: Option<u32>) -> String {
    mw.map_or_else(|| "n/a".to_owned(), watts)
}

/// Where the power limit in force was read, in words.
fn source_text(source: Option<PowerLimitSource>) -> &'static str {
    match source {
        Some(PowerLimitSource::Management) => "management limit",
        Some(PowerLimitSource::PlatformController) => "platform controller's GPU target",
        Some(PowerLimitSource::Policy) => "total_board_power policy's own limit",
        Some(PowerLimitSource::Enforced) => "limit the driver reports as enforced",
        None => "source not recorded",
    }
}

/// The wire name of a role.
fn role_name(role: PowerPolicyRole) -> &'static str {
    match role {
        PowerPolicyRole::TotalBoardPower => "total_board_power",
        PowerPolicyRole::BoardInputCurrent => "board_input_current",
        PowerPolicyRole::CoreRail => "core_rail",
        PowerPolicyRole::MemoryRail => "memory_rail",
        PowerPolicyRole::Other => "other",
    }
}

/// The policies found, and which roles they hold, in table order.
fn policies_text(reading: &PowerReading) -> String {
    let count = reading.policies.len();
    if count == 0 {
        return "no power policies".to_owned();
    }
    let noun = if count == 1 { "power policy" } else { "power policies" };
    let roles: Vec<&str> = reading
        .policies
        .iter()
        .filter(|policy| policy.role != PowerPolicyRole::Other)
        .map(|policy| role_name(policy.role))
        .collect();
    if roles.is_empty() {
        format!("{count} {noun} (no roles)")
    } else {
        format!("{count} {noun} (roles: {})", roles.join(", "))
    }
}

/// The first error of a reading, and how many more there are.
fn errors_text(reading: &Partial<PowerReading>) -> Option<String> {
    let first = reading.errors.first()?;
    let more = reading.errors.len() - 1;
    Some(match more {
        0 => format!("{first}"),
        _ => format!("{first} (and {more} more)"),
    })
}

/// The line about the power of `gpu`, without the `discovery: ` prefix.
/// Pure.
pub(super) fn power_line(gpu: &GpuId, reading: &Partial<PowerReading>) -> String {
    let power = &reading.value;
    if power.is_empty() {
        return match errors_text(reading) {
            Some(error) => format!("GPU {gpu}: nothing about power could be read: {error}"),
            None => format!("GPU {gpu}: nothing about power could be read; no error was reported"),
        };
    }
    let mut parts = Vec::new();
    parts.push(match power.limit_mw {
        Some(mw) => {
            format!("power limit in force {} ({})", watts(mw), source_text(power.limit_source))
        }
        None => "power limit in force: none could be read".to_owned(),
    });
    if let Some(platform) = &power.platform {
        parts.push(format!(
            "platform budget {}, GPU target {}",
            watts_or_na(platform.envelope_mw),
            watts_or_na(platform.target_mw)
        ));
    }
    parts.push(policies_text(power));
    if let Some(errors) = errors_text(reading) {
        parts.push(format!("errors: {errors}"));
    }
    format!("GPU {gpu}: {}", parts.join("; "))
}

#[cfg(test)]
mod tests;
