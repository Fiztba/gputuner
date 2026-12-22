//! The real load and the real world of a test: `gputuner-load.exe` from this
//! program's own folder, as a child process, its lines read on a thread.
//!
//! The load stops when its standard input is closed, and Windows closes that
//! when this program ends, however it ends: no load outlives the command that
//! started it.

use std::io::{BufRead, BufReader, Write as _};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use gt_platform::LOAD_EXE_NAME;

use super::follow::{Load, Said, World};
use crate::budget::interrupt::CtrlC;

/// How long a load that was told to stop has for it before it is ended.
const STOPS_WITHIN: Duration = Duration::from_secs(5);

/// `CREATE_NEW_PROCESS_GROUP` (Microsoft Learn, "Process Creation Flags"):
/// Ctrl+C in this console does not reach the load, which this program stops
/// itself.
const OWN_GROUP: u32 = 0x0000_0200;

/// The load as a child process.
struct Process {
    child: Child,
    /// Its standard input: closed to stop it.
    input: Option<ChildStdin>,
    lines: Receiver<String>,
    told: Option<Instant>,
}

/// The load's path: beside this program.
// Tests start another program in its place.
#[cfg_attr(test, allow(dead_code))]
fn load_path() -> Result<PathBuf, String> {
    let own = std::env::current_exe()
        .map_err(|error| format!("this program's own folder is not known: {error}"))?;
    Ok(own.with_file_name(LOAD_EXE_NAME))
}

impl Process {
    fn start(path: &Path, args: &[String]) -> Result<Self, String> {
        let started = Command::new(path)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(OWN_GROUP)
            .spawn();
        let mut child = started
            .map_err(|error| format!("{} could not be started: {error}", path.display()))?;
        let output = child.stdout.take().expect("it was asked for");
        let (say, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if say.send(line).is_err() {
                    return;
                }
            }
        });
        Ok(Self { input: child.stdin.take(), child, lines, told: None })
    }

    /// Writes `line` to it. A load that has just ended reads nothing any
    /// more; its end is heard next.
    fn tell(&mut self, line: &[u8]) {
        if let Some(input) = &mut self.input {
            let _ = input.write_all(line).and_then(|()| input.flush());
        }
    }
}

impl Load for Process {
    fn next(&mut self, wait: Duration) -> Said {
        if self.told.is_some_and(|told| told.elapsed() >= STOPS_WITHIN) {
            // It hangs: most likely in the graphics driver.
            let _ = self.child.kill();
        }
        match self.lines.recv_timeout(wait) {
            Ok(line) => Said::Line(line),
            Err(RecvTimeoutError::Timeout) => Said::Nothing,
            // Its output is closed: it has ended, or is about to.
            Err(RecvTimeoutError::Disconnected) => {
                Said::Ended(self.child.wait().ok().and_then(|status| status.code()))
            }
        }
    }

    fn go(&mut self) {
        self.tell(b"go\n");
    }

    fn finish(&mut self) {
        self.tell(b"enough\n");
    }

    fn stop(&mut self) {
        self.input = None;
        self.told.get_or_insert_with(Instant::now);
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Says `line` on standard error. Not `eprintln!`, which ends the process when
/// the line cannot be written: the window starts this command and may be
/// closed while the test goes on.
fn say(line: &str) {
    let _ = writeln!(std::io::stderr(), "gputuner: {line}");
}

/// The real world: this machine's clock, the console and the real load.
pub(crate) struct Console {
    ctrl_c: Option<CtrlC>,
}

impl Console {
    pub(crate) fn new() -> Self {
        Self { ctrl_c: None }
    }
}

impl World for Console {
    fn now_unix_s(&self) -> u64 {
        crate::budget::now_unix_s()
    }

    fn take_ctrl_c(&mut self) {
        // No test may take over the console's Ctrl+C.
        #[cfg(test)]
        panic!("a test took over the real console's Ctrl+C");
        #[cfg(not(test))]
        if self.ctrl_c.is_none() {
            self.ctrl_c = Some(CtrlC::take(|_| {
                say("Ctrl+C could not be taken over: it ends this command, and the test with it");
            }));
        }
    }

    fn interrupted(&self) -> bool {
        self.ctrl_c.as_ref().is_some_and(CtrlC::pressed)
    }

    fn note(&mut self, line: &str) {
        say(line);
    }

    fn start_load(&mut self, args: &[String]) -> Result<Box<dyn Load>, String> {
        // No test may load a GPU.
        #[cfg(test)]
        panic!("a test started the real load with {args:?}");
        #[cfg(not(test))]
        Process::start(&load_path()?, args).map(|process| Box::new(process) as Box<dyn Load>)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows' own command interpreter in place of the load.
    fn process(command: &str) -> Process {
        let system = std::env::var("SystemRoot").unwrap();
        let path = Path::new(&system).join("System32").join("cmd.exe");
        Process::start(&path, &["/D".to_owned(), "/C".to_owned(), command.to_owned()]).unwrap()
    }

    /// What `process` says next, however slow the machine is.
    fn next(process: &mut Process) -> Said {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            match process.next(Duration::from_millis(50)) {
                Said::Nothing if Instant::now() < deadline => {}
                said => return said,
            }
        }
    }

    #[test]
    fn its_lines_come_one_by_one_and_its_exit_code_last() {
        let mut process = process("echo one&echo two&exit 3");
        assert_eq!(next(&mut process), Said::Line("one".into()));
        assert_eq!(next(&mut process), Said::Line("two".into()));
        assert_eq!(next(&mut process), Said::Ended(Some(3)));
    }

    #[test]
    fn it_runs_until_its_input_is_closed() {
        // `findstr` reads its input to the end, as the load does.
        let mut process = process("echo ready&findstr nothing&exit 4");
        assert_eq!(next(&mut process), Said::Line("ready".into()));
        assert_eq!(process.next(Duration::from_millis(300)), Said::Nothing, "it goes on");
        process.stop();
        assert_eq!(next(&mut process), Said::Ended(Some(4)));
    }

    #[test]
    fn it_reads_a_line_that_says_go() {
        // `set /p` waits for a line of its input, as the load waits for each piece.
        let mut process = process("set /p word=&call echo it read %^word%");
        assert_eq!(process.next(Duration::from_millis(300)), Said::Nothing, "it waits");
        process.go();
        assert_eq!(next(&mut process), Said::Line("it read go".into()));
        assert_eq!(next(&mut process), Said::Ended(Some(0)));
        process.go();
    }

    #[test]
    fn it_reads_a_line_that_says_enough() {
        let mut process = process("set /p word=&call echo it read %^word%");
        process.finish();
        assert_eq!(next(&mut process), Said::Line("it read enough".into()));
        assert_eq!(next(&mut process), Said::Ended(Some(0)));
    }

    #[test]
    fn a_program_that_is_not_there_is_an_error_in_words() {
        let missing = Path::new("C:\\no such folder\\gputuner-load.exe");
        let error = Process::start(missing, &[]).err().unwrap();
        assert!(error.contains("could not be started"), "{error}");
        assert!(load_path().unwrap().ends_with(LOAD_EXE_NAME));
    }
}
