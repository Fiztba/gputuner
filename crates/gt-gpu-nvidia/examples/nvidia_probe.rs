//! Prints what the NVIDIA backend can read on this machine, as pretty JSON.
//! Read-only: identity, capabilities, limits, modifications, the V/F curve
//! point count and three samples one second apart.

use std::time::{Duration, Instant};

use gt_core::backend::GpuBackend;
use gt_gpu_nvidia::NvidiaBackend;
use serde_json::{json, to_string_pretty};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let backends = NvidiaBackend::open_all();
    if backends.is_empty() {
        println!("no NVIDIA GPU found");
        return Ok(());
    }
    for b in &backends {
        let id = b.id().clone();
        println!("== {id}");
        println!("backend: {}", to_string_pretty(&b.describe())?);
        println!("health: {:?}", b.health());
        println!("identity: {}", to_string_pretty(&b.identity())?);
        println!("capabilities: {}", to_string_pretty(&b.capabilities(&id))?);
        println!("limits: {}", to_string_pretty(&b.read_limits(&id))?);
        let mods = b.detect_modifications(&id);
        println!("modifications: {}", to_string_pretty(&mods)?);
        let curve = b.read_curve(&id);
        let summary = json!({
            "points": curve.value.as_ref().map(|c| c.len()),
            "editable_points": curve.value.as_ref().map(|c| c.editable_count()),
            "errors": curve.errors,
        });
        println!("curve: {}", to_string_pretty(&summary)?);
        let start = Instant::now();
        for n in 0..3 {
            if n > 0 {
                std::thread::sleep(Duration::from_secs(1));
            }
            let sample = b.sample(&id, start.elapsed().as_millis() as u64);
            println!("sample {}: {}", n + 1, to_string_pretty(&sample)?);
        }
        println!("modification count: {}", mods.value.len());
    }
    Ok(())
}
