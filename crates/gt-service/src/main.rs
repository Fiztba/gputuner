//! `gputuner-service.exe`: owns all hardware access, samples telemetry in the
//! background, keeps the baseline and serves clients over a named pipe.
//!
//! Without arguments the process expects to have been started by the Windows
//! service control manager, as the service `gputuner service install`
//! registers. `--console` runs it in the foreground until Ctrl+C, for
//! development.
//!
//! - `scm`: the service control manager side: states and control requests.
//! - `serve`: one run, from claiming the pipe to the bounded stop.
//! - `supervisor`: hardware discovery in the background; `slot`: where
//!   sessions find the engine in use; `watchdog`: the watch over the
//!   sampler.
//! - `pipe_server`: the pipe, its clients and what each method answers;
//!   `access`: which client may call what.
//! - `stop`: why and when the service stops; `exit`: its exit codes.
//! - `log`: the one log.

mod access;
mod exit;
mod log;
mod pipe_server;
mod scm;
mod serve;
mod slot;
mod stop;
mod supervisor;
#[cfg(test)]
mod testing;
mod watchdog;

use std::io::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::process::ExitCode;
use std::sync::{Arc, OnceLock};

use windows::Win32::System::LibraryLoader::{
    SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32,
};

use crate::exit::ServiceExit;
use crate::serve::Service;
use crate::stop::{Outcome, Stop};

/// The stop state of this process; set by Ctrl+C or a service stop request.
static STOP: OnceLock<Arc<Stop>> = OnceLock::new();

/// The process-wide stop state.
pub fn process_stop() -> Arc<Stop> {
    Arc::clone(STOP.get_or_init(Stop::new))
}

/// Limits where Windows looks for a DLL that is loaded by name, from now on
/// and for the whole process, to the system directory. Neither the folder
/// of the program, nor the current directory, nor `PATH` is searched, so a
/// file planted there is never loaded into the service.
///
/// Microsoft Learn, `SetDefaultDllDirectories`:
/// <https://learn.microsoft.com/en-us/windows/win32/api/libloaderapi/nf-libloaderapi-setdefaultdlldirectories>
fn restrict_dll_search() -> windows::core::Result<()> {
    // SAFETY: a plain call with a constant flag; it changes only the DLL
    // search order of this process.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) }
}

/// Logs that the DLL search could not be restricted. The service runs on:
/// the vendor libraries are loaded by full path from the system directory
/// with the same restriction on each call, so this is one safeguard of two.
fn note_dll_search(restricted: &windows::core::Result<()>) {
    if let Err(error) = restricted {
        log::line(&format!(
            "the DLL search of this process could not be limited to the system directory: {error}"
        ));
    }
}

/// Runs the real service on the calling thread until it stops, and says how
/// the caller must finish. `on_ready` runs once the service owns its pipe.
/// A panic on this thread ends the run like any other failure; its message
/// and location were logged by the panic hook.
pub fn run_service(on_ready: impl FnOnce()) -> Outcome {
    let stop = process_stop();
    let run = || serve::serve(Service::real(Arc::clone(&stop)), on_ready);
    catch_unwind(AssertUnwindSafe(run)).unwrap_or_else(|_| {
        let outcome = Outcome::after_panic(stop.was_requested());
        let text = format!(
            "the thread that runs the service panicked (the panic is logged above); stopped: \
             exit code {}; the process is ended",
            exit::describe(outcome.reported())
        );
        if outcome.reported().is_some() {
            log::fatal(&text);
        } else {
            log::line(&text);
        }
        outcome
    })
}

fn print_help() {
    println!(
        "gputuner-service {} (protocol {})",
        env!("CARGO_PKG_VERSION"),
        gt_ipc::PROTOCOL_VERSION
    );
    println!();
    println!("Usage:");
    println!("  gputuner-service             run under the Windows service control manager");
    println!("  gputuner-service --console   run in the foreground until Ctrl+C (for development)");
    println!("  gputuner-service --help      show this text");
    println!();
    println!("Clients connect to {}", gt_ipc::PIPE_NAME);
    println!();
    println!("To install the service, run `gputuner service install` from an administrator");
    println!("terminal. This program never installs itself.");
}

/// Console control handler: Ctrl+C, Ctrl+Break and window close all stop us.
unsafe extern "system" fn on_console_control(_kind: u32) -> windows::core::BOOL {
    process_stop().request();
    true.into()
}

/// What to tell the person at the console when the pipe name was held.
const PIPE_HELD_HELP: &str = "gputuner-service: another GPUTuner service already owns the pipe. \
    If it is the installed service, stop it with `gputuner service stop` from an administrator \
    terminal, then start this one again.";

/// Says something to the person at the console. Unlike `println!` it does
/// not panic when standard output cannot be written (a closed pipe): the
/// service must not stop because nobody reads what it prints.
fn say(text: &str) {
    let _ = writeln!(std::io::stdout().lock(), "{text}");
}

fn run_console() -> ExitCode {
    // SAFETY: the handler is a plain function that lives for the whole
    // process and only touches atomic flags.
    let hooked = unsafe {
        windows::Win32::System::Console::SetConsoleCtrlHandler(Some(on_console_control), true)
    };
    if let Err(error) = hooked {
        eprintln!("gputuner-service: could not hook Ctrl+C: {error}");
        return ExitCode::from(1);
    }
    say(&format!(
        "gputuner-service {}: console mode, for development. Press Ctrl+C to stop.",
        env!("CARGO_PKG_VERSION")
    ));
    let outcome = run_service(|| say(&format!("Listening on {}.", gt_ipc::PIPE_NAME)));
    if outcome.reported() == Some(ServiceExit::PipeNameHeld) {
        let _ = writeln!(std::io::stderr().lock(), "{PIPE_HELD_HELP}");
    }
    let exit_code = outcome.exit_code();
    if outcome.abandon {
        // Threads may be stuck in calls that cannot be cancelled.
        gt_platform::process::terminate_current_process(exit_code);
    }
    ExitCode::from(u8::try_from(exit_code).unwrap_or(1))
}

fn main() -> ExitCode {
    // First thing, before anything can load a library.
    let restricted = restrict_dll_search();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => {
            log::install_panic_hook();
            note_dll_search(&restricted);
            scm::run()
        }
        ["--console"] => {
            log::also_to_standard_error();
            log::install_panic_hook();
            note_dll_search(&restricted);
            run_console()
        }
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
