//! Windows plumbing: device enumeration, registry reads, power source, data
//! directories, ACLs, service control and named pipes.
//!
//! Stub for now. Milestone 1 fills this in; it only ever reads from the
//! machine and writes nothing outside the app's own data directories.

pub use gt_core as core;

/// Name of the machine-state folder under `%ProgramData%` and of the per-user
/// folder under `%LocalAppData%`. The old app owns `GPUTuner` and `NvVoltApp`;
/// this app never writes there.
pub const DATA_DIR_NAME: &str = "GPUTuner2";

/// Named pipe the service listens on.
pub const PIPE_NAME: &str = r"\.\pipe\GPUTuner2.Service";
