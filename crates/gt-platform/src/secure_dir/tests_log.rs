//! Tests of appending to the log, rotating it and reading its end.

use std::fs;

use super::tests::{me, Scratch};
use super::*;

const LOG: &str = "service.log";

fn log_dir(name: &str) -> (Scratch, std::path::PathBuf, Trust) {
    let (trust, _) = me();
    let scratch = Scratch::new(name);
    let dir = scratch.join("GPUTuner2");
    assert!(ensure_dir(&dir, &trust, Kind::Data).unwrap());
    (scratch, dir, trust)
}

#[test]
fn lines_are_appended_one_per_call() {
    let (_scratch, dir, trust) = log_dir("append");
    append_line(&dir, LOG, &trust, 1024, "first").unwrap();
    append_line(&dir, LOG, &trust, 1024, "second\r\nstill second").unwrap();
    append_line(&dir, LOG, &trust, 1024, "").unwrap();
    append_line(&dir, LOG, &trust, 1024, "third").unwrap();
    let text = fs::read_to_string(dir.join(LOG)).unwrap();
    assert_eq!(text, "first\nsecond  still second\n\nthird\n");
    // The log passes the file check it was written through, and no Users
    // entry is on it.
    assert_eq!(check_file(&dir.join(LOG), &trust).unwrap(), text.len() as u64);
    assert_eq!(read_file(&dir, LOG, &trust, 1024).unwrap().unwrap(), text.as_bytes());
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
}

#[test]
fn the_end_of_the_log_is_read_up_to_a_limit() {
    let (_scratch, dir, trust) = log_dir("tail");
    assert_eq!(read_tail(&dir, LOG, &trust, 8).unwrap(), None);
    append_line(&dir, LOG, &trust, 1024, "0123456789").unwrap();
    append_line(&dir, LOG, &trust, 1024, "abcdef").unwrap();
    assert_eq!(read_tail(&dir, LOG, &trust, 8).unwrap().unwrap(), b"\nabcdef\n");
    assert_eq!(read_tail(&dir, LOG, &trust, 7).unwrap().unwrap(), b"abcdef\n");
    assert_eq!(read_tail(&dir, LOG, &trust, 0).unwrap().unwrap(), b"");
    let whole = b"0123456789\nabcdef\n";
    assert_eq!(read_tail(&dir, LOG, &trust, 18).unwrap().unwrap(), whole);
    assert_eq!(read_tail(&dir, LOG, &trust, u64::MAX).unwrap().unwrap(), whole);
    // A reader that holds the log open does not stop the next line.
    let reader = fs::File::open(dir.join(LOG)).unwrap();
    append_line(&dir, LOG, &trust, 1024, "more").unwrap();
    drop(reader);
    assert_eq!(read_tail(&dir, LOG, &trust, 5).unwrap().unwrap(), b"more\n");
}

#[test]
fn a_log_past_its_limit_is_set_aside_and_started_afresh() {
    let (_scratch, dir, trust) = log_dir("rotate");
    let older = dir.join("service.log.1");
    // 40 bytes per line; the limit is 100 bytes.
    let line = |n: u32| format!("{n:039}");
    for n in 0..3 {
        append_line(&dir, LOG, &trust, 100, &line(n)).unwrap();
    }
    assert_eq!(fs::metadata(dir.join(LOG)).unwrap().len(), 120);
    assert!(!older.exists(), "the size is judged before a line is written, not after");
    // The file is now past the limit: the next line starts a new one.
    append_line(&dir, LOG, &trust, 100, &line(3)).unwrap();
    assert_eq!(fs::read_to_string(dir.join(LOG)).unwrap(), format!("{}\n", line(3)));
    let first = format!("{}\n{}\n{}\n", line(0), line(1), line(2));
    assert_eq!(fs::read_to_string(&older).unwrap(), first);
    // Both files pass the file check: the new one was created protected,
    // the old one kept its own protection through the rename.
    check_file(&dir.join(LOG), &trust).unwrap();
    check_file(&older, &trust).unwrap();
    // The next rotation replaces the older file rather than piling up.
    for n in 4..7 {
        append_line(&dir, LOG, &trust, 100, &line(n)).unwrap();
    }
    assert_eq!(fs::read_to_string(dir.join(LOG)).unwrap(), format!("{}\n", line(6)));
    let second = format!("{}\n{}\n{}\n", line(3), line(4), line(5));
    assert_eq!(fs::read_to_string(&older).unwrap(), second);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    // Exactly at the limit is not past it.
    append_line(&dir, LOG, &trust, 40, "x").unwrap();
    assert_eq!(fs::metadata(dir.join(LOG)).unwrap().len(), 42);
}

