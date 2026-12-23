//! What the program is told on its command line.

use crate::plan::{Plan, Work};

/// How the program is used, for a wrong command line and for `--help`.
pub const USAGE: &str = "\
gputuner-load: keeps a GPU busy with work whose answers are known.
It changes no setting. It makes the GPU draw full power while it runs.

  gputuner-load --list
  gputuner-load [--luid <number> | --pci <ids>] [--seconds <1 to 3600>]
                [--work cycle|hard|memory-cycle|compare]
                [--work integers|floats|narrow|memory]
                [--memory-mb <number>] [--until-input-ends]

--pci takes vendor:device[:subsystem vendor:subsystem device], each in hex.
Without --luid and --pci the machine must have exactly one GPU. With
--until-input-ends it stops when its standard input is closed, and at a line
that says enough it ends as if its time were up. It prints one
JSON line a second and one at the end. It ends with 0 when every answer was
right, 2 when one was wrong, 3 when the GPU could not be used, 1 otherwise.

--work hard is the cycle of the auto-tuner's search, with more of the quick
changes between work and rest. --work memory-cycle is that of its search for
the memory clock, with more memory; it ends with how fast the memory was.

--work compare measures how fast the GPU is with two settings in turn. It
changes neither: it says which of the two is next, and measures once it reads
a line that says go. It takes no --seconds and ends with its standard input.
";

/// The longest run.
const MOST_SECONDS: u64 = 3600;

/// Which GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    /// The only one there is.
    Only,
    /// The one with this number.
    Luid(u64),
    /// The only one with these PCI ids.
    Pci(Ids),
    /// Windows' adapter in software, for trying the program without a GPU.
    Software,
}

/// The PCI ids of a GPU. The board's are compared only when they are given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ids {
    /// The vendor.
    pub vendor: u16,
    /// The device.
    pub device: u16,
    /// The board's vendor and device.
    pub board: Option<(u16, u16)>,
}

impl Ids {
    /// Reads `10de:2757` or `10de:2757:1d05:300c`.
    fn read(text: &str) -> Option<Ids> {
        let hex = |part: &str| {
            let digits = (1..=4).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_hexdigit());
            digits.then(|| u16::from_str_radix(part, 16).ok()).flatten()
        };
        let parts: Vec<u16> = text.split(':').map(hex).collect::<Option<_>>()?;
        match parts[..] {
            [vendor, device] => Some(Ids { vendor, device, board: None }),
            [vendor, device, by, board] => Some(Ids { vendor, device, board: Some((by, board)) }),
            _ => None,
        }
    }

    /// Whether these name a GPU with the ids `other`. Pure.
    pub fn name(&self, other: &Ids) -> bool {
        (self.vendor, self.device) == (other.vendor, other.device)
            && (self.board.is_none() || other.board.is_none() || self.board == other.board)
    }
}

/// What to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Task {
    /// Say how it is used.
    Help,
    /// List the GPUs.
    List,
    /// Run.
    Run {
        /// On which GPU.
        which: Which,
        /// What.
        plan: Plan,
        /// With at most this many bytes of memory under test.
        most_memory: u64,
        /// Whether it stops when its standard input is closed: the program
        /// that started it closes it to stop it, and Windows does when that
        /// program ends.
        until_input_ends: bool,
    },
    /// Measure two settings in turn, each once it is said to be in force.
    Compare {
        /// On which GPU.
        which: Which,
        /// With at most this many bytes of memory under test.
        most_memory: u64,
    },
}

fn number(text: &str) -> Option<u64> {
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(digits) => u64::from_str_radix(digits, 16).ok(),
        None => text.parse().ok(),
    }
}

