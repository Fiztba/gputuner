//! Starting a program with no console window and keeping what it writes:
//! its standard output and standard error go into one pipe, so that they
//! arrive merged in the order the program wrote them. A thread reads the
//! pipe while the program runs, so that the program never waits on a full
//! pipe. Nothing here ends a process.
//!
//! References (Microsoft Learn):
//! - Process creation flags: `CREATE_NO_WINDOW` (0x08000000), a console
//!   program started without a console window.
//!   <https://learn.microsoft.com/en-us/windows/win32/procthread/process-creation-flags>
//! - Anonymous pipes, and one handle given as both standard output and
//!   standard error of a child.
//!   <https://learn.microsoft.com/en-us/windows/win32/procthread/creating-a-child-process-with-redirected-input-and-output>

use std::ffi::OsStr;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::steps::Running;

/// `CREATE_NO_WINDOW`, from the page cited above.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// How long the output is waited for after the program has ended (a
/// program it started itself may hold the pipe open).
const DRAIN_LIMIT: Duration = Duration::from_secs(5);

/// A program started by [`start`].
pub struct Started {
    child: Child,
    output: Arc<Mutex<Vec<u8>>>,
    drained: Option<Receiver<()>>,
}

/// Starts `program` with `args` in the folder `dir`, with no console window
/// and no standard input. Its environment is `env` and nothing else: this
/// process's own is not passed on (it comes from the person's account,
/// which a program running without elevation can change, and the program
/// started here runs elevated). Its standard output and standard error are
/// one pipe.
pub fn start(
    program: &Path,
    args: &[&OsStr],
    dir: &Path,
    env: &[(String, String)],
) -> Result<Started, String> {
    let (mut reader, writer) =
        std::io::pipe().map_err(|e| format!("no pipe for its output could be made: {e}"))?;
    let error_writer =
        writer.try_clone().map_err(|e| format!("no pipe for its output could be made: {e}"))?;
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(writer)
        .stderr(error_writer)
        .creation_flags(CREATE_NO_WINDOW)
        .env_clear();
    for (name, value) in env {
        command.env(name, value);
    }
    let child = command.spawn().map_err(|e| e.to_string())?;
    // The command holds this process's copies of the pipe's writing end;
    // they must be closed, or the pipe never ends.
    drop(command);
    let output = Arc::new(Mutex::new(Vec::new()));
    let (done, drained) = mpsc::channel();
    let sink = Arc::clone(&output);
    std::thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(read) => sink.lock().unwrap_or_else(|p| p.into_inner()).extend_from_slice(&chunk[..read]),
            }
        }
        let _ = done.send(());
    });
    Ok(Started { child, output, drained: Some(drained) })
}

impl Running for Started {
    fn pid(&self) -> u32 {
        self.child.id()
    }

    fn exit_code(&mut self) -> Result<Option<i32>, String> {
        match self.child.try_wait() {
            // Windows' exit codes are 32-bit numbers; std gives them as i32.
            Ok(status) => Ok(status.map(|status| status.code().unwrap_or(-1))),
            Err(e) => Err(e.to_string()),
        }
    }

    fn output(&mut self) -> String {
        // Once the program has ended, what is still in the pipe is read
        // before the text is taken.
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            if let Some(drained) = self.drained.take() {
                let _ = drained.recv_timeout(DRAIN_LIMIT);
            }
        }
        let bytes = self.output.lock().unwrap_or_else(|p| p.into_inner());
        String::from_utf8_lossy(&bytes).into_owned()
    }
}
