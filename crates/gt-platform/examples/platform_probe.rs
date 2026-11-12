//! Prints everything gt-platform can read from this machine as pretty JSON.
//! Read-only: it writes nothing but its own standard output.

use serde_json::{json, Value};

fn adapters() -> Value {
    match gt_platform::devices::enumerate_display_adapters() {
        Ok(list) => list
            .iter()
            .map(|a| {
                json!({
                    "instance_id": a.instance_id,
                    "pci": a.pci,
                    "bus": a.bus,
                    "description": a.description,
                    "driver_version": a.driver_version,
                    "driver_date": a.driver_date,
                })
            })
            .collect(),
        Err(error) => json!({ "error": error.to_string() }),
    }
}

/// The battery state as Windows returned it and the system sample decoded
/// from it. The timestamp is 0: the probe has no sampler clock.
fn battery() -> Value {
    let raw = gt_platform::battery::read_battery_state();
    json!({
        "raw": raw.map(|r| {
            json!({
                "ac_online": r.ac_online,
                "battery_present": r.battery_present,
                "charging": r.charging,
                "discharging": r.discharging,
                "max_capacity": r.max_capacity,
                "remaining_capacity": r.remaining_capacity,
                "rate": r.rate,
            })
        }),
        "system_sample": gt_platform::battery::system_sample(0),
    })
}

fn current_process_token() -> Value {
    match gt_platform::token::current_process_token_facts() {
        Ok(facts) => json!({
            "is_system": facts.is_system,
            "user_sid": facts.user_sid,
            "in_administrators_group": facts.in_administrators_group,
            "is_elevated": facts.is_elevated,
        }),
        Err(error) => json!({ "error": error.to_string() }),
    }
}

/// A folder path, or why it could not be given.
fn path_or_error<T: serde::Serialize>(found: Result<T, gt_platform::dirs::DirsError>) -> Value {
    match found {
        Ok(path) => json!(path),
        Err(error) => json!({ "error": error.to_string() }),
    }
}

/// Whether a folder passes the trust check for the machine rule, in words.
fn trust_state(dir: &Result<std::path::PathBuf, gt_platform::dirs::DirsError>) -> Value {
    use gt_platform::secure_dir::{check_dir, Trust};
    match dir {
        Ok(path) => match check_dir(path, &Trust::machine()) {
            Ok(()) => json!("trusted"),
            Err(missing) if missing.is_not_found() => json!("not there"),
            Err(refused) => json!(format!("not trusted: {refused}")),
        },
        Err(_) => Value::Null,
    }
}

/// The app's folders and the old app's, and whether the app's own pass the
/// trust check. Nothing is created.
fn dirs() -> Value {
    let machine = gt_platform::dirs::machine_data_dir();
    let program = gt_platform::dirs::program_dir();
    json!({
        "machine_state": trust_state(&machine),
        "machine": path_or_error(machine),
        "program_state": trust_state(&program),
        "program": path_or_error(program),
        "legacy_read_only": path_or_error(gt_platform::dirs::legacy_data_dirs()),
    })
}

fn main() {
    let report = json!({
        "battery": battery(),
        "current_process_token": current_process_token(),
        "machine": gt_platform::machine::machine_info(),
        "cpu": gt_platform::machine::cpu_info(),
        "power_source": gt_platform::power::power_source(),
        "battery_percent": gt_platform::power::battery_percent(),
        "elevated": gt_platform::elevation::is_elevated(),
        "dirs": dirs(),
        "pipe_name": gt_platform::PIPE_NAME,
        "service_name": gt_platform::SERVICE_NAME,
        "process_id": gt_platform::process::current_process_id(),
        "display_adapters": adapters(),
    });
    match serde_json::to_string_pretty(&report) {
        Ok(text) => println!("{text}"),
        Err(error) => eprintln!("could not format the report: {error}"),
    }
}
