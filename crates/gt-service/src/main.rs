//! `gputuner-service.exe`: owns all hardware access, samples telemetry in the
//! background, keeps the baseline, applies tuning values for clients that
//! may ask for it, and serves clients over a named pipe.
//!
//! Without arguments the process expects to have been started by the Windows
//! service control manager, as the service `gputuner service install`
//! registers. `--console` runs it in the foreground until Ctrl+C, for
//! development. `service uninstall`, with that action's options, runs the
//! uninstall of `gputuner.exe` from the same code: the remove program starts
//! it when `gputuner.exe` is gone.
//!
//! - `scm`: the service control manager side: states and control requests.
//! - `serve`: one run, from claiming the pipe to the bounded stop.
//! - `supervisor`: hardware discovery in the background, the recovery of
//!   what a previous run left applied, and the start-up apply; `slot`: where
//!   sessions find the engine in use, and the gate for changes to hardware;
//!   `watchdog`: the watch over the sampler.
//! - `applied`: the watch over what is applied, the settling of a start-up
//!   apply after its two minutes, and putting back what is applied when the
//!   service stops.
//! - `pipe_server`: the pipe, its clients and what each method answers;
//!   `access`: which client may call what.
//! - `safe_mode`: the run in Safe Mode, which deletes this app's override
//!   values and applies nothing.
//! - `left_behind`: the service whose other programs were deleted, which
//!   removes itself.
//! - `stop`: why and when the service stops; `exit`: its exit codes.
//! - `log`: the one log.
//!
//! Every write to hardware goes through the engine, on four occasions and
//! no other: a client that holds `tune` asks for it (`apply`, with values
//! or with a stored profile, and `revert`); at start, what a previous run
//! left applied is put back; at start, once per run of Windows and behind
//! the boot guard, the kept profile marked "apply at start" is applied; and
//! when the service stops, what is applied is put back (not at a Windows
//! shutdown). In Safe Mode none of these is made: the service deletes this
//! app's override values from the registry at its start and changes
//! nothing else (`safe_mode`).
//!
//! The power plan is written through the engine as well: the mains cap on
//! the processor's frequency, when a client that holds `tune` asks for it
//! (`set_cpu_cap`, `clear_cpu_cap`), when the watch finds that the active
//! plan changed or that somebody else replaced the value, when a start
//! finds a cap a previous run left, and when the service stops, at a
//! Windows shutdown too (`applied`). In Safe Mode none of these is made.

mod access;
mod adapters;
mod applied;
mod device_status;
mod exit;
mod frames;
mod idle;
mod left_behind;
mod log;
mod pipe_server;
mod safe_mode;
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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_SHUTDOWN_EVENT};
use windows::Win32::System::LibraryLoader::{
    SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32,
};

use crate::exit::ServiceExit;
use crate::safe_mode::{Registration, SafeMode, WindowsRegistration};
use crate::serve::{Service, WithoutPipe};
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
/// the caller must finish. `on_ready` runs once the claim of the pipe name
/// has come to something (see [`serve::serve_in`]); `without_pipe` says
/// whether the run goes on when the name could not be claimed, which is so
/// for the installed service alone, and it alone looks after its
/// registration for Safe Mode. `replaces` is the process of the service an
/// update has just stopped. A panic on
/// this thread ends the run like any other failure; its message and
/// location were logged by the panic hook.
pub fn run_service(
    on_ready: impl FnOnce(),
    without_pipe: WithoutPipe,
    replaces: Option<u32>,
) -> Outcome {
    let stop = process_stop();
    // Decided once, at the start of the run: in Safe Mode the service
    // removes the override and applies nothing (`safe_mode`).
    let safe_mode = gt_platform::is_safe_mode().then(SafeMode::real);
    let installed = without_pipe == WithoutPipe::CarryOn;
    let service = || Service {
        without_pipe,
        registration: installed.then(|| Box::new(WindowsRegistration) as Box<dyn Registration>),
        ..Service::real(Arc::clone(&stop), replaces)
    };
    frames::end_left_behind();
    if installed && safe_mode.is_none() {
        left_behind::spawn(Arc::clone(&stop));
    }
    let run = || serve::serve_in(service(), safe_mode, on_ready);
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
    println!("terminal. This program never installs itself. `service uninstall` removes the");
    println!("service and the programs, as `gputuner service uninstall` does.");
}

/// Set once a console run of the service has ended, for a console control
/// handler that waits for it.
static CONSOLE_RUN_ENDED: AtomicBool = AtomicBool::new(false);

/// The longest a console control handler waits for the service to wind
/// down. Only a safety net: Windows gives such a handler a limited time
/// (about five seconds for a closed console, unless configured otherwise)
/// and then ends the process whatever the handler is doing.
const CONSOLE_WIND_DOWN_WAIT: Duration = Duration::from_secs(30);

