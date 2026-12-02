//! Settling the record of a start-up apply: two minutes after it, at a
//! stop, or when what it applied is taken away on purpose; and the
//! safeguard's set aside of a raised start-up apply that did not survive its
//! two minutes.

use gt_core::{GpuId, TuningValues};

use super::{set_phase, Folder, Pending, Settle};
use crate::profiles::store::{self, StartPhase, StartRecord, StartRecords};
use crate::tuning::store::Phase;
use crate::tuning::{in_place, unix_now, Aside, Done, Home, Target, Tuning};

impl Tuning {
    /// Settles the start-up applies of this run that are not settled yet,
    /// and returns lines for the log; none when there is nothing to settle.
    /// Writes only the record of start-up applies, and hardware only for a
    /// raised start-up apply that did not survive its two minutes, which the
    /// safeguard sets aside. `targets` are read to see whether the values
    /// are still in place.
    ///
    /// A start-up apply is said to be recorded as survived only once the
    /// record is on disk. When that write fails, those applies stay owed
    /// and are settled again at the service's next settling (until
    /// 2026-11-27 they were forgotten, the log said "recorded as survived",
    /// and the boot guard would have tripped at the next start of Windows
    /// on an apply that had survived).
    pub(crate) fn settle_start_up(
        &self,
        home: &Home<'_>,
        targets: &[Target<'_>],
        how: Settle,
    ) -> Vec<String> {
        let _op = self.begin();
        let pending = self.start_up.take_all();
        let Some((dir, trust)) = home.writable().filter(|_| !pending.is_empty()) else {
            return Vec::new();
        };
        let folder = Folder { dir, trust };
        let mut records = match store::load_start_records(dir, trust) {
            Ok(records) => records,
            Err(error) => {
                return vec![format!(
                    "start-up apply: the record of start-up applies cannot be read, so it is \
                     not settled and the boot guard trips at the next start: {error}"
                )]
            }
        };
        let mut lines = Vec::new();
        // The applies found in place, with the line each gets once the
        // record is written.
        let mut survived: Vec<(Pending, String)> = Vec::new();
        for one in &pending {
            let gpu = &one.gpu;
            let start = format!("start-up apply for {gpu}: the profile {}", one.profile);
            // A raised start-up apply that did not survive its two minutes
            // is set aside by the safeguard.
            if how == Settle::Survived && !one.raised.is_empty() {
                if let Err(why) = self.in_place(targets, gpu, &one.values) {
                    lines.push(format!(
                        "{start} is not recorded as survived: {why}; the safeguard sets it aside"
                    ));
                    let records = &mut records;
                    lines.extend(self.survival_failed(home, &folder, records, targets, one, &why));
                    continue;
                }
            }
            let line = match how {
                Settle::Stopped if set_phase(&mut records, one, StartPhase::Stopped) => format!(
                    "{start} is recorded as stopped: the service stops before its two minutes \
                     are up, which the boot guard does not take for a crash"
                ),
                Settle::Survived => match self.in_place(targets, gpu, &one.values) {
                    Ok(()) if set_phase(&mut records, one, StartPhase::Survived) => {
                        let line =
                            format!("{start} is recorded as survived: its values are still in place");
                        survived.push((one.clone(), line));
                        continue;
                    }
                    Ok(()) => format!("{start}: its record is gone, so there is nothing to settle"),
                    Err(why) => format!(
                        "{start} is not recorded as survived: {why}. Its record stays in \
                         progress, and the boot guard trips at the next start of Windows"
                    ),
                },
                Settle::Stopped => {
                    format!("{start}: its record is gone, so there is nothing to settle")
                }
            };
            lines.push(line);
        }
        match folder.save(&records) {
            Ok(()) => lines.extend(survived.into_iter().map(|(_, line)| line)),
            Err(error) if !survived.is_empty() => {
                lines.push(format!(
                    "start-up apply: the values applied at start are still in place, but the \
                     record of start-up applies could not be written ({error}); it is \
                     written again at the next settling, and if it never is, the boot guard \
                     trips at the next start"
                ));
                self.start_up.put_back(survived.into_iter().map(|(one, _)| one).collect());
            }
            Err(error) => lines.push(format!(
                "start-up apply: the record of start-up applies could not be written, so the \
                 boot guard trips at the next start: {error}"
            )),
        }
        lines
    }

    /// Sets aside the raised start-up apply `one`, which did not survive its
    /// two minutes (`why`): what is still applied is put back, **which
    /// writes to hardware**, its profile is `suspect` and loses its start
    /// mark, and the incident is `set_aside`. The record is cleared once the
    /// profiles file says so. Returns the lines for the log.
    fn survival_failed(
        &self,
        home: &Home<'_>,
        folder: &Folder<'_>,
        records: &mut StartRecords,
        targets: &[Target<'_>],
        one: &Pending,
        why: &str,
    ) -> Vec<String> {
        let aside = Aside {
            gpu: one.gpu.clone(),
            raised: one.raised.clone(),
            profile: Some(one.profile.clone()),
            seen: format!(
                "the boot guard found that the start-up apply which brought it did not survive \
                 its two minutes ({why})"
            ),
        };
        let target = targets.iter().find(|target| target.id == &one.gpu);
        let mut lines = self.set_aside(home, target, aside, Done::PutBackNow, |_| {});
        let record = StartRecord {
            gpu: one.gpu.clone(),
            profile: one.profile.clone(),
            boot_session: one.boot_session,
            phase: StartPhase::InProgress,
            at_unix_s: unix_now(),
            raised: true,
        };
        // Only the record this apply wrote is cleared.
        let written =
            |r: &StartRecord| r.profile == one.profile && r.boot_session == one.boot_session;
        if records.record(&one.gpu).is_some_and(written) {
            lines.extend(self.settled_aside(folder, records, &record));
        }
        lines
    }

    /// Whether `values`, applied to `gpu` at start, are still in place: the
    /// journal still holds them as applied, and the hardware reads them
    /// back now. `Err` says what is in the way.
    fn in_place(
        &self,
        targets: &[Target<'_>],
        gpu: &GpuId,
        values: &TuningValues,
    ) -> Result<(), String> {
        let journal = self.journal().ok_or("the tuning journal cannot be read")?;
        let entry = journal.entry(gpu).filter(|entry| entry.phase == Phase::Applied);
        let entry = entry.ok_or("its values are no longer applied")?;
        if entry.applied.overlaid_with(values) != entry.applied {
            return Err("other values were applied in their place".to_owned());
        }
        let target = targets.iter().find(|target| target.id == gpu);
        let target = target.ok_or("the GPU is not there to be read")?;
        in_place(target, values)
    }

    /// Notes that what was applied to `gpu` at start was taken away on
    /// purpose (put back, or replaced by another apply) while its two
    /// minutes were still running: the record is settled as stopped. Called
    /// with the operation held.
    pub(crate) fn start_up_released(&self, home: &Home<'_>, gpu: &GpuId) {
        let Some(pending) = self.start_up.take(gpu) else { return };
        let Some((dir, trust)) = home.writable() else { return };
        let Ok(mut records) = store::load_start_records(dir, trust) else { return };
        if set_phase(&mut records, &pending, StartPhase::Stopped) {
            // When this fails the record stays in progress, and the boot
            // guard errs on the side of not applying.
            let _ = Folder { dir, trust }.save(&records);
        }
    }
}
