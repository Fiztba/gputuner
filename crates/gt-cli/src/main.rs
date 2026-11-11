//! `gputuner.exe`: command line client. Talks to the service, or with `--direct`
//! runs the same engine in-process for read-only commands.
//!
//! Stub for now: it prints a not-implemented line and exits with a non-zero
//! status so nothing mistakes it for a working build.

use std::process::ExitCode;

fn main() -> ExitCode {
    println!(
        "gputuner {}: not implemented yet (protocol version {}).",
        env!("CARGO_PKG_VERSION"),
        gt_ipc::PROTOCOL_VERSION
    );
    ExitCode::from(2)
}
