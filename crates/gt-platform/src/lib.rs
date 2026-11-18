//! Windows plumbing: device enumeration, registry reads, power source, the
//! app's two folders and their access control, pipe peer checks, process
//! helpers, the event log and SHA-256 hashing.
//!
//! Towards hardware this crate only reads. In the registry it writes one
//! thing: the power-ceiling override's values, `romOverride00` to
//! `romOverride09`, in a display adapter's driver key, created and deleted
//! through [`adapter_registry`] alone, for the NVIDIA backend. Apart from
//! that it writes nothing outside the app's own two folders (see [`dirs`]),
//! and every read and write under them goes through [`secure_dir`].

pub use gt_core as core;

/// Name of the data folder under `\ProgramData` on the Windows volume
/// (machine state: baseline, machine settings, service log). The old app
/// owns `GPUTuner` and `NvVoltApp`; this app never writes there.
pub const DATA_DIR_NAME: &str = "GPUTuner2";

/// Name of the program folder under the Program Files folder, where install
/// puts the two programs.
pub const PROGRAM_DIR_NAME: &str = "GPUTuner2";

/// Name the Windows service is registered under.
pub const SERVICE_NAME: &str = "GPUTuner2Service";

/// Name of the service as Windows shows it.
pub const SERVICE_DISPLAY_NAME: &str = "GPUTuner Service";

/// What the service does, as Windows shows it next to the name.
pub const SERVICE_DESCRIPTION: &str =
    "Reads GPU and battery telemetry for the GPUTuner window and command line.";

/// File name of the service program in the program folder.
pub const SERVICE_EXE_NAME: &str = "gputuner-service.exe";

/// File name of the command line client in the program folder.
pub const CLI_EXE_NAME: &str = "gputuner.exe";

/// File name of the service log in the data folder.
pub const SERVICE_LOG_NAME: &str = "service.log";

/// Named pipe the service listens on.
pub const PIPE_NAME: &str = r"\\.\pipe\GPUTuner2.Service";

pub mod adapter_registry;
pub mod battery;
pub mod devices;
pub mod dirs;
pub mod elevation;
pub mod event_log;
mod file_info;
pub mod hash;
pub mod machine;
pub mod pipe_peer;
pub mod power;
pub mod process;
pub mod secure_dir;
pub mod token;
