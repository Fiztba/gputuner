//! The service that is left without the app ("A removal without
//! gputuner.exe" in `docs/ARCHITECTURE.md`).
//!
//! Who deletes the program folder by hand, or has a cleaner do it, deletes
//! everything in it but the service program: Windows does not delete a
//! program that runs. The remove program is gone with the rest, so nothing
//! could remove the service any more, and it would start with Windows for
//! good. So the installed service looks, every [`LOOK_EVERY`], whether any
//! program is left that a person could use or remove GPUTuner with
//! ([`PEOPLES_PROGRAMS`]). When none is at two looks in a row, it starts its
//! own program with [`REMOVE_OPTION`]: a process of its own, since uninstall
//! stops the service and waits for its end. That process looks once more,
//! then runs uninstall as the command line does, with its lines in the log.
//!
//! - One program that is there, or that cannot be looked at, is enough to
//!   leave everything as it is. An update replaces the programs while the
//!   service is stopped, and two looks are ten minutes apart.
//! - An uninstall that fails puts the service back, as always; it then
//!   looks again, so a failure is tried again every twenty minutes at most.
//! - The graphics driver is not reloaded: that turns the screen black, and
//!   nobody asked for it. The values are out of the registry, and the driver
//!   lets go of them when Windows restarts.
//! - Not in Safe Mode, and not in a console run, which is not installed.

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gt_platform::{dirs, CLI_EXE_NAME, REMOVE_EXE_NAME, WINDOW_EXE_NAME};

use crate::log;
use crate::stop::Stop;

/// The programs a person can use or remove GPUTuner with.
pub const PEOPLES_PROGRAMS: [&str; 3] = [WINDOW_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME];

/// How far two looks are apart, and the first one from the start.
pub const LOOK_EVERY: Duration = Duration::from_secs(10 * 60);

/// How many looks in a row have to find nothing.
const LOOKS: u32 = 2;

/// The option of the service program that removes what is left. It does
/// nothing where one of [`PEOPLES_PROGRAMS`] is there.
pub const REMOVE_OPTION: &str = "--remove-left-behind";

/// How often the watching thread sees whether the service stops.
const POLL: Duration = Duration::from_millis(250);

/// What a look at the program folder found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    /// At least one of the programs is there.
    Here,
    /// Every one of them is gone, and this program is the installed one.
    Gone,
    /// It cannot be told, or this program is not the installed one.
    CannotTell,
}

/// Looks for [`PEOPLES_PROGRAMS`] in `program_dir`. `own` is this program's
/// file; one that is not in that folder is not the installed service's, and
/// a folder that cannot be read says nothing about what is in it. Only
/// reads.
pub fn look_in(program_dir: &Path, own: &Path) -> Found {
    let installed = own.parent().is_some_and(|dir| dirs::same_file(dir, program_dir).unwrap_or(false));
    if !installed {
        return Found::CannotTell;
    }
    let mut found = Found::Gone;
    for name in PEOPLES_PROGRAMS {
        match std::fs::symlink_metadata(program_dir.join(name)) {
            Ok(_) => return Found::Here,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => found = Found::CannotTell,
        }
    }
    found
}

/// [`look_in`] at this machine's program folder, for this program.
pub fn look() -> Found {
    match (dirs::program_dir(), std::env::current_exe()) {
        (Ok(dir), Ok(own)) => look_in(&dir, &own),
        _ => Found::CannotTell,
    }
}

/// When to remove: after [`LOOKS`] looks in a row that found nothing.
#[derive(Debug, Default)]
struct Decision {
    gone: u32,
}

impl Decision {
    /// Takes what a look found; `true` when the removal is due. The count
    /// begins anew then, for a removal that fails.
    fn take(&mut self, found: Found) -> bool {
        self.gone = if found == Found::Gone { self.gone + 1 } else { 0 };
        let due = self.gone >= LOOKS;
        if due {
            self.gone = 0;
        }
        due
    }
}

/// Watches until the service stops: `look` every `every`, and `remove` when
/// it is due.
fn watch(stop: &Stop, every: Duration, look: impl Fn() -> Found, remove: impl Fn()) {
    let mut decision = Decision::default();
    let mut next = Instant::now() + every;
    while !stop.is_set() {
        if Instant::now() < next {
            std::thread::sleep(POLL.min(every));
            continue;
        }
        if decision.take(look()) {
            remove();
        }
        next = Instant::now() + every;
    }
}

/// Starts the watch of the installed service on a thread of its own, which
/// ends with the service. Without the thread the service runs as well.
pub fn spawn(stop: Arc<Stop>) {
    let thread = std::thread::Builder::new()
        .name("gt-left-behind".to_owned())
        .spawn(move || watch(&stop, LOOK_EVERY, look, start_removal));
    if let Err(error) = thread {
        log::line(&format!(
            "whether the app's other programs are still there is not watched: the thread for it \
             could not be started ({error})"
        ));
    }
}

/// Starts this program with [`REMOVE_OPTION`]. **Removes the service and
/// what is left of the programs.**
fn start_removal() {
    log::line(
        "GPUTuner's window, command line and remove program are gone from the program folder: \
         the service removes itself",
    );
    match std::env::current_exe().and_then(|own| spawn_removal(&own)) {
        Ok(process) => log::line(&format!("the removal runs as process {process}")),
        Err(error) => log::line(&format!("the removal could not be started: {error}")),
    }
}

/// Starts `own` with [`REMOVE_OPTION`]. It inherits the current folder of a
/// service, which is the system folder, so it does not hold the program
/// folder that is to go.
fn spawn_removal(own: &Path) -> io::Result<u32> {
    use std::os::windows::process::CommandExt as _;
    use std::process::{Command, Stdio};
    /// Microsoft Learn, "Process Creation Flags": no console window.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = Command::new(own);
    command
        .arg(REMOVE_OPTION)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    command.spawn().map(|child| child.id())
}

/// What `gputuner-service.exe --remove-left-behind` does: looks once more,
/// and only where nothing is left runs `uninstall`, with every line given to
/// `say`. Returns the process's exit code.
pub fn remove(found: Found, uninstall: impl FnOnce(&dyn Fn(&str)) -> u8, say: &dyn Fn(&str)) -> u8 {
    if found != Found::Gone {
        say("nothing was removed: GPUTuner's other programs are there, or it cannot be told");
        return 1;
    }
    let code = uninstall(&|line| say(&format!("removal: {line}")));
    say(&format!("removal: ended with exit code {code}"));
    code
}

#[cfg(test)]
#[path = "left_behind_tests.rs"]
mod tests;
