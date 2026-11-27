//! The service's one log: `service.log` in the data folder.
//!
//! Every line is `<UTC date and time> gputuner-service <text>`, formatted in
//! memory and written in one call through the trust gate of
//! [`gt_platform::secure_dir`]. The log never creates the data folder: that
//! is the engine's or install's job. While the folder is missing, the newest
//! lines wait in memory and are written once it is there. When the folder
//! cannot be located, fails the trust check or may not be written by this
//! process, nothing is written there, and that is never an error for the
//! caller.
//!
//! With `--console` every line also goes to standard error. A line that
//! says why the service stops with an error ([`fatal`]) also goes to the
//! Windows Application event log, so that a trace exists when the data
//! folder cannot be used.
//!
//! Lines that any client can cause go through a [`Throttle`], so that no
//! client can fill the log, and push everything else out of it, by
//! repeating what it does.

use std::cell::Cell;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gt_platform::secure_dir::{self, Trust};

/// At this size the log is renamed to `service.log.1` and a new one started.
pub const MAX_LOG_BYTES: u64 = 256 * 1024;
/// The program name every line carries after its date and time.
const PROGRAM: &str = "gputuner-service";
/// How many lines wait in memory at most while the data folder is missing.
const MAX_WAITING: usize = 64;
/// The last second a four-digit year can show: 9999-12-31T23:59:59Z.
const LAST_SECOND: u64 = 253_402_300_799;
/// How many places that panicked are remembered, to keep repeats short.
const MAX_PANIC_PLACES: usize = 64;
/// How long a kind of line that clients can cause stays quiet after one of
/// its kind was logged.
const QUIET_FOR: Duration = Duration::from_secs(60);

/// Whether lines also go to standard error (`--console`).
static CONSOLE: AtomicBool = AtomicBool::new(false);
/// Whether lines go to the log file at all. Off in the unit tests, which
/// must never write under the real data folder.
static TO_FILE: AtomicBool = AtomicBool::new(!cfg!(test));
/// Lines not written yet because the data folder is missing, oldest first.
static WAITING: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// How often each place has panicked: `(thread and location, count)`.
static PANIC_PLACES: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());

thread_local! {
    /// Set while this thread is writing to the log file, so that a panic in
    /// the middle of it is not logged through the lock the thread holds.
    static WRITING: Cell<bool> = const { Cell::new(false) };
}

/// Sends every later line to standard error as well. For `--console`.
pub fn also_to_standard_error() {
    CONSOLE.store(true, Ordering::Relaxed);
}

/// Whether lines also go to standard error.
pub fn is_console() -> bool {
    CONSOLE.load(Ordering::Relaxed)
}

