//! Reading and writing the files in the app's two folders. Every function
//! here checks the folder first, opens a file only through the file check,
//! and creates a file only new and protected.
//!
//! References (Microsoft Learn):
//! - `MoveFileExW`: `MOVEFILE_REPLACE_EXISTING` replaces a file,
//!   `MOVEFILE_WRITE_THROUGH` returns once the move is on disk. Without
//!   `MOVEFILE_COPY_ALLOWED` (never passed here) a move to another volume
//!   fails instead of making a copy that would get the destination folder's
//!   default permissions. A rename acts on a link itself, not on its target.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexw>
//!   A file that any other handle has open cannot be replaced: the move
//!   then fails with "access denied" (or a sharing violation), whatever
//!   sharing that handle asked for. Seen on 2026-11-27, when a reader of
//!   a state file made its writer's save fail about one time in fifty on
//!   a loaded machine; [`write_file`] tries such a move again for a
//!   short while.
//! - `FlushFileBuffers` (std's `File::sync_all`).
//!   <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-flushfilebuffers>
//! - `DeleteFileW` (std's `remove_file`) removes a link itself.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-deletefilew>

use std::fs::File;
use std::hash::{BuildHasher, RandomState};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows::core::{HRESULT, HSTRING};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS};
use windows::Win32::Storage::FileSystem::{
    MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MOVE_FILE_FLAGS,
};

use super::check::check_dir;
use super::create::create_new_file;
use super::file::{check_open_file, open_for_append, open_trusted_file};
use super::{api_err, Kind, SecureDirError, Trust};

/// Serialises [`append_line`] inside this process, so that two threads
/// logging at once neither both create the file nor rotate it twice.
static APPEND_LOCK: Mutex<()> = Mutex::new(());

/// Serialises [`write_file`] inside this process, so that two threads
/// saving at once do not remove each other's temporary file.
static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// How often [`write_file`] tries its move again while another handle has
/// the file open, and how long it waits between two tries: half a second
/// in all. A read of a state file takes milliseconds; this app's choice.
pub const MOVE_RETRIES: u32 = 50;
/// See [`MOVE_RETRIES`].
pub const MOVE_RETRY_PAUSE: Duration = Duration::from_millis(10);

/// Whether a failed move says that the file is open elsewhere: Windows'
/// "access denied" (5) and "sharing violation" (32), as HRESULTs.
pub(super) fn open_elsewhere(error: &SecureDirError) -> bool {
    matches!(error, SecureDirError::Api { code, .. } if matches!(*code, 0x8007_0005 | 0x8007_0020))
}

/// [`move_entry`], tried again up to [`MOVE_RETRIES`] times while the
/// target is open elsewhere (a reader of this app's, a virus scanner, a
/// backup). Any other failure, and the last of these, is returned as it
/// is.
fn move_when_free(from: &Path, to: &Path, flags: MOVE_FILE_FLAGS) -> Result<(), SecureDirError> {
    let mut tried = 0;
    loop {
        match move_entry(from, to, flags) {
            Err(error) if open_elsewhere(&error) && tried < MOVE_RETRIES => {
                tried += 1;
                std::thread::sleep(MOVE_RETRY_PAUSE);
            }
            done => return done,
        }
    }
}

/// `dir\name`, after confirming that `name` is one plain file name: not
/// empty, not `.` or `..`, and without a path separator, a colon (which
/// would name a drive or an alternate data stream), a wildcard, a control
/// character, or a trailing space or dot (which Windows would strip).
fn entry_path(dir: &Path, name: &str) -> Result<PathBuf, SecureDirError> {
    let odd = |c: char| c.is_control() || r#"\/:*?"<>|"#.contains(c);
    if matches!(name, "" | "." | "..") || name.ends_with([' ', '.']) || name.chars().any(odd) {
        return Err(SecureDirError::BadName(name.to_owned()));
    }
    Ok(dir.join(name))
}

