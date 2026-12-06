//! The real start of a program, with real child processes: this test
//! binary itself, started again to run one of the helper tests below,
//! which print lines, or their environment, and exit. Nothing else is
//! started.
//!
//! - [`child_prints_lines_and_exits_when_asked`]: with [`CHILD_VARIABLE`]
//!   set, prints to its standard output and error and exits with a chosen
//!   code.
//! - [`child_prints_its_environment`]: when it is named on its own command
//!   line (so that it needs no variable of its own), prints every variable
//!   of its environment.
//! - [`child_starts_the_printer_with_the_install_environment_when_asked`]:
//!   with [`PARENT_VARIABLE`] set, starts the printer the way the setup
//!   starts install, with the environment built from the Windows folder,
//!   and passes on what it printed. The outer test starts it with an
//!   environment of its own (a marker, a false `SystemRoot` and
//!   `ProgramData`), so that the test process's own environment is never
//!   changed.

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use crate::process::{self, Started};
use crate::real::{install_environment, windows_directory};
use crate::steps::Running;

/// Set for the child run: the exit code it ends with.
const CHILD_VARIABLE: &str = "GT_SETUP_TEST_CHILD_EXIT";

/// Set for the middle run that starts the printer.
const PARENT_VARIABLE: &str = "GT_SETUP_TEST_ENV_PARENT";

/// A variable the outer test gives the middle run, which must not reach
/// the printer.
const MARKER: &str = "GT_SETUP_TEST_MARKER";

/// The printer's full name, as libtest names it.
const PRINTER: &str = "tests::process_tests::child_prints_its_environment";

/// What starts each printed variable.
const ENV_PREFIX: &str = "ENV|";

/// The child's part. Without the variable it does nothing and passes.
#[test]
fn child_prints_lines_and_exits_when_asked() {
    use std::io::Write;
    let Ok(code) = std::env::var(CHILD_VARIABLE) else {
        return;
    };
    let mut out = std::io::stdout();
    let mut err = std::io::stderr();
    let _ = writeln!(out, "out one");
    let _ = out.flush();
    let _ = writeln!(err, "err one");
    let _ = err.flush();
    let _ = writeln!(out, "out two");
    let _ = out.flush();
    std::process::exit(code.parse().unwrap_or(1));
}

/// The printer. Unless its own name is on its command line it does
/// nothing and passes.
#[test]
fn child_prints_its_environment() {
    if !std::env::args().any(|arg| arg == PRINTER) {
        return;
    }
    // libtest has written "test <name> ... " without an end of line.
    println!();
    for (name, value) in std::env::vars_os() {
        println!("{ENV_PREFIX}{}={}", name.to_string_lossy(), value.to_string_lossy());
    }
}

/// The middle run. Without the variable it does nothing and passes.
#[test]
fn child_starts_the_printer_with_the_install_environment_when_asked() {
    if std::env::var_os(PARENT_VARIABLE).is_none() {
        return;
    }
    let env = install_environment(&windows_directory().unwrap()).unwrap();
    let mut started = start_me(&[PRINTER], &env);
    let code = wait(&mut started);
    print!("{}", started.output());
    std::process::exit(code);
}

/// Starts this test binary with `args` after `--exact`, through
/// [`process::start`], with the environment `env`.
fn start_me(filter: &[&str], env: &[(String, String)]) -> Started {
    let me = std::env::current_exe().unwrap();
    let dir = me.parent().unwrap().to_path_buf();
    let mut args: Vec<&OsStr> = vec![OsStr::new("--exact")];
    args.extend(filter.iter().map(OsStr::new));
    args.extend([OsStr::new("--nocapture"), OsStr::new("--test-threads=1")]);
    process::start(&me, &args, &dir, env).unwrap()
}

/// Waits up to a minute for the started program to end.
fn wait(started: &mut Started) -> i32 {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(code) = started.exit_code().unwrap() {
            return code;
        }
        assert!(Instant::now() < deadline, "the child did not end");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The variables a printer's output lists, sorted.
fn printed_environment(output: &str) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = output
        .lines()
        .filter_map(|line| line.strip_prefix(ENV_PREFIX))
        .filter_map(|pair| pair.split_once('='))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect();
    found.sort();
    found
}

/// The environment the setup gives install, sorted.
fn expected_environment() -> Vec<(String, String)> {
    let mut expected = install_environment(&windows_directory().unwrap()).unwrap();
    expected.sort();
    expected
}

#[test]
fn the_output_is_kept_merged_in_order_with_the_exit_code() {
    let mut env = install_environment(&windows_directory().unwrap()).unwrap();
    env.push((CHILD_VARIABLE.to_owned(), "7".to_owned()));
    let mut started = start_me(&["tests::process_tests::child_prints_lines_and_exits_when_asked"], &env);
    assert!(started.pid() != 0);
    assert_eq!(wait(&mut started), 7);
    let output = started.output();
    let one = output.find("out one").expect(&output);
    let err = output.find("err one").expect(&output);
    let two = output.find("out two").expect(&output);
    assert!(one < err && err < two, "{output}");
}

#[test]
fn the_started_program_sees_exactly_the_environment_it_is_given() {
    let env = expected_environment();
    let mut started = start_me(&[PRINTER], &env);
    assert_eq!(wait(&mut started), 0);
    let output = started.output();
    assert_eq!(printed_environment(&output), env, "{output}");
}

#[test]
fn the_install_environment_comes_from_the_windows_folder_and_not_from_this_process() {
    let me = std::env::current_exe().unwrap();
    let false_root = r"C:\NotTheWindowsFolder";
    let false_data = r"C:\NotProgramData";
    // The middle run gets a false SystemRoot and ProgramData and a marker
    // in its own environment, as a program running without elevation
    // could have set them for the setup.
    let done = Command::new(&me)
        .args([
            "--exact",
            "tests::process_tests::child_starts_the_printer_with_the_install_environment_when_asked",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(PARENT_VARIABLE, "1")
        .env(MARKER, "present")
        .env("SystemRoot", false_root)
        .env("ProgramData", false_data)
        .output()
        .unwrap();
    let output = String::from_utf8_lossy(&done.stdout).into_owned();
    assert!(done.status.success(), "{output}{}", String::from_utf8_lossy(&done.stderr));
    let printed = printed_environment(&output);
    assert_eq!(printed, expected_environment(), "{output}");
    assert!(!printed.iter().any(|(name, _)| name == MARKER), "{output}");
    let windows = windows_directory().unwrap();
    let value = |name: &str| printed.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone());
    assert_eq!(value("SystemRoot").as_deref(), Some(windows.as_str()));
    assert_ne!(value("SystemRoot").as_deref(), Some(false_root));
    assert_eq!(value("ProgramData").as_deref(), Some(&format!(r"{}\ProgramData", &windows[..2])[..]));
    assert_ne!(value("ProgramData").as_deref(), Some(false_data));
    // The Windows folder is the real one.
    assert!(Path::new(&windows).join("System32").is_dir());
}