fn is_leap(year: u64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// The UTC date `days` days after 1970-01-01, as year, month and day. Pure.
fn date_from_days(mut days: u64) -> (u64, u64, u64) {
    let mut year = 1970;
    loop {
        let length = if is_leap(year) { 366 } else { 365 };
        if days < length {
            break;
        }
        days -= length;
        year += 1;
    }
    let february = if is_leap(year) { 29 } else { 28 };
    let mut month = 1;
    for length in [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31] {
        if days < length {
            break;
        }
        days -= length;
        month += 1;
    }
    (year, month, days + 1)
}

/// `unix_s` seconds after the Unix epoch as a UTC date and time, like
/// `2026-11-11T14:03:22Z`. Pure. A time after the year 9999 is shown as the
/// last second of that year.
pub fn utc_date_time(unix_s: u64) -> String {
    let unix_s = unix_s.min(LAST_SECOND);
    let (year, month, day) = date_from_days(unix_s / 86_400);
    let second_of_day = unix_s % 86_400;
    let (hour, minute, second) =
        (second_of_day / 3_600, second_of_day / 60 % 60, second_of_day % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// One log line without its line feed: the date and time, the program name
/// and `text`, in which every line break has become a space, and so has
/// every other character that would make it read as more than one line
/// ([`gt_core::text::one_line`]). Pure.
pub fn format_line(unix_s: u64, text: &str) -> String {
    format!("{} {PROGRAM} {}", utc_date_time(unix_s), gt_core::text::one_line(text))
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// Writes the waiting lines to the log in `dir`, oldest first, and takes
/// the written ones off the list. While `dir` is missing the lines stay,
/// the newest [`MAX_WAITING`] of them; after any other failure (the folder
/// is not trusted, or this process may not write in it) they are dropped,
/// because they will never be written there. Never creates `dir`.
fn write_waiting(dir: &Path, trust: &Trust, waiting: &mut Vec<String>) {
    let mut written = 0;
    let mut missing = false;
    for line in waiting.iter() {
        let appended =
            secure_dir::append_line(dir, gt_platform::SERVICE_LOG_NAME, trust, MAX_LOG_BYTES, line);
        match appended {
            Ok(()) => written += 1,
            Err(error) => {
                missing = error.is_not_found();
                break;
            }
        }
    }
    if missing {
        waiting.drain(..written);
        let extra = waiting.len().saturating_sub(MAX_WAITING);
        waiting.drain(..extra);
    } else {
        waiting.clear();
    }
}

/// Takes this thread's "is writing to the log file" mark away again when it
/// is dropped, also when the write ends in a panic.
struct Writing;

impl Drop for Writing {
    fn drop(&mut self) {
        WRITING.with(|writing| writing.set(false));
    }
}

/// Appends an already formatted line to the service log in the data folder.
fn to_file(formatted: String) {
    // A panic while this thread writes a line is logged by the panic hook,
    // which lands here again: it must not wait for the lock held below.
    if WRITING.with(|writing| writing.replace(true)) {
        return;
    }
    let _writing = Writing;
    let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    waiting.push(formatted);
    match gt_platform::dirs::machine_data_dir() {
        Ok(dir) => write_waiting(&dir, &Trust::machine(), &mut waiting),
        // No path, no log file. A path that cannot be worked out now will
        // not be worked out later either.
        Err(_) => waiting.clear(),
    }
}

/// Writes one line to the service log, and to standard error in console
/// mode. Line breaks in `text` become spaces. Never fails and never panics:
/// what cannot be written is dropped.
pub fn line(text: &str) {
    let formatted = format_line(unix_now(), text);
    if is_console() {
        // `eprintln!` would panic when standard error cannot be written.
        let _ = writeln!(std::io::stderr().lock(), "{formatted}");
    }
    #[cfg(test)]
    capture::keep(&formatted);
    if TO_FILE.load(Ordering::Relaxed) {
        to_file(formatted);
    }
}

/// Logs why the service stops with an error: [`line`], and, when the
/// service runs under the service control manager, one error event in the
/// Windows Application event log, so that a trace exists when the data
/// folder cannot be used. A `--console` run has standard error for that and
/// leaves the event log alone, and so do the unit tests.
pub fn fatal(text: &str) {
    line(text);
    if !cfg!(test) && !is_console() {
        gt_platform::event_log::report_error(gt_platform::SERVICE_NAME, text);
    }
}

/// Keeps one kind of log line that any client can cause (a connection that
/// is turned away, a token that cannot be read) from filling the log: the
/// first is logged, and after that at most one a minute, which says how many
/// were left out in between.
#[derive(Debug, Default)]
pub struct Throttle {
    /// When a line of this kind was last logged, and how many have been
    /// left out since.
    state: Mutex<(Option<Instant>, u64)>,
}

impl Throttle {
    /// A throttle that has logged nothing yet.
    pub const fn new() -> Self {
        Self { state: Mutex::new((None, 0)) }
    }

    /// Counts one more occurrence, at `now`. `Some(left_out)` when it is to
    /// be logged, with the number of occurrences left out since the one
    /// logged before; `None` when this one is left out too.
    fn pass(&self, now: Instant) -> Option<u64> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let (logged, left_out) = &mut *state;
        if logged.is_some_and(|at| now.saturating_duration_since(at) < QUIET_FOR) {
            *left_out = left_out.saturating_add(1);
            return None;
        }
        *logged = Some(now);
        Some(std::mem::take(left_out))
    }

    /// Logs the line `text` gives, unless a line of this kind was logged
    /// within the last minute. `text` is only called for a line that is
    /// logged.
    pub fn line(&self, text: impl FnOnce() -> String) {
        match self.pass(Instant::now()) {
            None => {}
            Some(0) => line(&text()),
            Some(left_out) => {
                line(&format!("{} ({left_out} more like it were not logged in between)", text()));
            }
        }
    }
}

/// The text of a panic's payload, when it is one of the two usual kinds.
fn panic_message(payload: &(dyn std::any::Any + Send)) -> &str {
    if let Some(text) = payload.downcast_ref::<&str>() {
        text
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text
    } else {
        "(a panic without a message)"
    }
}

/// The log line for a panic: thread, message and location. Pure.
pub fn panic_line(thread: &str, message: &str, location: &str) -> String {
    format!("panic in thread {thread}: {message} at {location}")
}

/// What to add to the line of a panic that happened for the `count`-th time
/// in the same thread and place, or `None` when that occurrence is not
/// logged. The first is logged plainly, then every time the count doubles,
/// so a pass that panics every second fills a few lines and not the log.
/// Pure.
pub fn repeat_note(count: u64) -> Option<String> {
    match count {
        1 => Some(String::new()),
        count if count.is_power_of_two() => Some(format!(" (panic number {count} at this place)")),
        _ => None,
    }
}

/// Counts one more panic at `place` and returns the new count.
fn count_panic(place: &str) -> u64 {
    let mut places = PANIC_PLACES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, count)) = places.iter_mut().find(|(known, _)| known == place) {
        *count += 1;
        return *count;
    }
    if places.len() >= MAX_PANIC_PLACES {
        places.clear();
    }
    places.push((place.to_string(), 1));
    1
}

/// Makes every panic in the process leave a line in the log: the thread's
/// name, the message and the location. Panics that are caught (one request,
/// one backend call, one sampling pass) are logged the same way; one that
/// repeats in the same place is logged at its first, second, fourth, eighth
/// occurrence and so on.
pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("(unnamed)");
        let location = match info.location() {
            Some(at) => format!("{}:{}:{}", at.file(), at.line(), at.column()),
            None => "an unknown location".to_string(),
        };
        if let Some(note) = repeat_note(count_panic(&format!("{name} {location}"))) {
            let text = panic_line(name, panic_message(info.payload()), &location);
            line(&format!("{text}{note}"));
        }
    }));
}

/// The lines logged while the unit tests run, for tests that check what was
/// logged. Shared by every test in the process.
#[cfg(test)]
pub mod capture {
    use std::sync::{Mutex, PoisonError};

    static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());
    const MOST: usize = 4_000;

    pub(super) fn keep(line: &str) {
        let mut lines = LINES.lock().unwrap_or_else(PoisonError::into_inner);
        if lines.len() >= MOST {
            lines.drain(..MOST / 2);
        }
        lines.push(line.to_string());
    }

    /// Every captured line that contains `needle`.
    pub fn containing(needle: &str) -> Vec<String> {
        let lines = LINES.lock().unwrap_or_else(PoisonError::into_inner);
        lines.iter().filter(|line| line.contains(needle)).cloned().collect()
    }
}

#[cfg(test)]
mod tests;
