//! `gputuner.exe`, the command line client. Everything it does is in this
//! crate's library, so that the service program can run the same uninstall
//! when this program is gone ("A removal without gputuner.exe" in
//! `docs/ARCHITECTURE.md`).

use std::process::ExitCode;

fn main() -> ExitCode {
    gt_cli::run_program()
}
