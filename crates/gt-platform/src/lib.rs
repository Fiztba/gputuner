//! Windows plumbing: device enumeration, registry reads, power source, the
//! CPU package's draw from Windows' energy meter (read-only), the
//! app's two folders and their access control, pipe peer checks, process
//! helpers, the event log and SHA-256 hashing.
//!
//! Towards hardware this crate reads, with one exception: **it restarts a
//! display adapter's device** through [`adapter_restart`], for the
//! service's reload of the driver under the power-ceiling override. No test
//! calls it with an id that could pass its check, and a test build cannot
//! reach the class installer at all.
//!
//! In the registry it writes three things, and no test that runs by default
//! calls any function that does:
//!
//! - The power-ceiling override's values in a display adapter's driver key:
//!   `romOverride00` to `romOverride09` created and deleted through
//!   [`adapter_registry`], for the NVIDIA backend; and `romOverride` values
//!   (this app's or another tool's) deleted through [`class_key`], for the
//!   engine's offline removal and removal in Safe Mode and for the command
//!   line's offline removal and uninstall.
//! - The service's Safe Mode registration, a key named after the service
//!   under `SafeBoot\Minimal` and `SafeBoot\Network`, created and deleted
//!   through [`safe_mode`], for the command line's `service install` and
//!   `service uninstall`.
//! - The app's entry under Windows' "Installed apps", a key under
//!   `SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall`, written and
//!   deleted through [`installed_apps`], for the same two actions. Its
//!   functions take the root key and the key's path as parameters; the one
//!   test that writes is ignored and writes under `HKEY_CURRENT_USER` only.
//!
//! In the power plans it writes one thing, and no test can reach the calls
//! that do: the mains value of "Maximum processor frequency" for each
//! efficiency class of the cores, in the plan it is given, through
//! [`power_plan`], for the engine's cap on the processor's frequency; that
//! plan is made active again when it is the active one, which is how
//! Windows takes the values.
//!
//! It reads how busy the logical processors are through
//! [`processor_busy`] (read-only), and it lowers the priority of the thread
//! that asks, and exempts it from power throttling, through
//! [`thread_priority`], for the load the service makes while it calibrates
//! the adapter power budget; that thread is the only one changed.
//!
//! It listens to Windows' notifications about display adapters through
//! [`adapter_watch`], holding each adapter's display interface open with no
//! access rights; that changes nothing and never refuses a removal. It
//! reads whether a device is switched on from the configuration manager's
//! record through [`device_power`] (read-only; the device is not asked).
//!
//! Apart from that it writes nothing outside the app's own two folders (see
//! [`dirs`]), and every read and write under them goes through
//! [`secure_dir`].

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

/// How the argument begins with which an update starts the service: what
/// follows is the process id of the service it has stopped, whose applied
/// values the new one takes over.
pub const REPLACES_ARGUMENT: &str = "--replaces=";

/// Name of the service as Windows shows it.
pub const SERVICE_DISPLAY_NAME: &str = "GPUTuner Service";

/// What the service does, as Windows shows it next to the name.
pub const SERVICE_DESCRIPTION: &str =
    "Reads GPU and battery telemetry for the GPUTuner window and command line.";

/// File name of the service program in the program folder.
pub const SERVICE_EXE_NAME: &str = "gputuner-service.exe";

/// File name of the command line client in the program folder.
pub const CLI_EXE_NAME: &str = "gputuner.exe";

/// File name of the remove program in the program folder: the one Windows
/// starts from "Installed apps". It asks for administrator rights, shows a
/// dialog and starts `gputuner.exe service uninstall --at-restart`. Every
/// build holds it, as it holds the command line program ("The setup's
/// second slice" in docs/ARCHITECTURE.md).
pub const REMOVE_EXE_NAME: &str = "gputuner-remove.exe";

/// File name of the load in the program folder: what keeps a GPU busy with
/// work whose answers are known while a tune is tested. The command line
/// starts it from its own folder. Every build holds it.
pub const LOAD_EXE_NAME: &str = "gputuner-load.exe";

