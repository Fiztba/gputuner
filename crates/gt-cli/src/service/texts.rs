//! Step 5 of install, after the programs: the app's license and the notices
//! of what it comes with, as two files in the program folder that anybody
//! may read ("The licence and the notices in the installer" in
//! docs/ARCHITECTURE.md).
//!
//! Both are part of this program, so that no build can come without them.
//! Neither is needed for anything to run: one that cannot be written is a
//! warning, and the install goes on.

use std::path::Path;

use gt_platform::{LICENSE_NAME, NOTICES_NAME};

use super::env::Env;
use super::{programs, Progress};

/// The files with what is in them, in the order they are written.
pub const TEXTS: [(&str, &str); 2] = [
    (LICENSE_NAME, include_str!("../../../../LICENSE")),
    (NOTICES_NAME, include_str!("../../../../THIRD-PARTY-NOTICES.txt")),
];

/// Writes each text that is not in the program folder as it is here.
pub fn write(env: &Env<'_>, program_dir: &Path, progress: &mut Progress<'_>) {
    let mut written = Vec::new();
    for (name, text) in TEXTS {
        let there = std::fs::read(program_dir.join(name));
        if there.is_ok_and(|bytes| bytes == text.as_bytes()) {
            continue;
        }
        match programs::put(env, program_dir, name, text.as_bytes()) {
            Ok(()) => written.push(name),
            Err(message) => progress.warn(message),
        }
    }
    if !written.is_empty() {
        progress.say(format!(
            "Wrote {} to {}.",
            programs::names_in_words(&written),
            program_dir.display()
        ));
    }
}
