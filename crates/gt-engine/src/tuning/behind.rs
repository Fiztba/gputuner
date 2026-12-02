//! Files that fell behind memory are written again.
//!
//! Three things are recorded in memory whatever happens to their file,
//! because what they record has already happened to the hardware: the
//! journal after a put-back or a drop ([`Tuning::record`]), a profile's
//! state after an event or a set aside ([`Profiles::note`],
//! [`Profiles::set_aside`]), and the record of a start-up apply whose values
//! were taken away on purpose ([`Tuning::start_up_released`]). A save fails
//! whenever another program has the file open for longer than the store
//! waits (half a second), so "the file follows with the next change" was
//! not enough: with no next change the service ended with a file that said
//! something else, and its next start acted on that. A profile the
//! safeguard had set aside was applied again at start; a put-back at a stop
//! was taken for a crash; the boot guard tripped on values the user had
//! taken away.
//!
//! [`Tuning::catch_up`] writes whatever is behind. The service calls it at
//! every look of its watch and at the end of its stop.
//!
//! [`Profiles::note`]: crate::profiles::Profiles
//! [`Profiles::set_aside`]: crate::profiles::Profiles

use super::{Home, Tuning};

/// What was last said about each file that is behind, so that a failure is
/// logged once for each cause and not at every look.
#[derive(Debug, Default)]
pub(super) struct Said {
    journal: Option<String>,
    profiles: Option<String>,
    start_up: Option<String>,
}

/// The lines for one file: `tried` is what writing it came to (`None`: it
/// was not behind), `said` what was last logged about it, `name` the file in
/// words, and `stale` what a start of the service would make of the file as
/// it is.
fn lines_for(tried: Option<Result<(), String>>, said: &mut Option<String>, name: &str, stale: &str) -> Vec<String> {
    match tried {
        None => Vec::new(),
        Some(Ok(())) => {
            // Said only when its failure was: a save that worked at the
            // first retry inside the same look is not news.
            match said.take() {
                Some(_) => vec![format!("{name} is written now, and holds what happened again")],
                None => Vec::new(),
            }
        }
        Some(Err(why)) if said.as_deref() == Some(why.as_str()) => Vec::new(),
        Some(Err(why)) => {
            let line = format!(
                "{name} is behind what happened and could not be written ({why}); it is tried \
                 again at every look and when the service stops. {stale}"
            );
            *said = Some(why);
            vec![line]
        }
    }
}

impl Tuning {
    /// Writes the files that are behind memory, and returns the lines for
    /// the log: a failure once for each cause, and the success that follows
    /// it. Writes files only, never hardware. With nothing behind it costs
    /// three looks at memory.
    ///
    /// `wait`: wait for an operation in progress (the stop, which has closed
    /// the gate for changes); otherwise the look is skipped while one runs,
    /// and the next look makes it.
    pub(crate) fn catch_up(&self, home: &Home<'_>, wait: bool) -> Vec<String> {
        if home.writable().is_none() {
            return Vec::new();
        }
        let _op = if wait {
            self.begin()
        } else {
            let Some(op) = self.try_begin() else { return Vec::new() };
            op
        };
        // Read on a line of its own: the lock on memory must be let go
        // before the flush takes it again.
        let stale = self.mem().disk_stale;
        let journal = stale.then(|| self.flush_stale(home).map_err(|e| e.to_string()));
        let profiles = self.profiles.write_if_behind(home);
        let (start_up, mut lines) = match self.settle_released(home) {
            Ok(lines) if lines.is_empty() => (None, lines),
            Ok(lines) => (Some(Ok(())), lines),
            Err(why) => (Some(Err(why)), Vec::new()),
        };
        let mut said = self.behind.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // The start-up applies' own lines say what was recorded; the line
        // about the file is for its failure only.
        said.start_up = match start_up {
            Some(Ok(())) | None => None,
            Some(Err(why)) => {
                lines.extend(lines_for(
                    Some(Err(why.clone())),
                    &mut said.start_up,
                    "start-up apply: the record of start-up applies",
                    "If the service ends before it is written, the boot guard trips at the next \
                     start of Windows on values that were taken away on purpose",
                ));
                Some(why)
            }
        };
        lines.extend(lines_for(
            journal,
            &mut said.journal,
            "tuning: the journal's file",
            "If the service ends before it is written, its next start reads an entry that is no \
             longer true and takes it for a run that did not end in an orderly way",
        ));
        lines.extend(lines_for(
            profiles,
            &mut said.profiles,
            "profiles: the profiles' file",
            "If the service ends before it is written, its next start reads the profiles as they \
             were before, with the state and the start mark they had then",
        ));
        lines
    }
}