/// Reads the command line, without the program's own name. `Err` says what
/// is wrong with it.
pub fn read(args: &[String]) -> Result<Task, String> {
    let (mut which, mut work, mut seconds) = (Which::Only, None, None);
    // One of the minutes that are gone through, where no single work is named.
    let mut minute: fn(u64) -> Plan = Plan::cycle;
    let mut compare = false;
    let mut most_memory = u64::MAX;
    let mut until_input_ends = false;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let mut value = || rest.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--help" | "-h" => return Ok(Task::Help),
            "--list" => return Ok(Task::List),
            "--software" => which = Which::Software,
            "--until-input-ends" => until_input_ends = true,
            "--pci" => {
                let text = value()?;
                let ids = Ids::read(text).ok_or_else(|| format!("`{text}` are not PCI ids"))?;
                which = Which::Pci(ids);
            }
            "--luid" => {
                let text = value()?;
                let luid = number(text).ok_or_else(|| format!("`{text}` is not a number"))?;
                which = Which::Luid(luid);
            }
            "--work" => {
                let named = value()?;
                compare = named == "compare";
                minute = match named.as_str() {
                    "hard" => Plan::hard,
                    "memory-cycle" => Plan::memory,
                    _ => Plan::cycle,
                };
                work = match named.as_str() {
                    "compare" | "cycle" | "hard" | "memory-cycle" => None,
                    "integers" => Some(Work::Integers),
                    "floats" => Some(Work::Floats),
                    "narrow" => Some(Work::Narrow),
                    "memory" => Some(Work::Memory),
                    other => return Err(format!("there is no work named `{other}`")),
                }
            }
            "--seconds" => {
                let text = value()?;
                let read = number(text)
                    .filter(|seconds| (1..=MOST_SECONDS).contains(seconds))
                    .ok_or_else(|| format!("--seconds takes 1 to {MOST_SECONDS}, not `{text}`"))?;
                seconds = Some(read);
            }
            "--memory-mb" => {
                let text = value()?;
                most_memory = number(text)
                    .filter(|megabytes| *megabytes > 0)
                    .and_then(|megabytes| megabytes.checked_mul(1 << 20))
                    .ok_or_else(|| format!("--memory-mb takes a number above 0, not `{text}`"))?;
            }
            other => return Err(format!("`{other}` is not known")),
        }
    }
    if compare {
        return match seconds {
            None => Ok(Task::Compare { which, most_memory }),
            Some(_) => Err("--work compare takes no --seconds: it ends by itself".into()),
        };
    }
    let seconds = seconds.unwrap_or(60);
    let plan = match work {
        Some(work) => Plan::steady(work, seconds),
        None => minute(seconds),
    };
    Ok(Task::Run { which, plan, most_memory, until_input_ends })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(line: &str) -> Result<Task, String> {
        read(&line.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
    }

    #[test]
    fn nothing_said_is_a_minute_of_everything_on_the_only_gpu() {
        let plan = Plan::cycle(60);
        let most_memory = u64::MAX;
        let run = Task::Run { which: Which::Only, plan, most_memory, until_input_ends: false };
        assert_eq!(told(""), Ok(run));
    }

    #[test]
    fn a_gpu_is_named_by_its_pci_ids() {
        let ids = |line: &str| match told(line) {
            Ok(Task::Run { which: Which::Pci(ids), .. }) => ids,
            other => panic!("{line}: {other:?}"),
        };
        let chip = ids("--pci 10de:2757");
        let board = ids("--pci 10DE:2757:1d05:300c");
        assert_eq!((chip.vendor, chip.device, chip.board), (0x10de, 0x2757, None));
        assert_eq!(board.board, Some((0x1d05, 0x300c)));
        assert!(chip.name(&board) && board.name(&board) && board.name(&chip));
        assert!(!ids("--pci 10de:2757:1d05:1").name(&board));
        assert!(!ids("--pci 10de:2704").name(&board));
    }

    #[test]
    fn everything_can_be_said() {
        assert_eq!(
            told("--luid 0x1F2E3 --work memory --seconds 5 --memory-mb 256"),
            Ok(Task::Run {
                which: Which::Luid(0x1_F2E3),
                plan: Plan::steady(Work::Memory, 5),
                most_memory: 256 << 20,
                until_input_ends: false,
            })
        );
        assert_eq!(told("--list"), Ok(Task::List));
        let plan = |line: &str| match told(line) {
            Ok(Task::Run { plan, .. }) => plan,
            other => panic!("{line}: {other:?}"),
        };
        assert_eq!(plan("--work hard --seconds 540"), Plan::hard(540));
        assert_eq!(plan("--work memory-cycle --seconds 60"), Plan::memory(60));
        // The last one named counts.
        assert_eq!(plan("--work hard --work cycle"), Plan::cycle(60));
        let compared = Task::Compare { which: Which::Software, most_memory: 64 << 20 };
        assert_eq!(told("--software --work compare --memory-mb 64"), Ok(compared));
        assert_eq!(told("--seconds 5 --help"), Ok(Task::Help));
        assert!(matches!(told("--software"), Ok(Task::Run { which: Which::Software, .. })));
    }

    #[test]
    fn what_makes_no_sense_is_refused() {
        for line in [
            "--seconds 0", "--seconds 3601", "--seconds x", "--seconds", "--work tea", "--luid gpu",
            "--memory-mb 0", "--memory-mb 99999999999999999999", "--faster", "--pci 10de",
            "--work compare --seconds 5", "--seconds 5 --work compare", "--pci 10de:27570", "--pci 10de:+757", "--pci 1:2:3", "--pci",
        ] {
            assert!(told(line).is_err(), "{line}");
        }
    }
}
