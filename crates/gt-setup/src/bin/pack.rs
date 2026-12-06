//! `gputuner-pack --from <folder> --out <file>`: the developer's tool that
//! makes the setup's payload from a folder holding a build, and prints each
//! file's size and SHA-256, the payload's size, and the command that builds
//! the setup with it.

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "Usage: gputuner-pack --from <folder with the build> --out <payload file>";

fn main() -> ExitCode {
    let mut from: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        let slot = if arg == "--from" {
            &mut from
        } else if arg == "--out" {
            &mut out
        } else {
            eprintln!("Unknown argument {}.\n{USAGE}", arg.to_string_lossy());
            return ExitCode::from(2);
        };
        let Some(value) = args.next() else {
            eprintln!("{} needs a value.\n{USAGE}", arg.to_string_lossy());
            return ExitCode::from(2);
        };
        *slot = Some(PathBuf::from(value));
    }
    let (Some(from), Some(out)) = (from, out) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    // The decompression library is loaded the setup's way, from the system
    // folder, so that cabinet.dll is in no import table of this crate.
    if let Err(why) = gt_setup::loader::narrow_library_search() {
        eprintln!("{why}");
        return ExitCode::from(1);
    }
    let cabinet = match gt_setup::codec::Cabinet::load() {
        Ok(cabinet) => cabinet,
        Err(why) => {
            eprintln!("Windows' compression library could not be loaded: {why}");
            return ExitCode::from(1);
        }
    };
    println!("Packing the build in {} ...", from.display());
    match gt_setup::pack::pack_build(&from, &out, &cabinet) {
        Ok(packed) => {
            for line in gt_setup::pack::report(&packed) {
                println!("{line}");
            }
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("{why}");
            ExitCode::from(1)
        }
    }
}