/// What a console control signal means for the service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ConsoleSignal {
    /// Windows is shutting down: the service writes nothing to hardware on
    /// its way down.
    shutdown: bool,
    /// Windows ends the process as soon as the handler returns, so the
    /// handler has to wait for the service to wind down first.
    ends_process: bool,
}

/// Reads a console control signal. Pure.
///
/// Ctrl+C and Ctrl+Break only ask the program to stop, and it goes on
/// running after the handler has returned. A closed console window, a
/// logoff and a shutdown are different: Windows ends the process when the
/// handler returns. A logoff is treated as an ordinary stop, which puts
/// back what was applied; only the shutdown signal says that Windows itself
/// is going down. A signal this program does not know is treated like a
/// closed console.
///
/// Microsoft Learn, `HandlerRoutine`:
/// <https://learn.microsoft.com/en-us/windows/console/handlerroutine>
fn console_signal(kind: u32) -> ConsoleSignal {
    match kind {
        CTRL_C_EVENT | CTRL_BREAK_EVENT => ConsoleSignal { shutdown: false, ends_process: false },
        CTRL_SHUTDOWN_EVENT => ConsoleSignal { shutdown: true, ends_process: true },
        _ => ConsoleSignal { shutdown: false, ends_process: true },
    }
}

/// Console control handler: every signal stops the service. For a signal
/// after which Windows ends the process, the handler returns only once the
/// service has wound down (or the wait is over), so that the stop is not
/// cut short: what was applied is put back first.
unsafe extern "system" fn on_console_control(kind: u32) -> windows::core::BOOL {
    let signal = console_signal(kind);
    let stop = process_stop();
    if signal.shutdown {
        stop.request_shutdown();
    } else {
        stop.request();
    }
    if signal.ends_process {
        let deadline = Instant::now() + CONSOLE_WIND_DOWN_WAIT;
        while !CONSOLE_RUN_ENDED.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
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
    // process; it only touches atomic flags and sleeps while it waits for
    // one of them.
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
    // A console run that cannot claim the name stops: the installed service
    // most likely holds it, and two services must not look after the same
    // hardware at once.
    let ready = || say(&format!("Listening on {}.", gt_ipc::PIPE_NAME));
    let outcome = run_service(ready, WithoutPipe::Stop, None);
    if outcome.reported() == Some(ServiceExit::PipeNameHeld) {
        let _ = writeln!(std::io::stderr().lock(), "{PIPE_HELD_HELP}");
    }
    // A console control handler that waited for the stop may return now.
    CONSOLE_RUN_ENDED.store(true, Ordering::SeqCst);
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
        [left_behind::REMOVE_OPTION] => {
            log::install_panic_hook();
            note_dll_search(&restricted);
            let code = left_behind::remove(left_behind::look(), gt_cli::remove_left_behind, &log::line);
            ExitCode::from(code)
        }
        ["service", ..] => match gt_cli::run_uninstall(&args) {
            Some(code) => ExitCode::from(code),
            None => {
                eprintln!("gputuner-service: only 'service uninstall' is known here; use gputuner.exe");
                ExitCode::from(2)
            }
        },
        _ => {
            eprintln!("gputuner-service: unrecognised arguments; try --help");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Console::{CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT};

    use super::*;

    #[test]
    fn a_console_signal_says_whether_windows_shuts_down_and_whether_the_process_ends() {
        // Ctrl+C and Ctrl+Break: a stop, and the program goes on running
        // until it has wound down by itself.
        let asks = ConsoleSignal { shutdown: false, ends_process: false };
        assert_eq!(console_signal(CTRL_C_EVENT), asks);
        assert_eq!(console_signal(CTRL_BREAK_EVENT), asks);
        // A closed console and a logoff: a stop like any other, which puts
        // back what was applied, and the handler has to wait for it.
        let ends = ConsoleSignal { shutdown: false, ends_process: true };
        assert_eq!(console_signal(CTRL_CLOSE_EVENT), ends);
        assert_eq!(console_signal(CTRL_LOGOFF_EVENT), ends);
        // Only this one says that Windows itself is going down.
        let shutdown = ConsoleSignal { shutdown: true, ends_process: true };
        assert_eq!(console_signal(CTRL_SHUTDOWN_EVENT), shutdown);
        // A signal this program does not know is treated like a closed
        // console: the safe reading.
        for unknown in [3, 4, 7, u32::MAX] {
            assert_eq!(console_signal(unknown), ends, "{unknown}");
        }
        // The numbers Windows sends (Microsoft Learn, HandlerRoutine).
        let sent = [
            CTRL_C_EVENT,
            CTRL_BREAK_EVENT,
            CTRL_CLOSE_EVENT,
            CTRL_LOGOFF_EVENT,
            CTRL_SHUTDOWN_EVENT,
        ];
        assert_eq!(sent, [0, 1, 2, 5, 6]);
    }
}
