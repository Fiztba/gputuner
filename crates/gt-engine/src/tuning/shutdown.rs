//! A shutdown of Windows while the engine in use has closed its hardware,
//! because a display adapter restarts ([`crate::Engine::close_hardware`]).
//!
//! An orderly shutdown of an open engine puts a limit above its control's
//! factory maximum back and closes its journal entry, because an entry of
//! such a limit found at the next start is the safeguard's sign of a run
//! that did not end in an orderly way. A closed engine writes nothing, so
//! that cannot be done; but the values do not outlive the shutdown either:
//! the adapter's restart leaves the driver's default, and so does the end of
//! this run of Windows, whichever comes first. So the entry is closed all the
//! same, with an incident that says what is true: nothing was put back, and
//! the values go with the driver. A value at or below the factory maximum is
//! left in the journal, as an open engine leaves it at a shutdown, for the
//! next start to settle from what the hardware holds.

use gt_core::{GpuId, IncidentKind};

use super::recover::describe;
use super::safeguard::raised_words;
use super::store::Phase;
use super::{Home, Tuning};

impl Tuning {
    /// Closes the journal entry of every limit above its control's factory
    /// maximum that this run of the service applied and that is applied
    /// now, at a shutdown of Windows while the engine has closed its
    /// hardware. Writes the tuning journal and, for a profile that was on
    /// trial there, the profiles (it is untested again, as after a
    /// put-back); never hardware. Returns the lines for the log, one per
    /// entry closed.
    ///
    /// Not touched: an entry a previous run left (it is the recovery's and
    /// the safeguard's, from what the hardware holds at the next start), an
    /// entry still pending (an apply that did not finish), and one whose
    /// GPU's state is not known.
    pub(crate) fn drop_raised_at_shutdown(&self, home: &Home<'_>) -> Vec<String> {
        let _op = self.begin();
        let Some(journal) = self.journal() else {
            return vec!["stopping: the tuning journal cannot be used, so an entry of a limit \
                         above the factory maximum, if there is one, is left for the next start"
                .to_owned()];
        };
        let leftover = self.leftover();
        let mut lines = Vec::new();
        for entry in &journal.entries {
            let gpu: &GpuId = &entry.gpu;
            let raised = journal.raised_of(gpu);
            let ours = !leftover.contains(gpu) && !self.is_unknown(gpu);
            if raised.is_empty() || entry.phase != Phase::Applied || !ours {
                continue;
            }
            let what = describe(&entry.applied);
            let above = raised_words(&raised);
            let detail = format!(
                "{what}, which holds {above}, was applied when Windows shut down while the engine \
                 had closed its hardware for a display adapter's restart: nothing was put back and \
                 nothing was written, and the values go with the driver (the adapter's restart \
                 and the shutdown both leave the driver's default). The journal entry was closed, \
                 as an orderly shutdown closes the entry of a limit above the factory maximum"
            );
            self.incident(home, gpu, IncidentKind::Dropped, detail, |journal| {
                journal.close_entry(gpu);
            });
            // As after a put-back: a profile on trial there is untested
            // again; a kept one stays kept, with its start mark.
            self.replaced(home, Some(entry), None);
            lines.push(format!(
                "stopping: Windows is shutting down while the engine has closed its hardware for a \
                 display adapter's restart: what is applied to GPU {gpu} ({what}) holds {above} and \
                 was not put back, because nothing can be written now; the values go with the \
                 driver, which the restart and the shutdown leave at its default, and the journal \
                 entry is closed as an orderly shutdown closes it, so that the next start does not \
                 take it for a crash"
            ));
        }
        lines
    }
}
