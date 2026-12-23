//! `gputuner frames`: the frame rate of a program, measured by the service
//! from outside it ("Milestone 5: the overlay" in `docs/ARCHITECTURE.md`).

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use gt_core::frames::{summary, FrameTimes};
use gt_ipc::methods::GetFramesResult;
use gt_ipc::Method;
use gt_platform::front;
use serde_json::{json, Value};

use crate::commands::pretty;
use crate::source::{CliError, Source};
use crate::usage;

/// How long the user has to bring the game to the front.
const HEAD_START: Duration = Duration::from_secs(5);
/// How often the service is asked.
const EVERY: Duration = Duration::from_millis(250);

/// What to measure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frames {
    /// For how long.
    pub seconds: u64,
    /// Which program; `None` for the one in front when it begins.
    pub pid: Option<u32>,
}

/// Reads the words after `frames`.
pub fn parse(words: &[&str]) -> Result<Frames, CliError> {
    let seconds = |text: &str| match text.parse::<u64>() {
        Ok(n) if (1..=3_600).contains(&n) => Ok(n),
        _ => Err(usage(format!("'{text}' is not a duration between 1 and 3600 seconds"))),
    };
    match words {
        [] => Err(usage("frames needs a duration in seconds")),
        [length] => Ok(Frames { seconds: seconds(length)?, pid: None }),
        [length, pid] => match pid.parse::<u32>() {
            Ok(pid) if pid != 0 => Ok(Frames { seconds: seconds(length)?, pid: Some(pid) }),
            _ => Err(usage(format!("'{pid}' is not a process id"))),
        },
        _ => Err(usage("too many arguments for 'frames'")),
    }
}

/// What the command needs of the machine besides the service.
trait World {
    /// The process id of the program in front.
    fn front(&self) -> Option<u32>;
    /// The file name of a program.
    fn name(&self, pid: u32) -> Option<String>;
    /// Seconds since some moment.
    fn now(&self) -> Duration;
    fn wait(&mut self, how_long: Duration);
    /// Something for the user while it runs.
    fn note(&mut self, text: &str);
}

struct Real(Instant);

impl World for Real {
    fn front(&self) -> Option<u32> {
        front::front().map(|front| front.pid)
    }

    fn name(&self, pid: u32) -> Option<String> {
        let file = front::program_of(pid)?;
        Some(Path::new(&file).file_name()?.to_string_lossy().into_owned())
    }

    fn now(&self) -> Duration {
        self.0.elapsed()
    }

    fn wait(&mut self, how_long: Duration) {
        thread::sleep(how_long);
    }

    fn note(&mut self, text: &str) {
        eprintln!("gputuner: {text}");
    }
}

/// Runs the command.
pub fn run(source: &mut dyn Source, asked: Frames, json: bool) -> Result<String, CliError> {
    measure(source, &mut Real(Instant::now()), asked, json)
}

fn measure(
    source: &mut dyn Source,
    world: &mut dyn World,
    asked: Frames,
    json: bool,
) -> Result<String, CliError> {
    let pid = match asked.pid {
        Some(pid) => pid,
        None => {
            let wait = HEAD_START.as_secs();
            world.note(&format!("bring the game to the front; it begins in {wait} s"));
            world.wait(HEAD_START);
            world.front().ok_or_else(|| CliError::NoFrames("no program is in front".into()))?
        }
    };
    let name = world.name(pid).unwrap_or_else(|| format!("process {pid}"));
    world.note(&format!("measuring {name} for {} s", asked.seconds));

    let (mut series, mut after, mut lost) = (0, 0, 0);
    let mut all: Vec<u32> = Vec::new();
    let mut recent = FrameTimes::default();
    let end = world.now() + Duration::from_secs(asked.seconds);
    let mut said = world.now();
    while world.now() < end {
        world.wait(EVERY);
        let asked = json!({ "pid": pid, "series": series, "after": after });
        let answer = source.call(Method::GetFrames, asked)?;
        let answer: GetFramesResult = serde_json::from_value(answer)
            .map_err(|e| CliError::Data(format!("the service's answer cannot be read: {e}")))?;
        if answer.series != series {
            // Another of the program's pictures: a run is of one of them.
            all.clear();
            recent.clear();
        }
        (series, after, lost) = (answer.series, answer.next, answer.lost);
        recent.add(&answer.frames_us);
        all.extend(answer.frames_us);
        if !json && world.now().saturating_sub(said) >= Duration::from_secs(1) {
            said = world.now();
            if let Some(fps) = recent.fps() {
                world.note(&format!("{fps:.0} FPS"));
            }
        }
    }
    let Some(run) = summary(&all) else {
        return Err(CliError::NoFrames(format!("{name} showed no frame in {} s", asked.seconds)));
    };
    if json {
        return Ok(pretty(&json!({
            "program": name,
            "pid": pid,
            "frames": run.frames,
            "length_us": run.length_us,
            "average_fps": rounded(run.average_fps),
            "low_1_percent_fps": run.low_fps.map(rounded),
            "slowest_us": run.slowest_us,
            "lost_events": lost,
        })));
    }
    let mut text = format!("{name}: {:.1} FPS on average", run.average_fps);
    if let Some(low) = run.low_fps {
        text += &format!(", 1% low {low:.1}");
    }
    text += &format!(", slowest frame {:.1} ms", f64::from(run.slowest_us) / 1000.0);
    text += &format!("\n{} frames in {:.1} s\n", run.frames, run.length_us as f64 / 1e6);
    if lost > 0 {
        text += &format!("Windows lost {lost} events: some of the times may be of two frames\n");
    }
    Ok(text)
}

