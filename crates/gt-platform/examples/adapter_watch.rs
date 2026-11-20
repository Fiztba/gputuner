//! Watches the present display adapters and prints what Windows says about
//! them, with the time, until Ctrl+C ends the process.
//!
//! It only listens: it stops, starts and changes nothing. Run from an
//! administrator terminal, it holds each adapter's display interface open
//! (with no access rights) and is asked before an adapter stops; run as an
//! ordinary user, it hears of a stop only after the adapter has gone.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gt_platform::adapter_watch::{AdapterWatch, WatchReport};

/// The time of day in UTC, to the millisecond.
fn now() -> String {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let ms = since.as_millis() % 86_400_000;
    format!(
        "{:02}:{:02}:{:02}.{:03} UTC",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

fn print_report(report: &WatchReport) {
    for id in &report.warned {
        println!("{}  held open, asked before a stop: {id}", now());
    }
    for (id, reason) in &report.late {
        println!("{}  told only after the fact: {id}: {reason}", now());
    }
}

fn main() {
    let adapters = match gt_platform::devices::enumerate_display_adapters() {
        Ok(adapters) => adapters,
        Err(error) => {
            eprintln!("The display adapters could not be listed: {error}");
            std::process::exit(1);
        }
    };
    let ids: Vec<String> = adapters.into_iter().map(|a| a.instance_id).collect();
    let handler = Box::new(|event, id: Option<&str>| {
        println!("{}  {event:?}  {}", now(), id.unwrap_or("(an adapter this watch does not know)"));
    });
    let (watch, report) = match AdapterWatch::start(&ids, handler) {
        Ok(started) => started,
        Err(error) => {
            eprintln!("The watch could not start: {error}");
            std::process::exit(1);
        }
    };
    println!("{}  watching {} display adapter(s); Ctrl+C ends it", now(), ids.len());
    print_report(&report);
    let mut last = report;
    loop {
        std::thread::sleep(Duration::from_millis(250));
        let report = watch.report();
        if report != last {
            println!("{}  the watch now holds:", now());
            print_report(&report);
            last = report;
        }
    }
}