/// File name of the program in the background, in the program folder: the
/// small window with the frame rate and the readings, shown over a game, and
/// the icon with the profiles' shortcuts ("Milestone 5: the overlay" and
/// "The tray icon and profile shortcuts" in docs/ARCHITECTURE.md). The
/// window starts it, and Windows does at sign-in while either is switched
/// on. Every build holds it.
pub const OVERLAY_EXE_NAME: &str = "gputuner-overlay.exe";

/// The name of the value under the user's
/// `Software\Microsoft\Windows\CurrentVersion\Run` that starts that
/// program at sign-in. The window writes it and takes it away
/// (`OverlayProgram.cs` holds the same name), and uninstall takes away the
/// one of the user who runs it.
pub const OVERLAY_RUN_VALUE: &str = "GPUTuner overlay";

/// The name under which the app is listed in Windows' "Installed apps", and
/// its product name in the programs' version resources.
pub const PRODUCT_NAME: &str = "GPUTuner";

/// The publisher Windows shows for the app (owner, 2026-12-06).
pub const PUBLISHER: &str = "Fiztba";

/// The file name of the shortcut install writes into the Start menu's
/// programs folder for all users (`dirs::common_start_menu_programs`).
pub const START_MENU_SHORTCUT_NAME: &str = "GPUTuner.lnk";

/// How a line of `gputuner service install` or `uninstall` begins when it
/// reports something that did not go as intended while the action as a
/// whole went on ("Quiet success" in docs/ARCHITECTURE.md). The setup and
/// the remove program show these lines, and only these, on a page that
/// reports success. A warning is the line that begins so and the lines
/// directly after it that begin with two spaces.
pub const WARNING_PREFIX: &str = "Warning: ";

/// The name of the app's key under
/// `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall`.
pub const INSTALLED_APPS_KEY_NAME: &str = "GPUTuner2";

/// File name of the window in the program folder. The window's own build
/// names its one published file `GPUTuner.exe`, which Windows' file names
/// do not tell from [`CLI_EXE_NAME`]; whoever prepares a build copies it
/// under this name into the folder with the other two programs. A build
/// may come without it.
pub const WINDOW_EXE_NAME: &str = "gputuner-window.exe";

/// File names of the window's libraries, in lower case: the native
/// libraries .NET leaves beside a window that carries its runtime (its
/// publish with .NET 10.0, read on 2026-12-06; .NET 8 left the same five).
/// They lie beside the window in the program folder and follow it through
/// stage, install and uninstall. A build's window comes with all of them
/// or, when it needs the machine's own runtime, with none.
pub const WINDOW_LIBRARY_NAMES: [&str; 5] = [
    "d3dcompiler_47_cor3.dll",
    "penimc_cor3.dll",
    "presentationnative_cor3.dll",
    "vcruntime140_cor3.dll",
    "wpfgfx_cor3.dll",
];

/// File name of the app's license in the program folder, in lower case.
/// Install writes it, and the notices, from texts the command line program
/// holds.
pub const LICENSE_NAME: &str = "license.txt";

/// File name of the notices of what the app comes with, in lower case.
pub const NOTICES_NAME: &str = "third-party-notices.txt";

/// File name of the service log in the data folder.
pub const SERVICE_LOG_NAME: &str = "service.log";

/// Named pipe the service listens on.
pub const PIPE_NAME: &str = r"\\.\pipe\GPUTuner2.Service";

pub mod adapter_registry;
pub mod adapter_restart;
pub mod adapter_watch;
pub mod battery;
pub mod battery_voltage;
pub mod class_key;
pub mod core_groups;
pub mod core_speed;
pub mod device_power;
pub mod devices;
pub mod dirs;
pub mod elevation;
pub mod energy_meter;
pub mod event_log;
mod file_info;
pub mod front;
pub mod hash;
pub mod installed_apps;
pub mod machine;
pub mod pipe_peer;
pub mod power_plan;
pub mod power;
pub mod present_trace;
pub mod process;
pub mod processor_busy;
pub mod safe_mode;
pub mod secure_dir;
pub mod thread_priority;
pub mod token;

pub use class_key::{
    class_key_adapters, delete_class_key_override_value, is_nvidia, ClassKeyAdapter,
};
pub use safe_mode::{
    is_safe_mode, register_for_safe_mode, registered_for_safe_mode, unregister_for_safe_mode,
};
