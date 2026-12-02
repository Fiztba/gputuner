//! Step 5 of install: putting the programs into the program folder, and
//! the look in step 2 at whether they can be replaced at all.
//!
//! A build holds the two programs every install needs (the service program
//! and the command line program) and, optionally, the window
//! (`gputuner-window.exe`). Where the window is there it is treated in
//! every step exactly as the command line program is: the same source
//! checks, the same read, the same access list (Users read and run it).
//!
//! Each program is read once into memory, through the file check, from the
//! folder install runs from. It is written to a new file `<name>.new` in the
//! program folder (created new with its owner and a protected DACL for what
//! it becomes, see [`program_kind`], and with no sharing), flushed, and read
//! back. Only when all are written is each moved over the old file, in
//! [`MOVE_ORDER`]: the window first, then the command line program, then the
//! service program. The first two are the ones an ordinary user can still
//! hold open (the window is the one most likely to be running), and when
//! one of those stops the move nothing has been replaced yet. A file that
//! is in use is first renamed aside to `<name>.old.<unix ms>`. Nothing is
//! ever copied by Windows itself, so a file keeps the security it was
//! created with.
//!
//! A build without a window leaves a window of an earlier install where it
//! is (install does not delete a program the user starts) and says that it
//! is from an earlier install and may not match the service.
//!
//! Then, whether or not anything was copied, the installed programs' access
//! lists are narrowed to what a new install writes (`secure_dir::narrow_file`),
//! so that a machine installed by an earlier build, on which Users could
//! read and so hold the service program, gets the new lists too.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::Duration;

use gt_platform::secure_dir::{self, Kind, SecureDirError, Trust};
use gt_platform::{CLI_EXE_NAME, SERVICE_EXE_NAME, WINDOW_EXE_NAME};

use super::env::Env;
use super::{winfile, Progress};

/// The name of this step in messages.
pub const STEP: &str = "Step 5 (programs)";

/// The two programs every build holds, the service first.
pub const PROGRAM_NAMES: [&str; 2] = [SERVICE_EXE_NAME, CLI_EXE_NAME];

/// Every program the program folder may hold: the two of every build and
/// the window, which a build may come without. The service first.
pub const ALL_PROGRAM_NAMES: [&str; 3] = [SERVICE_EXE_NAME, CLI_EXE_NAME, WINDOW_EXE_NAME];

/// The order in which the programs are moved into place: the window first,
/// then the command line program, then the service program. An ordinary
/// user may hold the first two open (Users may read and run them; the
/// window is the one most likely to be running) and so keep them from being
/// replaced; when that happens the service program has not been touched
/// yet. The service program, which ordinary users cannot open, comes last.
pub const MOVE_ORDER: [&str; 3] = [WINDOW_EXE_NAME, CLI_EXE_NAME, SERVICE_EXE_NAME];

/// The programs of a build in [`MOVE_ORDER`]: all three when it holds a
/// window, the two others when it does not. Pure.
pub fn move_order(window: bool) -> Vec<&'static str> {
    MOVE_ORDER.into_iter().filter(|name| window || *name != WINDOW_EXE_NAME).collect()
}

/// The programs of a build, the service first: all three when it holds a
/// window, the two others when it does not. Pure.
pub fn build_programs(window: bool) -> Vec<&'static str> {
    ALL_PROGRAM_NAMES.into_iter().filter(|name| window || *name != WINDOW_EXE_NAME).collect()
}