/// One decimal, for programs that read it.
fn rounded(fps: f64) -> Value {
    json!((fps * 10.0).round() / 10.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tune::tests::{Answer, Fake};

    /// A clock that moves when it is waited on.
    struct Still {
        now: Duration,
        front: Option<u32>,
        notes: Vec<String>,
    }

    impl World for Still {
        fn front(&self) -> Option<u32> {
            self.front
        }
        fn name(&self, pid: u32) -> Option<String> {
            (pid == 8).then(|| "game.exe".into())
        }
        fn now(&self) -> Duration {
            self.now
        }
        fn wait(&mut self, how_long: Duration) {
            self.now += how_long;
        }
        fn note(&mut self, text: &str) {
            self.notes.push(text.into());
        }
    }

    fn still(front: Option<u32>) -> Still {
        Still { now: Duration::ZERO, front, notes: Vec::new() }
    }

    fn service(frames: Value, lost: u64) -> Fake {
        let mut fake = Fake::service();
        let answer = json!({ "series": 1, "next": 26, "frames_us": frames, "lost": lost });
        fake.answer(Method::GetFrames, Answer::Result(answer));
        fake
    }

    #[test]
    fn the_words_are_a_length_and_perhaps_a_process() {
        assert_eq!(parse(&["30"]).unwrap(), Frames { seconds: 30, pid: None });
        assert_eq!(parse(&["30", "812"]).unwrap(), Frames { seconds: 30, pid: Some(812) });
        for wrong in [&[][..], &["0"], &["x"], &["3601"], &["5", "0"], &["5", "a.exe"], &["5", "8", "9"]] {
            assert!(parse(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn the_program_in_front_is_measured_after_a_head_start() {
        // Ten milliseconds each, 25 to an answer, four answers a second.
        let mut fake = service(json!(vec![10_000; 25]), 0);
        let mut world = still(Some(8));
        let text =
            measure(&mut fake, &mut world, Frames { seconds: 2, pid: None }, false).unwrap();
        assert_eq!(
            text,
            "game.exe: 100.0 FPS on average, 1% low 100.0, slowest frame 10.0 ms\n\
             200 frames in 2.0 s\n"
        );
        assert_eq!(world.now, Duration::from_secs(7));
        assert_eq!(
            world.notes,
            ["bring the game to the front; it begins in 5 s", "measuring game.exe for 2 s", "100 FPS", "100 FPS"]
        );
        let asked: Vec<&Value> = fake.calls.iter().map(|(_, params)| params).collect();
        assert_eq!(asked[0], &json!({ "pid": 8, "series": 0, "after": 0 }));
        assert_eq!(asked[1], &json!({ "pid": 8, "series": 1, "after": 26 }));
    }

    #[test]
    fn lost_events_are_said_and_a_run_without_frames_is_an_error() {
        let mut fake = service(json!([10_000]), 3);
        let one = Frames { seconds: 1, pid: Some(9) };
        let text = measure(&mut fake, &mut still(None), one, false).unwrap();
        assert!(text.starts_with("process 9: ") && text.contains("Windows lost 3 events"), "{text}");
        assert!(!text.contains("1% low"), "four frames say nothing about one in a hundred");
        let text = measure(&mut fake, &mut still(None), one, true).unwrap();
        let read: Value = serde_json::from_str(&text).unwrap();
        assert_eq!((&read["average_fps"], &read["lost_events"]), (&json!(100.0), &json!(3)));
        assert_eq!(read["low_1_percent_fps"], Value::Null);

        let mut fake = service(json!([]), 0);
        let error = measure(&mut fake, &mut still(Some(8)), Frames { pid: None, ..one }, false);
        assert_eq!(error.unwrap_err().to_string(), "game.exe showed no frame in 1 s");
        let error = measure(&mut fake, &mut still(None), Frames { pid: None, ..one }, false);
        assert_eq!(error.unwrap_err().to_string(), "no program is in front");
    }
}