/// A log at `dir` set aside once, so that `service.log.1` is there, and
/// then past its limit of 100 bytes again (three lines of 40 bytes).
fn rotated_and_full(dir: &std::path::Path, trust: &Trust) {
    let line = |n: u32| format!("{n:039}");
    for n in 0..6 {
        append_line(dir, LOG, trust, 100, &line(n)).unwrap();
    }
    assert!(dir.join("service.log.1").exists());
    assert_eq!(fs::metadata(dir.join(LOG)).unwrap().len(), 120);
}

/// Brief P47-P, finding 13: the rotation had no retry, so a reader that
/// held `service.log.1` open for a moment made it fail, and the log's
/// caller dropped the lines that were waiting. It now waits for the reader
/// as a save does.
#[test]
fn a_rotation_waits_for_a_reader_of_the_older_log() {
    let (_scratch, dir, trust) = log_dir("rotate-reader");
    rotated_and_full(&dir, &trust);
    let reader = fs::File::open(dir.join("service.log.1")).unwrap();
    let releasing = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        drop(reader);
    });
    append_line(&dir, LOG, &trust, 100, "after the reader").unwrap();
    releasing.join().unwrap();
    assert_eq!(fs::read_to_string(dir.join(LOG)).unwrap(), "after the reader\n");
    assert!(fs::read_to_string(dir.join("service.log.1")).unwrap().starts_with(&format!("{:039}\n", 3)));
}

/// A rotation that still cannot be made loses no line: the log grows on
/// past its size, says so once, and is bounded at twice its size; it is set
/// aside as soon as it can be.
#[test]
fn a_rotation_that_cannot_be_made_loses_no_line_and_the_growth_is_bounded() {
    let (_scratch, dir, trust) = log_dir("rotate-held");
    rotated_and_full(&dir, &trust);
    let reader = fs::File::open(dir.join("service.log.1")).unwrap();
    append_line(&dir, LOG, &trust, 100, "kept one").unwrap();
    let text = fs::read_to_string(dir.join(LOG)).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 5, "{text}");
    assert!(lines[3].contains("could not be set aside as service.log.1"), "{}", lines[3]);
    assert!(lines[3].contains("up to 200 bytes"), "{}", lines[3]);
    assert_eq!(lines[4], "kept one");
    // Past twice its size: the line is refused, the file left as it is.
    let before = fs::metadata(dir.join(LOG)).unwrap().len();
    assert!(before > 200);
    let begun = std::time::Instant::now();
    assert!(append_line(&dir, LOG, &trust, 100, "refused").is_err());
    // Tried once, not waited for again so soon after the last failure.
    assert!(begun.elapsed() < super::store::MOVE_RETRY_PAUSE * super::store::MOVE_RETRIES);
    assert_eq!(fs::metadata(dir.join(LOG)).unwrap().len(), before);
    // The reader is gone: the next line sets the log aside.
    drop(reader);
    append_line(&dir, LOG, &trust, 100, "after").unwrap();
    assert_eq!(fs::read_to_string(dir.join(LOG)).unwrap(), "after\n");
    assert!(fs::read_to_string(dir.join("service.log.1")).unwrap().contains("kept one\n"));
}

#[test]
fn threads_logging_at_once_lose_no_line() {
    let (_scratch, dir, trust) = log_dir("threads");
    let workers: Vec<_> = (0..8)
        .map(|worker| {
            let (dir, trust) = (dir.clone(), trust.clone());
            std::thread::spawn(move || {
                for n in 0..25 {
                    append_line(&dir, LOG, &trust, 1024 * 1024, &format!("{worker}-{n}")).unwrap();
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
    let text = fs::read_to_string(dir.join(LOG)).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 200);
    lines.sort_unstable();
    lines.dedup();
    assert_eq!(lines.len(), 200, "every line is whole and there once");
}