/// The program names as a list in words: "a and b", "a, b and c". Pure.
pub fn names_in_words(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// What a program in the program folder is, for its access list: the
/// service program, or a program users run (the command line program and
/// the window). Its `.new` file takes the kind of the program it becomes.
/// Pure.
pub fn program_kind(name: &str) -> Kind {
    if name.eq_ignore_ascii_case(SERVICE_EXE_NAME) {
        Kind::ServiceProgram
    } else {
        Kind::CommandLineProgram
    }
}

/// A program larger than this is not read (by install, nor by `stage`).
/// The real ones are a few MiB; the cap only keeps an absurd file from
/// being pulled into memory.
pub const MAX_PROGRAM_BYTES: u64 = 256 * 1024 * 1024;

/// How often a move is tried again when another program (a virus scanner,
/// typically) has the file open for a moment.
const SHARING_RETRIES: u32 = 3;

/// The name of the file a program is written to before it is moved into
/// place.
pub fn new_name(program: &str) -> String {
    format!("{program}.new")
}

/// Reads the program `name` from the folder install runs from, once, on a
/// handle that passed the source file check under `trust`, the program
/// folder's own (SYSTEM or Administrators as owner; writable by no other
/// account; not a junction or symbolic link; a second name is allowed).
fn read_source(dir: &Path, name: &str, trust: &Trust) -> Result<Vec<u8>, String> {
    let path = dir.join(name);
    let (mut file, size) = match secure_dir::open_source_file(&path, trust) {
        Ok(Ok(opened)) => opened,
        Ok(Err(refused)) => return Err(format!("{} {refused}.", path.display())),
        Err(e) => return Err(format!("{} could not be opened: {e}.", path.display())),
    };
    if size == 0 || size > MAX_PROGRAM_BYTES {
        return Err(format!("{} is {size} bytes long, which no program is.", path.display()));
    }
    let mut bytes = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
    file.read_to_end(&mut bytes)
        .map_err(|e| format!("{} could not be read: {e}.", path.display()))?;
    Ok(bytes)
}

/// Writes `bytes` to the new file `<name>.new` in the program folder,
/// flushes it to disk, reads it back and compares.
pub(super) fn write_new(
    env: &Env<'_>,
    program_dir: &Path,
    name: &str,
    bytes: &[u8],
) -> Result<(), String> {
    let path = program_dir.join(new_name(name));
    let failed = |what: &str, e: &dyn std::fmt::Display| {
        format!("{} could not be {what}: {e}.", path.display())
    };
    let mut file = match secure_dir::create_new_file(&path, &env.trust, program_kind(name)) {
        Ok(file) => file,
        Err(SecureDirError::AlreadyExists) => {
            return Err(format!(
                "{} is already there and could not be removed; another program has it open.",
                path.display()
            ))
        }
        Err(e) => return Err(format!("{} could not be created: it {e}.", path.display())),
    };
    file.write_all(bytes).map_err(|e| failed("written", &e))?;
    file.sync_all().map_err(|e| failed("flushed to disk", &e))?;
    file.seek(SeekFrom::Start(0)).map_err(|e| failed("read back", &e))?;
    let mut written = Vec::with_capacity(bytes.len());
    file.read_to_end(&mut written).map_err(|e| failed("read back", &e))?;
    if written != bytes {
        return Err(format!("{} does not hold what was written to it.", path.display()));
    }
    Ok(())
}

/// Moves the file `new` over `target`. A sharing violation is tried again
/// a few times, because it is often another program looking at a file for
/// a moment. The error is the Windows error code of the last try.
pub fn move_with_retries(env: &Env<'_>, new: &Path, target: &Path) -> Result<(), u32> {
    let mut attempt = 0;
    loop {
        match winfile::move_over(new, target) {
            Ok(()) => return Ok(()),
            Err(winfile::ERROR_SHARING_VIOLATION) if attempt < SHARING_RETRIES => {
                attempt += 1;
                env.clock.sleep(Duration::from_millis(100));
            }
            Err(code) => return Err(code),
        }
    }
}

/// Whether a failure from `secure_dir` is Windows error 32, a sharing
/// violation.
fn is_sharing_error(error: &SecureDirError) -> bool {
    const SHARING_VIOLATION_HRESULT: u32 = 0x8007_0000 | winfile::ERROR_SHARING_VIOLATION;
    matches!(error, SecureDirError::Api { code, .. } if *code == SHARING_VIOLATION_HRESULT)
}

/// Step 2, before the service is stopped, when install is going to copy:
/// whether each installed program that is to be replaced (`names`, in the
/// order of the moves: the window only when the build holds one) and is
/// there can be renamed or replaced now. Each is opened, the entry itself,
/// for `DELETE` with
/// every kind of sharing and closed again. A sharing violation is tried
/// again a few times, as [`move_with_retries`] does (a virus scanner looks
/// at a file for a moment); one that stays stops install here, naming the
/// file, before anything is changed. Any other error is not judged here:
/// step 5 says it.
///
/// This check can be passed and the file taken a moment later. It is there
/// so that the ordinary case (a program holding the command line program
/// open, say) leaves the running service alone, not as a guarantee: step 5
/// still handles a file that is in use when it gets there.
pub fn check_replaceable(env: &Env<'_>, program_dir: &Path, names: &[&str]) -> Result<(), String> {
    for &name in names {
        let path = program_dir.join(name);
        let mut attempt = 0;
        loop {
            match winfile::try_open_for_delete(&path) {
                Err(winfile::ERROR_SHARING_VIOLATION) if attempt < SHARING_RETRIES => {
                    attempt += 1;
                    env.clock.sleep(Duration::from_millis(100));
                }
                Err(winfile::ERROR_SHARING_VIOLATION) => {
                    return Err(format!(
                        "{} Nothing was changed.",
                        winfile::held_open(&path, "replaced")
                    ));
                }
                Ok(()) | Err(_) => break,
            }
        }
    }
    Ok(())
}

/// What Users may do with a program once its list is narrowed, for the
/// progress line. Pure.
fn narrowed_to(kind: Kind) -> &'static str {
    match kind {
        Kind::ServiceProgram => {
            "ordinary users may read its attributes and security, not open or run it"
        }
        Kind::CommandLineProgram => "ordinary users may read and run it, no more",
        Kind::Data | Kind::Program => "ordinary users may do nothing with it",
    }
}

