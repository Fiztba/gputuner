use std::path::PathBuf;

use gt_platform::secure_dir::Kind;

use super::*;

#[test]
fn the_date_and_time_are_utc_and_zero_padded() {
    assert_eq!(utc_date_time(0), "1970-01-01T00:00:00Z");
    assert_eq!(utc_date_time(59), "1970-01-01T00:00:59Z");
    assert_eq!(utc_date_time(86_399), "1970-01-01T23:59:59Z");
    assert_eq!(utc_date_time(86_400), "1970-01-02T00:00:00Z");
    // The example in the brief.
    assert_eq!(utc_date_time(1_794_405_802), "2026-11-11T14:03:22Z");
    assert_eq!(utc_date_time(946_684_799), "1999-12-31T23:59:59Z");
    assert_eq!(utc_date_time(946_684_800), "2000-01-01T00:00:00Z");
}

#[test]
fn leap_years_follow_the_calendar() {
    // 2000 is a leap year (divisible by 400), 2100 is not.
    assert_eq!(utc_date_time(951_782_400), "2000-02-29T00:00:00Z");
    assert_eq!(utc_date_time(951_868_800), "2000-03-01T00:00:00Z");
    assert_eq!(utc_date_time(1_709_164_800), "2024-02-29T00:00:00Z");
    assert_eq!(utc_date_time(1_709_251_200), "2024-03-01T00:00:00Z");
    assert_eq!(utc_date_time(1_740_787_200), "2025-03-01T00:00:00Z");
    assert_eq!(utc_date_time(4_107_542_400), "2100-03-01T00:00:00Z");
    assert!(is_leap(2024) && is_leap(2000) && !is_leap(2100) && !is_leap(2026));
    // Every day of a leap year and of an ordinary one comes out once, in order.
    for (first_day, length) in [(19_723u64, 366u64), (20_089, 365)] {
        let mut previous = (0, 0, 0);
        for day in first_day..first_day + length {
            let date = date_from_days(day);
            assert!(date > previous, "{date:?} after {previous:?}");
            assert!((1..=12).contains(&date.1) && (1..=31).contains(&date.2), "{date:?}");
            previous = date;
        }
        assert_eq!((previous.1, previous.2), (12, 31));
    }
}

#[test]
fn a_time_beyond_four_digit_years_does_not_run_away() {
    assert_eq!(utc_date_time(LAST_SECOND), "9999-12-31T23:59:59Z");
    assert_eq!(utc_date_time(u64::MAX), "9999-12-31T23:59:59Z");
}

#[test]
fn a_line_is_date_program_and_text_on_one_line() {
    assert_eq!(
        format_line(1_794_405_802, "starting: version 0.1.0"),
        "2026-11-11T14:03:22Z gputuner-service starting: version 0.1.0"
    );
    // A line separator is no control character and still ends a line in
    // some viewers; it becomes a space like the breaks.
    let separated = format_line(0, "first\u{2028}second\u{2029}third\u{202e}fourth");
    assert!(separated.ends_with("first second third fourth"), "{separated}");
    let broken = format_line(0, "first\r\nsecond\nthird\rfourth");
    assert_eq!(broken, "1970-01-01T00:00:00Z gputuner-service first  second third fourth");
    assert!(!broken.contains(['\r', '\n']));
}

#[test]
fn a_panic_is_logged_with_thread_message_and_location() {
    assert_eq!(
        panic_line("gt-sampler", "index out of bounds", "src/sampler.rs:12:5"),
        "panic in thread gt-sampler: index out of bounds at src/sampler.rs:12:5"
    );
    let text: Box<dyn std::any::Any + Send> = Box::new("plain");
    let owned: Box<dyn std::any::Any + Send> = Box::new(String::from("owned"));
    let other: Box<dyn std::any::Any + Send> = Box::new(7u32);
    assert_eq!(panic_message(text.as_ref()), "plain");
    assert_eq!(panic_message(owned.as_ref()), "owned");
    assert_eq!(panic_message(other.as_ref()), "(a panic without a message)");
}

#[test]
fn a_panic_that_repeats_is_logged_ever_more_rarely() {
    assert_eq!(repeat_note(1), Some(String::new()));
    let logged: Vec<u64> = (1..=1_000).filter(|count| repeat_note(*count).is_some()).collect();
    assert_eq!(logged, [1, 2, 4, 8, 16, 32, 64, 128, 256, 512]);
    assert_eq!(repeat_note(8).unwrap(), " (panic number 8 at this place)");
    assert_eq!(repeat_note(0), None);

    let place = format!("test-thread {}", secure_dir::random_suffix());
    assert_eq!((count_panic(&place), count_panic(&place), count_panic(&place)), (1, 2, 3));
}

#[test]
fn a_line_clients_can_cause_is_logged_at_most_once_a_minute_with_what_was_left_out() {
    let throttle = Throttle::new();
    let start = Instant::now();
    let at = |seconds: u64| start + Duration::from_secs(seconds);
    // The first is logged; the rest of that minute is counted and left out.
    assert_eq!(throttle.pass(at(0)), Some(0));
    for second in 1..60 {
        assert_eq!(throttle.pass(at(second)), None, "second {second}");
    }
    // A minute later the next is logged, and says what was left out.
    assert_eq!(throttle.pass(at(60)), Some(59));
    assert_eq!(throttle.pass(at(61)), None);
    assert_eq!(throttle.pass(at(500)), Some(1));
    // Nothing happened for a while: nothing was left out.
    assert_eq!(throttle.pass(at(1_000)), Some(0));
    // A clock reading from before the last line leaves the line out.
    assert_eq!(throttle.pass(at(999)), None);

    // However often it is asked, one line reaches the log, and the text of a
    // line that is left out is never even built.
    let throttle = Throttle::new();
    let marker = format!("throttle-test-{}", secure_dir::random_suffix());
    let mut built = 0;
    for _ in 0..1_000 {
        throttle.line(|| {
            built += 1;
            format!("{marker} a client was turned away")
        });
    }
    assert_eq!(built, 1);
    assert_eq!(capture::containing(&marker).len(), 1);
}

