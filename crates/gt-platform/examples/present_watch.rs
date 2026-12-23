//! Which programs present, and which of Windows' two reporters sees them:
//! for "Milestone 5: the overlay" in `docs/ARCHITECTURE.md`. Run from an
//! administrator terminal, with the length in seconds (60 when not given).
//! It starts one event tracing session of its own and ends it; it changes
//! nothing else.
//!
//! For each program with at least five frames in the last second, a line a
//! second: its frame rate, the presents its own calls made (`calls`), those
//! the graphics kernel saw (`kernel`), and whether its window has the
//! screen to itself.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gt_core::frames::{FrameTimes, PresentLog};
use gt_platform::front;
use gt_platform::present_trace::PresentTrace;

const NAME: &str = "GPUTuner2 present watch";

fn main() {
    let seconds = std::env::args().nth(1).and_then(|text| text.parse().ok()).unwrap_or(60u64);
    let logs: Arc<Mutex<BTreeMap<u32, PresentLog>>> = Arc::default();
    let seen = Arc::clone(&logs);
    let trace = PresentTrace::start(
        NAME,
        Box::new(move |present| {
            let mut logs = seen.lock().unwrap();
            logs.entry(present.pid).or_default().add(present.from, present.picture, present.at);
        }),
    );
    let trace = match trace {
        Ok(trace) => trace,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    };
    println!("time  program                          FPS  calls kernel  1% low");
    let begun = Instant::now();
    let mut kept: BTreeMap<u32, (u32, u64, FrameTimes)> = BTreeMap::new();
    while begun.elapsed() < Duration::from_secs(seconds) {
        std::thread::sleep(Duration::from_secs(1));
        trace.flush();
        std::thread::sleep(Duration::from_millis(50));
        let front = front::front();
        for (pid, log) in logs.lock().unwrap().iter_mut() {
            let (series, after, times) = kept.entry(*pid).or_default();
            let new = log.since(*series, *after);
            if new.series != *series {
                times.clear();
            }
            (*series, *after) = (new.series, new.next);
            times.add(&new.frames_us);
            if new.frames_us.len() < 5 {
                continue;
            }
            let (calls, kernel) = log.rates();
            let name = front::program_of(*pid)
                .and_then(|file| Some(file.file_name()?.to_string_lossy().into_owned()))
                .unwrap_or_else(|| pid.to_string());
            let place = match &front {
                Some(front) if front.pid == *pid && front.full_screen => "in front, full screen",
                Some(front) if front.pid == *pid => "in front",
                _ => "",
            };
            println!(
                "{:>4}  {name:<30} {:>5.0} {calls:>6} {kernel:>6}  {:>6}  {place}",
                begun.elapsed().as_secs(),
                times.fps().unwrap_or(0.0),
                times.low_fps().map_or_else(String::new, |low| format!("{low:.0}")),
            );
        }
    }
    let lost = trace.lost();
    drop(trace);
    println!(
        "events lost: {}; exclusive full screen now: {}",
        lost.map_or_else(|| "the trace was ended by another program".into(), |n| n.to_string()),
        front::exclusive()
    );
}