/// Step 5, after the programs are in place (copied or not), before the
/// registration is written: narrows the access list of each installed
/// program that grants other accounts more than a new install writes,
/// on a handle that passes the file check, and says each one that was
/// narrowed. The window is one of them, whether this build brought it or an
/// earlier install did. A program that is not there is left to the other
/// checks.
pub fn narrow_installed(
    env: &Env<'_>,
    program_dir: &Path,
    progress: &mut Progress<'_>,
) -> Result<(), String> {
    for name in ALL_PROGRAM_NAMES {
        let path = program_dir.join(name);
        let kind = program_kind(name);
        match secure_dir::narrow_file(&path, &env.trust, kind) {
            Ok(true) => progress.say(format!(
                "Narrowed the access list of {}: {}.",
                path.display(),
                narrowed_to(kind)
            )),
            Ok(false) => {}
            Err(error) if error.is_not_found() => {}
            Err(error) => {
                return Err(format!(
                    "The access list of {} could not be narrowed: it {error}. Its list was not \
                     changed.",
                    path.display()
                ))
            }
        }
    }
    Ok(())
}

/// Moves `<name>.new` over `<name>`. A short sharing violation is tried
/// again; a file that stays in use is renamed aside to
/// `<name>.old.<unix ms>` and the move is done once more. Returns the name
/// the old file was set aside under, if it was.
fn move_into_place(
    env: &Env<'_>,
    program_dir: &Path,
    name: &str,
) -> Result<Option<String>, String> {
    let (new, target) = (program_dir.join(new_name(name)), program_dir.join(name));
    let code = match move_with_retries(env, &new, &target) {
        Ok(()) => return Ok(None),
        Err(code) => code,
    };
    if !winfile::is_in_use(code) {
        return Err(format!(
            "{} could not be moved into place: {}.",
            new.display(),
            winfile::describe(code)
        ));
    }
    // In use: a program that is running can be renamed, not replaced.
    let mut stamp = env.hooks.unix_ms();
    let aside = loop {
        let aside = format!("{name}.old.{stamp}");
        match secure_dir::rename_entry_aside(&target, &aside) {
            Ok(()) => break aside,
            Err(SecureDirError::AlreadyExists) if stamp < env.hooks.unix_ms() + 16 => stamp += 1,
            Err(e) if is_sharing_error(&e) => {
                return Err(format!(
                    "{} Then run install again.",
                    winfile::held_open(&target, "replaced or renamed")
                ));
            }
            Err(e) => {
                return Err(format!(
                    "{} is in use and could not be renamed aside: it {e}. Close the program \
                     that has it open, then run install again.",
                    target.display()
                ))
            }
        }
    };
    if let Err(code) = move_with_retries(env, &new, &target) {
        // The name must not be left without a program: the old file goes
        // back under it. Nothing is there to replace, the move just failed.
        let put_back = match secure_dir::rename_entry_aside(&program_dir.join(&aside), name) {
            Ok(()) => "The old file was put back under its name.".to_owned(),
            Err(e) => format!(
                "The old file could not be put back either (it {e}): it is now named {aside}, \
                 and {name} is missing until install is run again."
            ),
        };
        return Err(format!(
            "{} is in use and was renamed aside, but {} could not be moved into its place: {}. \
             {put_back}",
            target.display(),
            new.display(),
            winfile::describe(code)
        ));
    }
    Ok(Some(aside))
}

