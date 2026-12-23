//! `gputuner-load.exe`: opens a GPU, runs the load, and says once a second
//! how far it is, one JSON line each. See [`gt_load::args::USAGE`].

use std::io::BufRead as _;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gt_load::args::{self, Task, Which};
use gt_load::device::{Device, Trouble};
use gt_load::gpu::{self, Adapter, Gpu};
use gt_load::plan::Plan;
use gt_load::run::compare::{self, Compared, Word};
use gt_load::run::{bytes_per_second, Clock, Outcome, Progress, Run, Totals};
use serde_json::{json, Value};
use windows::Win32::System::Power::{
    SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
};

/// Every answer was right, and the run had its whole time.
const CLEAN: u8 = 0;
/// The command line was wrong, or there is no such GPU.
const NOT_RUN: u8 = 1;
/// An answer was wrong.
const WRONG: u8 = 2;
/// The GPU could not be used, or not any longer.
const TROUBLE: u8 = 3;

struct Steady(Instant);

impl Clock for Steady {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.0.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
    fn rest(&self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

fn say(line: &Value) {
    println!("{line}");
}

/// A GPU's number as `--luid` takes it.
fn luid(adapter: &Adapter) -> String {
    format!("{:#x}", adapter.luid)
}

fn chosen(which: Which) -> Result<Adapter, String> {
    let failed = |error: windows::core::Error| format!("Windows did not list its GPUs: {error}");
    match which {
        Which::Software => gpu::software().map_err(failed),
        Which::Luid(luid) => gpu::with_luid(luid)
            .map_err(failed)?
            .ok_or_else(|| format!("no GPU has the number {luid:#x}; see --list")),
        Which::Pci(ids) => {
            let mut all = gpu::with_ids(&ids).map_err(failed)?;
            match all.len() {
                1 => Ok(all.remove(0)),
                0 => Err("Direct3D has no GPU with these PCI ids".into()),
                count => Err(format!("this machine has {count} GPUs with the same PCI ids")),
            }
        }
        Which::Only => {
            let mut all = gpu::list().map_err(failed)?;
            match all.len() {
                1 => Ok(all.remove(0)),
                0 => Err("this machine has no GPU Direct3D can use".into()),
                count => Err(format!("this machine has {count} GPUs: name one with --luid; see --list")),
            }
        }
    }
}

/// The counts as they are printed, with the speeds worked out.
fn counts(totals: &Totals) -> Value {
    let gigabytes = |bytes: Option<f64>| bytes.map(|b| (b / 1e7).round() / 100.0);
    json!({
        "checks": totals.checks(),
        "integers": totals.integers,
        "floats": totals.floats,
        "narrow": totals.narrow,
        "memory_written": totals.memory_written,
        "memory_read": totals.memory_read,
        "write_gb_per_s": gigabytes(bytes_per_second(&totals.memory_written)),
        "read_gb_per_s": gigabytes(bytes_per_second(&totals.memory_read)),
        "longest_ms": totals.longest_ms,
        "answers_renewed": totals.answers_renewed,
    })
}

/// The word for a trouble: `lost` when the GPU stopped answering, `unusable`
/// when that says nothing about it.
fn named(trouble: &Trouble) -> &'static str {
    match trouble {
        Trouble::Lost { .. } | Trouble::Silent { .. } => "lost",
        Trouble::Call { .. } => "unusable",
    }
}

/// What comes in on standard input.
#[derive(Default)]
struct Told {
    /// How many lines said "go".
    go: AtomicU32,
    /// Raised once a line said "enough".
    enough: AtomicBool,
    /// Raised once it is closed.
    stop: AtomicBool,
}

/// Follows standard input to its end, on a thread of its own.
fn follow_input() -> Arc<Told> {
    let told = Arc::new(Told::default());
    let to = Arc::clone(&told);
    std::thread::spawn(move || {
        // Any other line is passed over, and one that cannot be read ends it.
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            match line.trim() {
                "go" => {
                    to.go.fetch_add(1, Ordering::Release);
                }
                "enough" => to.enough.store(true, Ordering::Relaxed),
                _ => {}
            }
        }
        to.stop.store(true, Ordering::Relaxed);
    });
    told
}

/// What the GPU is to do.
enum Job<'a> {
    /// The phases of a plan.
    Plan(&'a Plan),
    /// Two settings in turn.
    Compare,
}

/// Says a word of the comparison.
fn say_word(word: Word) {
    let of = compare::ORDER.len();
    say(&match word {
        Word::Asks { number, side } => {
            json!({ "type": "piece", "number": number, "of": of, "side": side })
        }
        Word::Measured { number, side, speeds } => json!({
            "type": "measured",
            "number": number,
            "of": of,
            "side": side,
            "speeds": speeds,
        }),
    });
}