#[test]
fn a_thread_logs_again_after_a_write_of_its_own_ended_in_a_panic() {
    // The flag that keeps the panic hook from logging through a lock its own
    // thread holds is cleared however the write ends.
    let ended = std::thread::spawn(|| {
        let caught = std::panic::catch_unwind(|| {
            WRITING.with(|writing| writing.set(true));
            let _writing = Writing;
            panic!("a write that fails half-way");
        });
        (caught.is_err(), WRITING.with(Cell::get))
    })
    .join()
    .unwrap();
    assert_eq!(ended, (true, false));
}

fn temp_dir(name: &str) -> PathBuf {
    let unique = secure_dir::random_suffix();
    std::env::temp_dir().join(format!("gt-service-log-{}-{name}-{unique}", std::process::id()))
}

fn log_text(dir: &Path, trust: &Trust) -> String {
    let bytes = secure_dir::read_file(dir, gt_platform::SERVICE_LOG_NAME, trust, MAX_LOG_BYTES * 2)
        .unwrap()
        .expect("the log file");
    String::from_utf8(bytes).unwrap()
}

#[test]
fn lines_wait_while_the_folder_is_missing_and_are_written_in_order_once_it_exists() {
    let dir = temp_dir("waiting");
    let trust = Trust::with_current_user().unwrap();
    let mut waiting = vec![format_line(1, "one"), format_line(2, "two")];
    write_waiting(&dir, &trust, &mut waiting);
    assert_eq!(waiting.len(), 2, "nothing is dropped while the folder is missing");
    assert!(!dir.exists(), "the log never creates the data folder");

    // Only the newest lines are kept while waiting.
    let mut many: Vec<String> = (0..MAX_WAITING as u64 + 10).map(|n| format_line(n, "x")).collect();
    write_waiting(&dir, &trust, &mut many);
    assert_eq!(many.len(), MAX_WAITING);
    assert_eq!(many.last().unwrap(), &format_line(MAX_WAITING as u64 + 9, "x"));

    assert!(secure_dir::ensure_dir(&dir, &trust, Kind::Data).unwrap());
    waiting.push(format_line(3, "three\nstill three"));
    write_waiting(&dir, &trust, &mut waiting);
    assert!(waiting.is_empty());
    assert_eq!(
        log_text(&dir, &trust),
        "1970-01-01T00:00:01Z gputuner-service one\n\
         1970-01-01T00:00:02Z gputuner-service two\n\
         1970-01-01T00:00:03Z gputuner-service three still three\n"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn nothing_is_written_to_a_folder_that_is_not_trusted() {
    // A folder this test made the ordinary way: owned by the account that
    // runs the tests, which the machine rule does not accept unless the
    // tests run elevated (the owner is then Administrators).
    let dir = temp_dir("untrusted");
    std::fs::create_dir(&dir).unwrap();
    let machine = Trust::machine();
    let mut waiting = vec![format_line(1, "one")];
    write_waiting(&dir, &machine, &mut waiting);
    if secure_dir::check_dir(&dir, &machine).is_err() {
        assert!(waiting.is_empty(), "lines for an untrusted folder are dropped, not kept");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "nothing was created");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_log_is_rotated_at_its_size_limit_and_keeps_one_older_file() {
    let dir = temp_dir("rotate");
    let trust = Trust::with_current_user().unwrap();
    assert!(secure_dir::ensure_dir(&dir, &trust, Kind::Data).unwrap());
    // One line of 1 KiB at a time, enough of them to pass the limit once.
    let filler = "x".repeat(1_000);
    let count = MAX_LOG_BYTES / 1_000 + 20;
    for n in 0..count {
        let mut waiting = vec![format_line(n, &filler)];
        write_waiting(&dir, &trust, &mut waiting);
        assert!(waiting.is_empty());
    }
    let older = dir.join(format!("{}.1", gt_platform::SERVICE_LOG_NAME));
    assert!(older.is_file(), "the full log was renamed, not emptied");
    let current = log_text(&dir, &trust);
    assert!((current.len() as u64) < MAX_LOG_BYTES);
    assert!(current.ends_with(&format!("{}\n", format_line(count - 1, &filler))));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_logged_line_is_captured_for_tests_and_never_reaches_the_real_data_folder() {
    assert!(!TO_FILE.load(Ordering::Relaxed), "unit tests must not write the machine's log");
    let marker = format!("log-test-{}", secure_dir::random_suffix());
    line(&format!("{marker}\nsecond half"));
    fatal(&format!("{marker} fatal"));
    let captured = capture::containing(&marker);
    assert_eq!(captured.len(), 2);
    assert!(captured[0].ends_with(&format!("gputuner-service {marker} second half")));
    assert!(captured[1].ends_with("fatal"));
}
