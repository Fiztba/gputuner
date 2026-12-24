//! Read-only probe of the Intel GPUs: identity, capabilities and three
//! samples each; then the library is closed on another thread and opened
//! again. Prints JSON.

use std::time::Duration;

use gt_core::{GpuBackend, GpuVendor};
use gt_gpu_generic::GenericBackend;
use gt_gpu_intel::{open_all, IntelBackend};
use serde_json::{json, Value};

fn open() -> Result<Vec<IntelBackend>, gt_gpu_generic::GenericError> {
    let mut generic = GenericBackend::open_all()?;
    generic.retain(|backend| backend.adapter().vendor() == GpuVendor::Intel);
    Ok(open_all(generic))
}

fn samples(backend: &IntelBackend, count: u64) -> Vec<Value> {
    let _ = backend.sample(backend.id(), 0);
    let one = |at: u64| {
        std::thread::sleep(Duration::from_secs(1));
        serde_json::to_value(backend.sample(backend.id(), at)).unwrap_or_default()
    };
    (1..=count).map(one).collect()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    for backend in open()? {
        // Read on another thread than the one that opened it, and closed on
        // a third.
        let (backend, read) = std::thread::spawn(move || {
            let read = json!({
                "backend": backend.describe(),
                "identity": backend.identity(),
                "capabilities": backend.capabilities(backend.id()),
                "samples": samples(&backend, 3),
            });
            (backend, read)
        })
        .join()
        .map_err(|_| "a reading panicked")?;
        println!("{}", serde_json::to_string_pretty(&read)?);
        let closed = std::thread::spawn(move || {
            let closed = backend.close_within(Duration::from_secs(3));
            let health = backend.health().degraded_reason().map(str::to_owned);
            json!({ "closed": closed, "health": health, "sample": backend.sample(backend.id(), 9) })
        });
        println!("{}", closed.join().map_err(|_| "the close panicked")?);
    }
    for backend in open()? {
        println!("opened again: {}", json!(samples(&backend, 1)));
    }
    Ok(())
}
