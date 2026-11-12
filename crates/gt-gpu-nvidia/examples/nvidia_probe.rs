//! Prints what the NVIDIA backend can read on this machine, as pretty JSON.
//! Read-only: identity, capabilities, limits, controls, modifications, the
//! V/F curve point count, three samples one second apart, and the raw
//! thermal policy limit buffer of each GPU. Nothing is written: the call
//! that sets the temperature limit is never made here.

use std::time::{Duration, Instant};

use gt_core::backend::GpuBackend;
use gt_gpu_nvidia::nvapi::tuning::policy_limit_to_send;
use gt_gpu_nvidia::nvapi::Nvapi;
use gt_gpu_nvidia::NvidiaBackend;
use serde_json::{json, to_string_pretty};

/// Bytes as two-digit hexadecimal numbers, sixteen to a line.
fn hex(bytes: &[u8]) -> String {
    let line = |chunk: &[u8]| chunk.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ");
    bytes.chunks(16).map(line).collect::<Vec<_>>().join("\n  ")
}

/// Prints each GPU's thermal policy limit buffer exactly as the driver
/// returns it, and checks, without calling anything, that a write of the
/// limit that is already there would send those same bytes back.
fn print_limit_buffers() {
    let api = match Nvapi::load() {
        Ok(api) => api,
        Err(e) => return println!("thermal policy limit buffer: NVAPI did not load ({e})"),
    };
    let gpus = match api.physical_gpus() {
        Ok(gpus) => gpus,
        Err(e) => return println!("thermal policy limit buffer: no GPU handles ({e})"),
    };
    for (index, gpu) in gpus.iter().enumerate() {
        let read = match gpu.thermal_policy_limit_buffer() {
            Ok(read) => read,
            Err(e) => {
                println!("thermal policy limit buffer of NVAPI GPU {index}: not readable ({e})");
                continue;
            }
        };
        println!("thermal policy limit buffer of NVAPI GPU {index} (as read):\n  {}", hex(&read));
        match gpu.thermal_policy_limit_mc().and_then(|now| policy_limit_to_send(&read, now)) {
            Ok(send) => println!(
                "  a write of the limit that is there would send {} (nothing was sent)",
                if send == read { "these bytes unchanged" } else { "DIFFERENT bytes" }
            ),
            Err(e) => println!("  the buffer to send cannot be built ({e}); nothing was sent"),
        }
        println!("  the driver offers the set call: {}", gpu.can_set_thermal_policy_limit());
    }
}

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
        println!("controls: {}", to_string_pretty(&b.read_controls(&id))?);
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
    print_limit_buffers();
    Ok(())
}
