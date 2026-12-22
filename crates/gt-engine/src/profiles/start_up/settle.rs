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
    /// A start-up apply is said to be recorded, as survived or as stopped,
    /// only once the record is on disk. When the record cannot be read or
    /// written, those applies stay owed and are settled again at the
    /// service's next settling (until 2026-11-27 they were forgotten, the
    /// log said "recorded as survived", and the boot guard would have
    /// tripped at the next start of Windows on an apply that had survived).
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
                self.start_up.put_back(pending);
                return vec![format!(
                    "start-up apply: the record of start-up applies cannot be read, so it is \
                     not settled now ({error}); it is tried again at the next settling, and \
                     if it never is, the boot guard trips at the next start"
                )]
            }
        };
        let mut lines = Vec::new();
        // The applies whose record was changed, with the line each gets
        // once the record is written, and whether any survived.
        let mut settled: Vec<(Pending, String)> = Vec::new();
        let mut any_survived = false;
        for one in &pending {
            let (gpu, start) = (&one.gpu, one.title());
            // One whose values were taken away on purpose is settled as
            // stopped, whatever this settling is for.
            let how = if one.released { Settle::Stopped } else { how };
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
                Settle::Stopped if set_phase(&mut records, one, StartPhase::Stopped) => {
                    settled.push((one.clone(), stopped_line(&start, one.released)));
                    continue;
                }
                Settle::Survived => match self.in_place(targets, gpu, &one.values) {
                    Ok(()) if set_phase(&mut records, one, StartPhase::Survived) => {
                        let line =
                            format!("{start} is recorded as survived: its values are still in place");
                        settled.push((one.clone(), line));
                        any_survived = true;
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
            Ok(()) => lines.extend(settled.into_iter().map(|(_, line)| line)),
            Err(error) if !settled.is_empty() => {
                let what = if any_survived {
                    "the values applied at start are still in place, but the record of start-up \
                     applies could not be written"
                } else {
                    "the record of start-up applies could not be written"
                };
                lines.push(format!(
                    "start-up apply: {what} ({error}); it is written again at the next \
                     settling, and if it never is, the boot guard trips at the next start"
                ));
                self.start_up.put_back(settled.into_iter().map(|(one, _)| one).collect());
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
        // A power limit the driver let go of and the watch writes again is
        // no sign of a tune that did not last.
        in_place(target, values, self.commanded_for(gpu, values))
            .or_else(|why| if self.only_let_go(target, values) { Ok(()) } else { Err(why) })
    }

    /// Notes that what was applied to `gpu` at start was taken away on
    /// purpose (put back, or replaced by another apply) while its two
    /// minutes were still running: the record is settled as stopped. Called
    /// with the operation held.
    ///
    /// When the record cannot be read or written now, the apply stays owed
    /// that settling ([`Tuning::settle_released`], at the service's every
    /// look and at its stop): until 2026-12-02 it was forgotten without a
    /// word, the record stayed in progress, and the boot guard tripped at
    /// the next start of Windows on values the user had taken away.
    pub(crate) fn start_up_released(&self, home: &Home<'_>, gpu: &GpuId) {
        let Some(mut pending) = self.start_up.take(gpu) else { return };
        let Some((dir, trust)) = home.writable() else { return };
        pending.released = true;
        let written = store::load_start_records(dir, trust).and_then(|mut records| {
            match set_phase(&mut records, &pending, StartPhase::Stopped) {
                true => Folder { dir, trust }.save(&records),
                false => Ok(()),
            }
        });
        if written.is_err() {
            self.start_up.put_back(vec![pending]);
        }
    }

    /// Settles as stopped the start-up applies whose values were taken
    /// away on purpose and whose record could not be written then. Writes
    /// the record of start-up applies only. Returns the lines for the log:
    /// each apply that is recorded now; `Err` is why the record still
    /// cannot be written, and they stay owed. Called with the operation
    /// held.
    pub(crate) fn settle_released(&self, home: &Home<'_>) -> Result<Vec<String>, String> {
        let Some((dir, trust)) = home.writable() else { return Ok(Vec::new()) };
        let released = self.start_up.take_released();
        if released.is_empty() {
            return Ok(Vec::new());
        }
        let written = store::load_start_records(dir, trust).and_then(|mut records| {
            let mut lines = Vec::new();
            for one in &released {
                if set_phase(&mut records, one, StartPhase::Stopped) {
                    lines.push(stopped_line(&one.title(), true));
                }
            }
            match lines.is_empty() {
                true => Ok(lines),
                false => Folder { dir, trust }.save(&records).map(|()| lines),
            }
        });
        written.map_err(|error| {
            self.start_up.put_back(released);
            error.to_string()
        })
    }
}

/// The log line for a start-up apply recorded as stopped; `start` names
/// it. `released`: its values were taken away on purpose, as opposed to a
/// stop of the service.
fn stopped_line(start: &str, released: bool) -> String {
    if released {
        format!(
            "{start} is recorded as stopped: its values were taken away on purpose before \
             its two minutes were up (the record could not be written at the time), which \
             the boot guard does not take for a crash"
        )
    } else {
        format!(
            "{start} is recorded as stopped: the service stops before its two minutes are \
             up, which the boot guard does not take for a crash"
        )
    }
}
