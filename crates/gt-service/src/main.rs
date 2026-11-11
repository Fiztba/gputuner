//! `gputuner-service.exe`: owns all hardware access, samples telemetry in the
//! background, keeps the baseline and serves clients over a named pipe.
//!
//! `--console` runs in the foreground until Ctrl+C. Without arguments the
//! process expects to have been started by the Windows service control manager.

mod pipe_server;
mod scm;

use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use gt_engine::{Engine, SamplerConfig};

/// Name the service is registered under.
pub const SERVICE_NAME: &str = "GPUTuner2Service";

/// Set by Ctrl+C or a service stop request; every loop polls it.
static STOP: std::sync::OnceLock<Arc<AtomicBool>> = std::sync::OnceLock::new();

/// The process-wide stop flag.
pub fn stop_flag() -> Arc<AtomicBool> {
    Arc::clone(STOP.get_or_init(|| Arc::new(AtomicBool::new(false))))
}

/// Starts the engine and serves clients until the stop flag is set.
/// `on_ready` runs once the engine is up, just before clients are accepted.
pub fn serve(on_ready: impl FnOnce()) -> Result<(), String> {
    let engine = Engine::start(SamplerConfig::default())
        .map_err(|e| format!("could not start the engine: {e}"))?;
    let engine = Arc::new(engine);
    on_ready();
    let result = pipe_server::run(Arc::clone(&engine), stop_flag()).map_err(|e| e.to_string());
    // Client threads may still hold the engine for a moment; make them leave.
    stop_flag().store(true, Ordering::Relaxed);
    result
}

fn print_help() {
    let exe = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| r"C:\path\to\gputuner-service.exe".to_owned());
    println!("gputuner-service {} (protocol {})", env!("CARGO_PKG_VERSION"), gt_ipc::PROTOCOL_VERSION);
    println!();
    println!("Usage:");
    println!("  gputuner-service --console   run in the foreground until Ctrl+C");
    println!("  gputuner-service             run under the Windows service control manager");
    println!("  gputuner-service --help      show this text");
    println!();
    println!("Clients connect to {}", gt_ipc::PIPE_NAME);
    println!();
    println!("This program never installs itself. To install it as a service by hand,");
    println!("run these from an elevated prompt:");
    println!("  sc.exe create {SERVICE_NAME} binPath= \"{exe}\" start= auto obj= LocalSystem DisplayName= \"GPUTuner Service\"");
    println!("  sc.exe start {SERVICE_NAME}");
    println!("To remove it again:");
    println!("  sc.exe stop {SERVICE_NAME}");
    println!("  sc.exe delete {SERVICE_NAME}");
}

/// Console control handler: Ctrl+C, Ctrl+Break and window close all stop us.
unsafe extern "system" fn on_console_control(_kind: u32) -> windows::core::BOOL {
    stop_flag().store(true, Ordering::Relaxed);
    true.into()
}

fn run_console() -> ExitCode {
    // SAFETY: the handler is a plain function that lives for the whole
    // process and only touches an atomic flag.
    let hooked = unsafe {
        windows::Win32::System::Console::SetConsoleCtrlHandler(Some(on_console_control), true)
    };
    if let Err(error) = hooked {
        eprintln!("gputuner-service: could not hook Ctrl+C: {error}");
        return ExitCode::from(1);
    }
    println!("gputuner-service {}: starting (read-only milestone).", env!("CARGO_PKG_VERSION"));
    let ready = || println!("Listening on {}. Press Ctrl+C to stop.", gt_ipc::PIPE_NAME);
    match serve(ready) {
        Ok(()) => {
            println!("gputuner-service: stopped.");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("gputuner-service: {message}");
            ExitCode::from(1)
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => scm::run(),
        ["--console"] => run_console(),
        ["--help" | "-h" | "/?"] => {
            print_help();
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("gputuner-service: unrecognised arguments; try --help");
            ExitCode::from(2)
        }
    }
}