fn run(adapter: &Adapter, job: Job<'_>, most_memory: u64, told: &Told) -> u8 {
    let not_opened = |outcome: &str, detail: String| {
        say(&json!({ "type": "end", "outcome": outcome, "detail": detail }));
        TROUBLE
    };
    let mut gpu = match Gpu::open(adapter, most_memory) {
        Ok(gpu) if !gpu.buffers().is_empty() => gpu,
        Ok(_) => return not_opened("unusable", "Windows grants no memory on the GPU".into()),
        Err(trouble) => return not_opened(named(&trouble), trouble.to_string()),
    };
    say(&json!({
        "type": "started",
        "gpu": adapter.name,
        "luid": luid(adapter),
        "memory_bytes": gpu.memory_bytes(),
        "seconds": match job {
            Job::Plan(plan) => plan.seconds,
            Job::Compare => compare::most_seconds(),
        },
    }));
    // The machine does not go to sleep by itself while this runs; Windows
    // forgets the request when the program ends.
    // SAFETY: a plain call.
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
    let clock = Steady(Instant::now());
    let mut tell = |progress: Progress<'_>| {
        say(&json!({
            "type": "progress",
            "at_ms": progress.at_ms,
            "phase": progress.phase.name,
            "counts": counts(progress.totals),
        }));
    };
    let run = Run::new(&mut gpu, &clock, &mut tell, &told.stop).until(&told.enough);
    let (outcome, totals, compared): (_, _, Option<Compared>) = match job {
        Job::Plan(plan) => {
            let (outcome, totals) = run.go(plan);
            (outcome, totals, None)
        }
        Job::Compare => {
            let (outcome, totals, compared) = run.compare(&told.go, &mut say_word);
            (outcome, totals, Some(compared))
        }
    };
    let (name, detail, code) = match &outcome {
        Outcome::Clean => ("clean", Value::Null, CLEAN),
        Outcome::Stopped => ("stopped", Value::Null, NOT_RUN),
        Outcome::Wrong(wrong) => ("wrong", json!(wrong), WRONG),
        Outcome::Trouble(trouble) => (named(trouble), json!(trouble.to_string()), TROUBLE),
    };
    let covered = match job {
        Job::Plan(plan) => totals.covers(plan),
        Job::Compare => compared.as_ref().is_some_and(|c| c.pieces.len() == compare::ORDER.len()),
    };
    let mut end = json!({
        "type": "end",
        "outcome": name,
        "detail": detail,
        "at_ms": clock.now_ms(),
        "every_kind_checked": covered,
        "counts": counts(&totals),
    });
    if let Some(speed) = totals.memory_bytes_per_s {
        end["memory_bytes_per_s"] = json!(speed as u64);
    }
    if let Some(compared) = compared {
        end["compared"] = json!(compared);
    }
    say(&end);
    code
}

/// [`run`] on the GPU `which` names.
fn on(which: Which, job: Job<'_>, most_memory: u64, follows_input: bool) -> u8 {
    match chosen(which) {
        Ok(adapter) => {
            let told = if follows_input { follow_input() } else { Arc::default() };
            run(&adapter, job, most_memory, &told)
        }
        Err(text) => {
            say(&json!({ "type": "end", "outcome": "unusable", "detail": text }));
            eprintln!("{text}");
            NOT_RUN
        }
    }
}

fn main() -> ExitCode {
    let given: Vec<String> = std::env::args().skip(1).collect();
    let code = match args::read(&given) {
        Ok(Task::Help) => {
            print!("{}", args::USAGE);
            CLEAN
        }
        Ok(Task::List) => match gpu::list() {
            Ok(all) => {
                for adapter in &all {
                    say(&json!({
                        "gpu": adapter.name,
                        "luid": luid(adapter),
                        "pci": format!("{:04x}:{:04x}", adapter.ids.vendor, adapter.ids.device),
                        "free_memory_bytes": adapter.granted_bytes(),
                    }));
                }
                CLEAN
            }
            Err(error) => {
                eprintln!("Windows did not list its GPUs: {error}");
                NOT_RUN
            }
        },
        Ok(Task::Run { which, plan, most_memory, until_input_ends }) => {
            on(which, Job::Plan(&plan), most_memory, until_input_ends)
        }
        Ok(Task::Compare { which, most_memory }) => on(which, Job::Compare, most_memory, true),
        Err(text) => {
            eprint!("{text}\n\n{}", args::USAGE);
            NOT_RUN
        }
    };
    ExitCode::from(code)
}
