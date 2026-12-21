//! `gputuner-load.exe`: opens a GPU, runs the load, and says once a second
//! how far it is, one JSON line each. See [`gt_load::args::USAGE`].

use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use gt_load::args::{self, Task, Which};
use gt_load::device::Device;
use gt_load::gpu::{self, Adapter, Gpu};
use gt_load::plan::Plan;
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

fn run(adapter: &Adapter, plan: &Plan, most_memory: u64) -> u8 {
    let mut gpu = match Gpu::open(adapter, most_memory) {
        Ok(gpu) if !gpu.buffers().is_empty() => gpu,
        Ok(_) => {
            say(&json!({ "type": "end", "outcome": "trouble", "detail": "Windows grants this program no memory on the GPU" }));
            return TROUBLE;
        }
        Err(trouble) => {
            say(&json!({ "type": "end", "outcome": "trouble", "detail": trouble.to_string() }));
            return TROUBLE;
        }
    };
    say(&json!({
        "type": "started",
        "gpu": adapter.name,
        "luid": luid(adapter),
        "memory_bytes": gpu.memory_bytes(),
        "seconds": plan.seconds,
    }));
    // The machine does not go to sleep by itself while this runs; Windows
    // forgets the request when the program ends.
    // SAFETY: a plain call.
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
    let clock = Steady(Instant::now());
    let stop = AtomicBool::new(false);
    let mut tell = |progress: Progress<'_>| {
        say(&json!({
            "type": "progress",
            "at_ms": progress.at_ms,
            "phase": progress.phase.name,
            "counts": counts(progress.totals),
        }));
    };
    let (outcome, totals) = Run::new(&mut gpu, &clock, &mut tell, &stop).go(plan);
    let (name, detail, code) = match &outcome {
        Outcome::Clean => ("clean", Value::Null, CLEAN),
        Outcome::Stopped => ("stopped", Value::Null, NOT_RUN),
        Outcome::Wrong(wrong) => ("wrong", json!(wrong), WRONG),
        Outcome::Trouble(trouble) => ("trouble", json!(trouble.to_string()), TROUBLE),
    };
    say(&json!({
        "type": "end",
        "outcome": name,
        "detail": detail,
        "at_ms": clock.now_ms(),
        "every_kind_checked": totals.covers(plan),
        "counts": counts(&totals),
    }));
    code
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
        Ok(Task::Run { which, plan, most_memory }) => match chosen(which) {
            Ok(adapter) => run(&adapter, &plan, most_memory),
            Err(text) => {
                eprintln!("{text}");
                NOT_RUN
            }
        },
        Err(text) => {
            eprint!("{text}\n\n{}", args::USAGE);
            NOT_RUN
        }
    };
    ExitCode::from(code)
}
