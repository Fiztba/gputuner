//! `gputuner-service.exe`: owns all hardware access, samples telemetry in the
//! background, keeps the baseline and serves clients over a named pipe.
//!
//! Stub for now: it prints a not-implemented line and exits with a non-zero
//! status so nothing mistakes it for a working build.

use std::process::ExitCode;

fn main() -> ExitCode {
    println!(
        "gputuner-service {}: not implemented yet (protocol version {}).",
        env!("CARGO_PKG_VERSION"),
        gt_ipc::PROTOCOL_VERSION
    );
    ExitCode::from(2)
}