/// Renames `from` to `to` with `MoveFileExW`. Never copies.
pub(super) fn move_entry(
    from: &Path,
    to: &Path,
    flags: MOVE_FILE_FLAGS,
) -> Result<(), SecureDirError> {
    let (from, to) = (HSTRING::from(from.as_os_str()), HSTRING::from(to.as_os_str()));
    // SAFETY: both arguments are NUL-terminated strings that outlive the
    // call, which only reads them.
    unsafe { MoveFileExW(&from, &to, flags) }.map_err(|e| {
        let exists = [ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS]
            .iter()
            .any(|code| e.code() == HRESULT::from_win32(code.0));
        if exists {
            SecureDirError::AlreadyExists
        } else {
            api_err("MoveFileExW", &e)
        }
    })
}

/// Checks the folder, then opens `dir\name` through the file check. `None`
/// when the file, or the folder itself, is not there.
fn open_checked(
    dir: &Path,
    name: &str,
    trust: &Trust,
) -> Result<Option<(File, u64)>, SecureDirError> {
    let path = entry_path(dir, name)?;
    match check_dir(dir, trust) {
        Ok(()) => {}
        Err(missing) if missing.is_not_found() => return Ok(None),
        Err(refused) => return Err(refused),
    }
    match open_trusted_file(&path, trust) {
        Ok(checked) => checked.map(Some),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(SecureDirError::Open(e)),
    }
}

fn read_error(source: std::io::Error) -> SecureDirError {
    SecureDirError::Io { action: "read", source }
}

/// How much memory to set aside before reading `expected` bytes. Bounded,
/// so that neither a caller's generous limit nor a size Windows reports can
/// ask for a huge allocation up front; the buffer grows as bytes arrive.
fn reserve(expected: u64) -> usize {
    const MOST: u64 = 1024 * 1024;
    usize::try_from(expected.min(MOST)).unwrap_or(0)
}

/// Reads the whole of `dir\name`. The folder must pass
/// [`check_dir`] and the file the file check ([`check_open_file`]); the
/// file is opened without following a link. `Ok(None)` when the file is not
/// there, or the folder itself is not there (there is then nothing to read
/// and nothing to distrust). A file larger than `max_bytes` is refused with
/// [`SecureDirError::TooLarge`]: judged from the size Windows reports before
/// a byte is read, and enforced again while reading.
pub fn read_file(
    dir: &Path,
    name: &str,
    trust: &Trust,
    max_bytes: u64,
) -> Result<Option<Vec<u8>>, SecureDirError> {
    let Some((file, size)) = open_checked(dir, name, trust)? else {
        return Ok(None);
    };
    if size > max_bytes {
        return Err(SecureDirError::TooLarge { size, max: max_bytes });
    }
    let mut bytes = Vec::with_capacity(reserve(size));
    // One byte more than allowed, so that a file that grew after its size
    // was read is noticed rather than silently cut short.
    file.take(max_bytes.saturating_add(1)).read_to_end(&mut bytes).map_err(read_error)?;
    let read = bytes.len() as u64;
    if read > max_bytes {
        return Err(SecureDirError::TooLarge { size: read, max: max_bytes });
    }
    Ok(Some(bytes))
}

/// Reads the end of `dir\name`: at most its last `max_bytes` bytes (the
/// whole file when it is shorter). For the service log. The same checks as
/// [`read_file`]; `Ok(None)` when the file or the folder is not there. The
/// result may start in the middle of a line, or of a UTF-8 sequence.
pub fn read_tail(
    dir: &Path,
    name: &str,
    trust: &Trust,
    max_bytes: u64,
) -> Result<Option<Vec<u8>>, SecureDirError> {
    let Some((mut file, size)) = open_checked(dir, name, trust)? else {
        return Ok(None);
    };
    file.seek(SeekFrom::Start(size.saturating_sub(max_bytes))).map_err(read_error)?;
    let mut bytes = Vec::with_capacity(reserve(size.min(max_bytes)));
    file.take(max_bytes).read_to_end(&mut bytes).map_err(read_error)?;
    Ok(Some(bytes))
}