/// The one line that says a build holds no window, for `stage` and install:
/// `source_dir` holds no window, and what became of one that is `there`
/// from earlier (`left_where_it_is`: install keeps it; otherwise stage
/// removed it). Pure.
pub fn no_window_line(source_dir: &Path, earlier: Option<(&Path, bool)>) -> String {
    let mut line = format!(
        "No window in this build: {} holds no {WINDOW_EXE_NAME}",
        source_dir.display()
    );
    match earlier {
        None => {}
        Some((path, true)) => line.push_str(&format!(
            "; the window {} is from an earlier install and was left where it is, and it may \
             not match the service",
            path.display()
        )),
        Some((path, false)) => line.push_str(&format!(
            "; the window an earlier stage put there, {}, was removed",
            path.display()
        )),
    }
    line.push('.');
    line
}

/// Whether the file `path` is there at all, the entry itself (a link is
/// not followed). Only reads.
pub fn is_there(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// Step 5 when install runs from another folder than the program folder.
/// `window` is whether the build holds a window, as the checks of step 1
/// found it. Every `.new` file is written before any is moved over the old
/// file; then they are moved in [`MOVE_ORDER`]: the window, the command
/// line program, the service program. Without a window in the build, one
/// that an earlier install put in the program folder is left where it is
/// and said.
pub fn copy_programs(
    env: &Env<'_>,
    source_dir: &Path,
    program_dir: &Path,
    window: bool,
    progress: &mut Progress<'_>,
) -> Result<(), String> {
    let names = build_programs(window);
    let mut contents = Vec::new();
    for &name in &names {
        contents.push((name, read_source(source_dir, name, &env.trust)?));
    }
    // The folder is judged again before anything is written into it.
    secure_dir::check_dir(program_dir, &env.trust).map_err(|e| {
        format!("The program folder {} is no longer trusted: it {e}.", program_dir.display())
    })?;
    let remove_new_files = || {
        for &name in &names {
            let _ = std::fs::remove_file(program_dir.join(new_name(name)));
        }
    };
    for (name, bytes) in &contents {
        if let Err(message) = write_new(env, program_dir, name, bytes) {
            remove_new_files();
            return Err(format!("{message} The installed programs were not changed."));
        }
    }
    let mut moved: Vec<&str> = Vec::new();
    let mut set_aside = Vec::new();
    for name in move_order(window) {
        match move_into_place(env, program_dir, name) {
            Ok(aside) => {
                moved.push(name);
                set_aside.extend(aside);
            }
            Err(message) => {
                remove_new_files();
                let state = if moved.is_empty() {
                    "The installed programs were not changed.".to_owned()
                } else {
                    format!("Already replaced: {}; not replaced: {name}.", moved.join(", "))
                };
                return Err(format!("{message} {state}"));
            }
        }
    }
    let mut line = format!(
        "Copied {} from {} to {}.",
        names_in_words(&names),
        source_dir.display(),
        program_dir.display()
    );
    if !set_aside.is_empty() {
        line.push_str(&format!(
            " A file that was in use was renamed aside and is removed by a later install or \
             uninstall: {}.",
            set_aside.join(", ")
        ));
    }
    progress.say(line);
    if !window {
        let installed = program_dir.join(WINDOW_EXE_NAME);
        let earlier = is_there(&installed).then_some((installed.as_path(), true));
        progress.say(no_window_line(source_dir, earlier));
    }
    Ok(())
}

/// The check that always comes before registration, whether or not
/// anything was copied: the program folder passes the trust check and the
/// installed service program in it passes the file check. Windows runs
/// that file as LocalSystem.
pub fn check_installed_service(env: &Env<'_>, program_dir: &Path) -> Result<(), String> {
    secure_dir::check_dir(program_dir, &env.trust).map_err(|e| {
        format!("The program folder {} is not trusted: it {e}.", program_dir.display())
    })?;
    check_service_file(env, program_dir)
}

/// The file check on the service program in `program_dir`, a folder that
/// has passed the trust check. Read-only.
pub fn check_service_file(env: &Env<'_>, program_dir: &Path) -> Result<(), String> {
    let program = program_dir.join(SERVICE_EXE_NAME);
    match secure_dir::check_file(&program, &env.trust) {
        Ok(_) => Ok(()),
        Err(error) if error.is_not_found() => Err(format!(
            "{} is not there, so there is nothing to register. Run install from the folder \
             that holds both programs.",
            program.display()
        )),
        Err(error) => Err(format!(
            "The installed service program {} does not pass the file check: it {error}. Windows \
             would run it as SYSTEM, so it is not registered. An administrator has to remove \
             that file; then run 'gputuner service stage' from the folder the programs were \
             unpacked to, and install as it then says.",
            program.display()
        )),
    }
}
