//! Closes the NVIDIA libraries as the service does when the graphics
//! adapter is about to restart, and opens them again:
//!
//! ```text
//! cargo run -p gt-gpu-nvidia --example close_reopen
//! ```
//!
//! It discovers the NVIDIA GPUs and prints one telemetry sample and the
//! power reading of each, closes the libraries with a limit of three
//! seconds, shows that a sample and a power reading now answer that the
//! adapter is restarting and that the backend is degraded, then discovers
//! again (new backends) and prints a sample and the power reading once
//! more. After each step it says whether the two libraries are loaded in
//! the process.
//!
//! Read-only. It sets nothing: no control, no platform controller value,
//! nothing in the registry. Loading the libraries, opening the platform
//! controller's client and closing them change nothing on the GPU. It does
//! not restart the adapter.

use std::process::ExitCode;
use std::time::{Duration, Instant};

use gt_core::backend::{GpuBackend, ItemError};
use gt_core::power_policy::PowerReading;
use gt_core::telemetry::TelemetrySample;
use gt_gpu_nvidia::NvidiaBackend;
use windows::core::PCWSTR;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;

/// Whether this process still has the library `name` loaded. Asks
/// Windows about the process alone; nothing is loaded.
fn loaded(name: &str) -> bool {
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the
    // call. The handle returned is not kept and its count is not changed.
    unsafe { GetModuleHandleW(PCWSTR(wide.as_ptr())) }.is_ok()
}

fn print_loaded() {
    let (nvml, nvapi) = (loaded("nvml.dll"), loaded("nvapi64.dll"));
    println!("  nvml.dll loaded: {nvml}, nvapi64.dll loaded: {nvapi}");
}

/// Milliwatts as watts, or a dash.
fn watts(mw: Option<u32>) -> String {
    mw.map_or("-".into(), |mw| format!("{:.1} W", f64::from(mw) / 1000.0))
}

fn print_errors(errors: &[ItemError]) {
    for error in errors {
        println!("      could not read {error}");
    }
}

fn print_sample(sample: &TelemetrySample, errors: &[ItemError]) {
    let celsius = |mc: i32| format!("{:.1} C", f64::from(mc) / 1000.0);
    let temp = sample.core_temp_mc.map_or("-".into(), celsius);
    println!(
        "    sample: power {}, power limit {}, core temperature {temp}",
        watts(sample.power_mw),
        watts(sample.power_limit_mw),
    );
    print_errors(errors);
}

fn print_power(power: &PowerReading, errors: &[ItemError]) {
    let platform = power.platform.as_ref();
    println!(
        "    power: limit in force {} ({:?}), enforced {}, {} policies, \
         platform envelope {}, target {}",
        watts(power.limit_mw),
        power.limit_source,
        watts(power.enforced_limit_mw),
        power.policies.len(),
        watts(platform.and_then(|p| p.envelope_mw)),
        watts(platform.and_then(|p| p.target_mw)),
    );
    print_errors(errors);
}

/// Prints a sample and the power reading of every backend.
fn print_all(backends: &[NvidiaBackend]) {
    for b in backends {
        println!("  {}: {:?}", b.id(), b.health());
        let sample = b.sample(b.id(), 0);
        print_sample(&sample.value, &sample.errors);
        let power = b.read_power(b.id());
        print_power(&power.value, &power.errors);
    }
}

fn main() -> ExitCode {
    println!("discovery:");
    let backends = NvidiaBackend::open_all();
    if backends.is_empty() {
        println!("  no NVIDIA GPU was found");
        return ExitCode::FAILURE;
    }
    print_all(&backends);
    print_loaded();

    let started = Instant::now();
    let closed = backends[0].close_within(Duration::from_secs(3));
    println!("\nclose within 3 s: {closed}, after {:?}", started.elapsed());
    if !closed {
        println!("  a call in flight did not end in time");
        return ExitCode::FAILURE;
    }
    println!("closed:");
    print_all(&backends);
    print_loaded();
    drop(backends);

    println!("\ndiscovery again:");
    let again = NvidiaBackend::open_all();
    if again.is_empty() {
        println!("  no NVIDIA GPU was found again");
        return ExitCode::FAILURE;
    }
    print_all(&again);
    print_loaded();
    ExitCode::SUCCESS
}