/// Replaces `dir\name` with a file holding `bytes`, or creates it. The
/// folder must pass [`check_dir`] and is never created here. The bytes go
/// into a new file `<name>.tmp` (created with [`create_new_file`], so with
/// its owner and a protected DACL for `kind`; a leftover of that name from
/// an interrupted write is removed first, the entry itself, no link
/// followed), are flushed to disk, and the file is then moved over `name`
/// in one step, never by copying. While another handle has the old file
/// open the move is tried again for half a second ([`MOVE_RETRIES`]). On
/// failure the temporary file is removed and the old file is left as it
/// was.
pub fn write_file(
    dir: &Path,
    name: &str,
    trust: &Trust,
    kind: Kind,
    bytes: &[u8],
) -> Result<(), SecureDirError> {
    let target = entry_path(dir, name)?;
    let temporary = entry_path(dir, &format!("{name}.tmp"))?;
    let _serial = WRITE_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    check_dir(dir, trust)?;
    match std::fs::remove_file(&temporary) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(source) => {
            let action = "written: a leftover temporary file next to it cannot be removed";
            return Err(SecureDirError::Io { action, source });
        }
    }
    let mut file = create_new_file(&temporary, trust, kind)?;
    let written = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|source| SecureDirError::Io { action: "written", source });
    // The file was opened with no sharing, so it is closed before the move.
    drop(file);
    let moved = written.and_then(|()| {
        move_when_free(&temporary, &target, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)
    });
    if moved.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    moved
}

/// Appends `line` and a line feed to the data folder's file `dir\name`, in
/// one write call. Line breaks inside `line` are replaced by spaces, so one
/// call is one line. The folder must pass [`check_dir`] and is never created
/// here. An existing file is opened without following a link, for appending
/// only, and must pass the file check on that handle; a missing one is
/// created with [`create_new_file`] for [`Kind::Data`]. When the file is
/// larger than `max_bytes` it is first closed and renamed to `<name>.1`
/// (replacing an older one), and a new file is started.
pub fn append_line(
    dir: &Path,
    name: &str,
    trust: &Trust,
    max_bytes: u64,
    line: &str,
) -> Result<(), SecureDirError> {
    let path = entry_path(dir, name)?;
    let older = entry_path(dir, &format!("{name}.1"))?;
    let _serial = APPEND_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    check_dir(dir, trust)?;
    let mut file = match open_for_append(&path) {
        Ok(file) => {
            if check_open_file(&file, trust)? > max_bytes {
                drop(file);
                move_entry(&path, &older, MOVEFILE_REPLACE_EXISTING)?;
                create_new_file(&path, trust, Kind::Data)?
            } else {
                file
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => create_new_file(&path, trust, Kind::Data)?,
        Err(e) => return Err(SecureDirError::Open(e)),
    };
    let mut text = gt_core::text::one_line(line);
    text.push('\n');
    let failed = |source| SecureDirError::Io { action: "written", source };
    let written = file.write(text.as_bytes()).map_err(failed)?;
    if written != text.len() {
        return Err(failed(std::io::Error::new(ErrorKind::WriteZero, "the line was cut short")));
    }
    Ok(())
}

/// Renames the entry at `path` (a file, a folder, or a link itself, never
/// what a link points at) to `new_name` in the same folder. Never replaces
/// anything ([`SecureDirError::AlreadyExists`] when the name is taken) and
/// never copies. For install, which sets an untrusted data folder aside.
pub fn rename_entry_aside(path: &Path, new_name: &str) -> Result<(), SecureDirError> {
    let parent = path.parent().ok_or_else(|| SecureDirError::BadName(new_name.to_owned()))?;
    move_entry(path, &entry_path(parent, new_name)?, MOVE_FILE_FLAGS(0))
}

/// Sixteen hexadecimal digits that cannot be predicted, for names that must
/// not collide with one prepared in advance. The source is the operating
/// system's random number generator, through the keys std's `RandomState`
/// is seeded with; the time and the process id are mixed in.
pub fn random_suffix() -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    format!("{:016x}", RandomState::new().hash_one((nanos, std::process::id())))
}
