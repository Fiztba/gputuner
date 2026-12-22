//! Shows what the graphics driver does to the limits when the machine is
//! plugged in or unplugged: ten times a second it reads what holds the GPU
//! back, once a second the V/F curve's offsets and the other controls, and
//! prints a line whenever one of them has changed.
//!
//! Read-only: get and query calls, and the platform controller's client,
//! which is opened and closed. It writes nothing to the GPU. Ends when the
//! file named as the second argument appears, or after the number of
//! seconds in the first.
//!
//! `cargo run -p gt-gpu-nvidia --example supply_watch -- <seconds> <stop file>`

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gt_core::backend::GpuBackend;
use gt_gpu_nvidia::nvapi::platform::PlatformClient;
use gt_gpu_nvidia::nvapi::power::PolicyMask;
use gt_gpu_nvidia::nvapi::Nvapi;
use gt_gpu_nvidia::nvml::Nvml;
use gt_gpu_nvidia::NvidiaBackend;

/// What was seen, by name; only what changed is printed.
type Seen = BTreeMap<String, String>;

/// `value` in thousandths as a short number with its unit, or `none`.
fn show(value: Option<u32>, unit: &str) -> String {
    value.map_or_else(|| "none".to_owned(), |raw| format!("{} {unit}", f64::from(raw) / 1000.0))
}

fn unix_s() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |since| since.as_secs_f64())
}

/// The offsets of the curve's points, as `lowest to highest over n points`.
fn curve_offsets(backend: &NvidiaBackend) -> String {
    let read = backend.read_curve(backend.id());
    let Some(curve) = read.value.as_ref() else { return format!("unread {:?}", read.errors) };
    let offsets = || curve.points.iter().filter_map(|point| point.delta_khz).map(|khz| khz / 1000);
    match (offsets().min(), offsets().max()) {
        (Some(low), Some(high)) => format!("{low} to {high} MHz over {} points", offsets().count()),
        _ => "no offsets".to_owned(),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let seconds: u64 = args.next().ok_or("the number of seconds is missing")?.parse()?;
    let stop = args.next().ok_or("the stop file is missing")?;

    let backends = NvidiaBackend::open_all();
    let backend = backends.first().ok_or("no NVIDIA GPU found")?;
    let api = Nvapi::load()?;
    let gpus = api.physical_gpus()?;
    let gpu = gpus.first().ok_or("NVAPI lists no GPU")?;
    let nvml = Nvml::load()?;
    let device = nvml.device_by_index(0)?;
    let policies = gpu.power_policy_info()?;
    let asked = PolicyMask::naming(policies.policies.iter().map(|policy| policy.index));
    let controller = if gpus.len() == 1 { PlatformClient::open(&api).ok() } else { None };

    let begun = Instant::now();
    let mut last = Seen::new();
    let mut round = 0u32;
    while begun.elapsed() < Duration::from_secs(seconds) && !Path::new(&stop).exists() {
        let mut now = if round.is_multiple_of(10) { Seen::new() } else { last.clone() };
        match gpu.power_policy_limits(&asked) {
            Ok(limits) => {
                for policy in &policies.policies {
                    let limit = limits.limit_of(policy.index).and_then(|read| read.limit);
                    now.insert(format!("policy {:02}", policy.index), show(limit, ""));
                }
            }
            Err(error) => drop(now.insert("policies".into(), error.to_string())),
        }
        let enforced = device.enforced_power_limit_mw();
        now.insert("enforced".into(), enforced.map_or_else(|e| e.to_string(), |mw| show(Some(mw), "W")));
        if let Some(packet) = controller.as_ref().map(PlatformClient::read) {
            match packet {
                Ok(packet) => {
                    now.insert("envelope".into(), show(packet.envelope_mw, "W"));
                    now.insert("target low".into(), show(packet.target_low_mw, "W"));
                    now.insert("target high".into(), show(packet.target_high_mw, "W"));
                    now.insert("target".into(), show(packet.target_mw, "W"));
                }
                Err(error) => drop(now.insert("controller".into(), error.to_string())),
            }
        }
        if round.is_multiple_of(10) {
            for control in backend.read_controls(backend.id()).value {
                now.insert(format!("control {}", control.id.label()), format!("{:?}", control.current));
            }
            now.insert("curve".into(), curve_offsets(backend));
        }
        let changed: Vec<String> = now
            .iter()
            .filter(|(name, value)| last.get(*name) != Some(value))
            .map(|(name, value)| format!("{name} = {value}"))
            .collect();
        if !changed.is_empty() {
            println!("{:.2} {}", unix_s(), changed.join("; "));
        }
        last = now;
        round += 1;
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}
