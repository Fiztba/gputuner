//! The overlay's own program file. An install puts a new one in its place
//! while this one runs, and an uninstall takes it away: the overlay looks
//! at the file and gives way by itself, in every session it runs in, so
//! that neither has to find it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime};

/// How long the file must be missing before the overlay ends. Between the
/// old file and the new one an install leaves it missing for a moment.
const GONE_AFTER: Duration = Duration::from_secs(5);

/// What tells one build's file from another's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    written: SystemTime,
    length: u64,
}

impl Stamp {
    fn of(path: &Path) -> Option<Self> {
        let found = std::fs::symlink_metadata(path).ok().filter(std::fs::Metadata::is_file)?;
        Some(Self { written: found.modified().ok()?, length: found.len() })
    }
}

/// What became of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    /// The one this program was started from, as far as can be told.
    Same,
    /// Another build's is there under its name.
    Replaced,
    /// Nothing has been there for a while.
    Gone,
}

/// The file this program was started from.
pub struct Own {
    path: PathBuf,
    stamp: Stamp,
    missing_since: Option<Instant>,
}

impl Own {
    /// `None` when the file cannot be read, and then nothing is watched.
    pub fn of_this_program() -> Option<Self> {
        Self::of(std::env::current_exe().ok()?)
    }

    fn of(path: PathBuf) -> Option<Self> {
        let stamp = Stamp::of(&path)?;
        Some(Self { path, stamp, missing_since: None })
    }

    /// Looks at the file.
    pub fn look(&mut self) -> Fate {
        self.judge(Stamp::of(&self.path), Instant::now())
    }

    fn judge(&mut self, found: Option<Stamp>, now: Instant) -> Fate {
        let Some(found) = found else {
            let since = *self.missing_since.get_or_insert(now);
            return if now.duration_since(since) >= GONE_AFTER { Fate::Gone } else { Fate::Same };
        };
        self.missing_since = None;
        if found == self.stamp { Fate::Same } else { Fate::Replaced }
    }

    /// Starts the new file; false when it did not start. The new overlay
    /// waits for this one to end.
    pub fn start_new(&self) -> bool {
        Command::new(&self.path).spawn().is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp(length: u64) -> Stamp {
        Stamp { written: SystemTime::UNIX_EPOCH, length }
    }

    fn own() -> Own {
        Own { path: PathBuf::new(), stamp: stamp(1), missing_since: None }
    }

    #[test]
    fn another_file_under_its_name_is_a_new_build() {
        let (mut own, now) = (own(), Instant::now());
        assert_eq!(own.judge(Some(stamp(1)), now), Fate::Same);
        assert_eq!(own.judge(Some(stamp(2)), now), Fate::Replaced);
        let later = Stamp { written: SystemTime::now(), length: 1 };
        assert_eq!(own.judge(Some(later), now), Fate::Replaced);
    }

    #[test]
    fn it_is_gone_only_after_a_while_without_it() {
        let (mut own, start) = (own(), Instant::now());
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(own.judge(None, at(0)), Fate::Same);
        assert_eq!(own.judge(None, at(4_900)), Fate::Same);
        // There again: the wait starts over.
        assert_eq!(own.judge(Some(stamp(1)), at(4_950)), Fate::Same);
        assert_eq!(own.judge(None, at(5_000)), Fate::Same);
        assert_eq!(own.judge(None, at(9_900)), Fate::Same);
        assert_eq!(own.judge(None, at(10_000)), Fate::Gone);
    }

    #[test]
    fn a_real_file_is_told_from_what_takes_its_place() {
        let folder = std::env::temp_dir().join(format!("gt-overlay-own-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (path, aside) = (folder.join("program.exe"), folder.join("program.exe.old.1"));
        std::fs::write(&path, b"old").unwrap();
        let mut own = Own::of(path.clone()).unwrap();
        assert_eq!(own.look(), Fate::Same);
        std::fs::rename(&path, &aside).unwrap();
        assert_eq!(own.look(), Fate::Same);
        std::fs::write(&path, b"a new one").unwrap();
        assert_eq!(own.look(), Fate::Replaced);
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(Own::of(path).is_none());
    }

    #[test]
    fn this_program_has_a_file() {
        assert_eq!(Own::of_this_program().unwrap().look(), Fate::Same);
    }
}
