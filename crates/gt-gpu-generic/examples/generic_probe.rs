//! Read-only probe: identity, capabilities and three samples per adapter.

use std::time::{Duration, Instant};

use gt_core::GpuBackend;
use gt_gpu_generic::GenericBackend;
use serde_json::json;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let backends = GenericBackend::open_all()?;
    let start = Instant::now();
    // Prime the rate counters so the first printed sample is meaningful.
    for b in &backends {
        let _ = b.sample(b.id(), 0);
    }
    let mut samples: Vec<Vec<serde_json::Value>> = vec![Vec::new(); backends.len()];
    for _ in 0..3 {
        std::thread::sleep(Duration::from_secs(1));
        for (i, b) in backends.iter().enumerate() {
            let ms = start.elapsed().as_millis() as u64;
            samples[i].push(serde_json::to_value(b.sample(b.id(), ms))?);
        }
    }
    let report: Vec<_> = backends
        .iter()
        .zip(samples)
        .map(|(b, s)| {
            json!({
                "backend": b.describe(),
                "identity": b.identity(),
                "capabilities": b.capabilities(b.id()),
                "samples": s,
            })
        })
        .collect();
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
