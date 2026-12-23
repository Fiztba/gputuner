//! Tests of a tune, as the service keeps them ("Milestone 3: validation" in
//! `docs/ARCHITECTURE.md`).
//!
//! A client runs the load; this module keeps the record, watches the GPU
//! meanwhile, decides what the test came to and acts on a failure:
//!
//! - `run`: a test under way and what it came to. Pure.
//! - `heat`: whether the GPU has stopped getting warmer. Pure.
//! - [`file`]: `validation.json`, with the test under way stamped before it
//!   begins, so that a machine that goes down under a test is known to have.
//! - this file: beginning, following and ending a test. **A failure puts
//!   back what is applied**, by the ordinary revert, and makes its profile
//!   `failed`.
//!
//! The test under way hangs on the tuning state of the data folder, so it
//! goes on in an engine that replaces another.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gt_core::validation::{Measured, Side, StoredTest, TestKind, TestOutcome, TestResult, TestState};
use gt_core::{ControlId, GpuId, IncidentKind, SystemSample, TelemetrySample, TuningState};
use gt_platform::secure_dir::Trust;

use crate::awake;
use crate::tuning::aside::compared_part;
use crate::tuning::store::{Phase, TuningStoreError};
use crate::tuning::{unix_now, Home, Target, Tuning};

pub mod file;
mod heat;
mod run;
pub(crate) mod silence;

use file::{FailedValues, Stamp, ValidationFile};
pub use run::{LoadNext, Moment};
pub(crate) use run::{compared_words, End, Run, Subject};
use run::{found_at_start, Counted, Tested};

/// Why a call about a test changed nothing. The texts are plain sentences
/// for the client.
#[derive(Debug, thiserror::Error)]
pub enum TestError {
    /// A test cannot begin now, or there is none under way
    /// (`not_available`).
    #[error("{0}")]
    NotAvailable(String),
    /// There is no GPU with this id (`invalid_params`).
    #[error("there is no GPU with the id `{0}`")]
    UnknownGpu(GpuId),
    /// The number is not that of the test under way, nor of the last one
    /// (`not_found`).
    #[error("there is no test with the number {0}")]
    NoSuchTest(u64),
    /// The record could not be written, so the test did not begin.
    #[error("the test did not begin, because its record could not be stored: {0}")]
    Store(TuningStoreError),
}

/// Where a test's moments come from.
pub(crate) type TestClock = Arc<dyn Fn() -> Moment + Send + Sync>;

/// What a change came to: the state afterwards, and lines for the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestChange {
    /// The state, as `get_test` gives it.
    pub state: TestState,
    /// Lines for the service log.
    pub lines: Vec<String>,
}

/// A test that has begun.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestBegun {
    /// Its number.
    pub id: u64,
    /// How long the load is to run, in seconds.
    pub seconds: u32,
    /// The state, and lines for the log.
    pub change: TestChange,
}

struct Mem {
    file: Result<ValidationFile, String>,
    run: Option<Run>,
    /// The last test that ended in this process, for a client that says how
    /// its load ended after the service has ended the test itself.
    last: Option<(u64, TestResult)>,
}

/// The tests of one data folder.
pub(crate) struct Validation {
    mem: Mutex<Mem>,
    clock: Mutex<TestClock>,
}

/// The real clocks, in milliseconds.
fn real_clock() -> TestClock {
    let start = awake::AwakeInstant::now();
    Arc::new(move || Moment {
        awake_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX),
        slept_ms: awake::suspended_ticks() / 10_000,
    })
}

impl Validation {
    /// Reads the record from `store`, when there is one. Read-only.
    pub(crate) fn load(store: Option<&(PathBuf, Trust)>) -> Self {
        let file = match store {
            Some((dir, trust)) => file::load(dir, trust).map_err(|error| error.to_string()),
            None => Ok(ValidationFile::default()),
        };
        Self {
            mem: Mutex::new(Mem { file, run: None, last: None }),
            clock: Mutex::new(real_clock()),
        }
    }

    fn mem(&self) -> MutexGuard<'_, Mem> {
        self.mem.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn now(&self) -> Moment {
        let clock = Arc::clone(&self.clock.lock().unwrap_or_else(PoisonError::into_inner));
        clock()
    }

    /// Gives the tests a clock of their own. For tests.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn use_clock(&self, clock: TestClock) {
        *self.clock.lock().unwrap_or_else(PoisonError::into_inner) = clock;
    }

    /// Whether a test is under way. From memory.
    pub(crate) fn under_way(&self) -> bool {
        self.mem().run.is_some()
    }

    /// What is left of the test under way, in seconds. From memory.
    pub(crate) fn step_left_s(&self) -> Option<u32> {
        let now = self.now();
        self.mem().run.as_ref().map(|run| run.seen(now).left_s)
    }

    /// Keeps `tests` as the newest results of their GPUs.
    pub(crate) fn keep(&self, home: &Home<'_>, tests: Vec<StoredTest>) {
        // The profile holds them too, so a file that cannot be written
        // loses nothing that is not there.
        let _ = self.store(home, |file| tests.into_iter().for_each(|test| file.keep(test)));
    }

    /// Notes `values` that failed.
    pub(crate) fn note_failed(&self, home: &Home<'_>, values: Vec<FailedValues>) {
        if values.is_empty() {
            return;
        }
        // A later search may miss it then, which is all that is lost.
        let _ = self.store(home, |file| values.into_iter().for_each(|one| file.note_failed(one)));
    }

    /// What has failed on `gpu` with the graphics driver `driver`. From memory.
    pub(crate) fn failed(&self, gpu: &GpuId, driver: &str) -> Vec<FailedValues> {
        let of_both = |one: &&FailedValues| &one.gpu == gpu && one.driver_version == driver;
        let mem = self.mem();
        mem.file.as_ref().map(|file| file.failed.iter().filter(of_both).cloned().collect()).unwrap_or_default()
    }

    /// Whether a comparison is under way on `gpu`. From memory.
    pub(crate) fn compares(&self, gpu: &GpuId) -> bool {
        let compares = |run: &Run| {
            run.subject.kind == TestKind::Comparison && &run.subject.gpu == gpu
        };
        self.mem().run.as_ref().is_some_and(compares)
    }

    /// The test under way and the newest results. From memory.
    pub(crate) fn state(&self) -> TestState {
        let now = self.now();
        let mem = self.mem();
        TestState {
            run: mem.run.as_ref().map(|run| run.seen(now)),
            results: mem.file.as_ref().map(|file| file.results.clone()).unwrap_or_default(),
        }
    }

    /// Changes the record: the file first, memory after it. Without a
    /// folder this engine writes, memory only.
    fn store(
        &self,
        home: &Home<'_>,
        change: impl FnOnce(&mut ValidationFile),
    ) -> Result<(), TuningStoreError> {
        let mut next = match &self.mem().file {
            Ok(file) => file.clone(),
            // Never rewritten: what it held is not known.
            Err(_) => return Ok(()),
        };
        change(&mut next);
        let written = match home.writable() {
            Some((dir, trust)) => file::save(dir, trust, &next),
            None => Ok(()),
        };
        // A result is true whatever becomes of the file.
        self.mem().file = Ok(next);
        written
    }
}

/// What was applied to the GPU of `subject` when the test began, against
/// `state` now: how the test ends when it is no longer that.
fn no_longer_applied(subject: &Subject, began_unix_s: u64, state: &TuningState) -> Option<End> {
    if state.applied == subject.values && state.applied_at_unix_s == subject.applied_at_unix_s {
        return None;
    }
    let taken = |kind| matches!(kind, IncidentKind::Dropped | IncidentKind::SetAside);
    match &state.last_incident {
        Some(incident)
            if !state.is_applied()
                && subject.values.is_some()
                && taken(incident.kind)
                && incident.at_unix_s >= began_unix_s =>
        {
            Some(End::Gone(incident.detail.clone()))
        }
        _ => Some(End::Changed),
    }
}

impl Tuning {
    /// Begins a test of what is applied to `target` now, or of its own
    /// settings when nothing is. The record is stamped first. `why_not` is
    /// what the engine knows that stands in the way.
    pub(crate) fn begin_test(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        kind: TestKind,
        load_version: &str,
        boot_session: Option<u64>,
        why_not: Option<String>,
    ) -> Result<TestBegun, TestError> {
        let refuse = |why: &str| Err(TestError::NotAvailable(why.to_owned()));
        let _op = self.begin();
        if let Some(why) = why_not {
            return refuse(&why);
        }
        if self.search.under_way() {
            return refuse("the auto-tuner is at work; `gputuner tune auto stop` stops it");
        }
        if self.validation.under_way() {
            return refuse("a test is under way already; `gputuner test cancel` stops it");
        }
        if home.writable().is_none() {
            return Err(TestError::NotAvailable(format!(
                "no test can begin here: {}. A test needs the installed service",
                home.memory_reason
            )));
        }
        if let Err(why) = &self.validation.mem().file {
            return Err(TestError::NotAvailable(format!(
                "no test can begin, because the record of tests cannot be read: {why}"
            )));
        }
        let state = self.state(target.id);
        if state.is_unknown() {
            return refuse("what is applied to this GPU is not known, so there is nothing certain to test");
        }
        if kind == TestKind::Comparison {
            match &state.applied {
                None => return refuse(
                    "nothing is applied, so there is nothing to compare with the GPU's own settings",
                ),
                Some(applied) if compared_part(applied).is_empty() => return refuse(
                    "only the fans are set, which make the GPU neither faster nor slower",
                ),
                Some(_) => {}
            }
        }
        let entry = self.journal().and_then(|journal| journal.entry(target.id).cloned());
        let entry = entry.filter(|entry| entry.phase == Phase::Applied);
        // A result is a profile's only when the profile is all there is: a
        // value applied beside it could make it pass, or fail. The same
        // values applied by hand are the profile's all the same.
        let profile = entry
            .as_ref()
            .and_then(|entry| self.profile_like(entry, target.pci))
            .map(|profile| Tested { id: profile.id, values: profile.values });
        // From a fresh read: a pass says nothing of a raised limit that the
        // test never drew.
        let raised_power_limit_mw = state.applied.and_then(|applied| {
            let limit = applied.power_limit_mw?;
            let above = self.above_max_now(home, target, &applied);
            above
                .iter()
                .any(|one| one.id == ControlId::PowerLimit && one.max.is_some())
                .then_some(limit)
        });
        let subject = Subject {
            gpu: target.id.clone(),
            kind,
            raised_power_limit_mw,
            values: state.applied,
            applied_at_unix_s: state.applied_at_unix_s,
            profile,
            driver_version: target.driver_version.clone(),
            vbios_version: target.vbios_version.clone(),
            load_version: load_version.to_owned(),
            search_step: None,
        };
        let stamp = Stamp::of(&subject, boot_session);
        if let Err(error) = self.validation.store(home, |file| file.under_way = Some(stamp)) {
            // Not begun: the record in memory does not say so either.
            let _ = self.validation.store(home, |file| file.under_way = None);
            return Err(TestError::Store(error));
        }
        let line = begun_line(&subject);
        let id = self.begin_run(home, subject);
        Ok(TestBegun {
            id,
            seconds: kind.seconds(),
            change: TestChange { state: self.validation.state(), lines: vec![line] },
        })
    }

    /// Has the test of `subject` under way and returns its number. The
    /// caller holds the operation, and no other is under way.
    pub(crate) fn begin_run(&self, home: &Home<'_>, subject: Subject) -> u64 {
        let (started, now) = (unix_now(), self.validation.now());
        let id = {
            let mut mem = self.validation.mem();
            // The time, unless two begin within a second.
            let id = mem.last.as_ref().map_or(started, |(last, _)| started.max(last + 1));
            mem.run = Some(Run::new(id, subject, started, now));
            id
        };
        self.publish_test(home);
        id
    }

    /// How the test of `subject` ends when what it tests is no longer in
    /// force. During a search a loss is not in the state of the GPU.
    fn taken_from(&self, subject: &Subject, began_unix_s: u64) -> Option<End> {
        let lost = subject.search_step.and_then(|_| self.search_loss(&subject.gpu));
        lost.or_else(|| no_longer_applied(subject, began_unix_s, &self.state(&subject.gpu)))
    }

    /// Takes a report of the test `id`. What its load is to do next.
    pub(crate) fn report_test(
        &self,
        home: &Home<'_>,
        id: u64,
        phase: &str,
        checks: u64,
        memory_bytes: Option<u64>,
    ) -> Result<LoadNext, TestError> {
        let now = self.validation.now();
        let next = {
            let mut mem = self.validation.mem();
            let ended = mem.last.as_ref().is_some_and(|(last, _)| *last == id);
            match mem.run.as_mut().filter(|run| run.id == id) {
                // A word of the client's, shown to others: kept short.
                Some(run) => {
                    run.report(phase.chars().take(32).collect(), checks, memory_bytes, now)
                }
                None if ended => return Ok(LoadNext::Stop),
                None => return Err(TestError::NoSuchTest(id)),
            }
        };
        self.publish_test(home);
        if self.search.under_way() {
            self.publish_search(home);
        }
        Ok(next)
    }

    /// Has the settings in force that `piece` of the comparison `id`
    /// measures. **Writes to hardware** when they are not: for `own` what was
    /// there before the tune, for `tune` the tune again. Whether the load is
    /// to stop: the test was cancelled or has ended, what it tests is no
    /// longer applied, or the settings could not be changed, which ends it.
    pub(crate) fn switch_test(
        &self,
        home: &Home<'_>,
        targets: &[Target<'_>],
        id: u64,
        piece: u32,
        side: Side,
    ) -> Result<(bool, TestChange), TestError> {
        let _op = self.begin();
        let unchanged = |stop: bool| {
            Ok((stop, TestChange { state: self.validation.state(), lines: Vec::new() }))
        };
        let found = {
            let mem = self.validation.mem();
            let ended = mem.last.as_ref().is_some_and(|(last, _)| *last == id);
            match mem.run.as_ref().filter(|run| run.id == id) {
                Some(run) => Some((run.subject.clone(), run.started_at_unix_s, run.is_stopping())),
                None if ended => None,
                None => return Err(TestError::NoSuchTest(id)),
            }
        };
        let Some((subject, began, stopping)) = found else { return unchanged(true) };
        if subject.kind != TestKind::Comparison {
            let why = "this test does not change what is applied";
            return Err(TestError::NotAvailable(why.to_owned()));
        }
        // The next look of the watch ends a test of what is gone.
        if stopping || self.taken_from(&subject, began).is_some() {
            return unchanged(true);
        }
        let Some(target) = targets.iter().find(|target| target.id == &subject.gpu) else {
            return unchanged(true);
        };
        // The stamp is never ahead of the tune: from before it is written until
        // after it is gone, what happens is put down to it.
        let stamp = |laid_aside: bool| {
            let _ = self.validation.store(home, |file| {
                if let Some(stamp) = &mut file.under_way {
                    stamp.laid_aside = laid_aside;
                }
            });
        };
        let marks = subject.search_step.map(|_| self.marks(target.id));
        let done = match (side, self.is_aside(target.id)) {
            (Side::Own, true) | (Side::Tune, false) => Ok(()),
            (Side::Own, false) => self.lay_aside(home, target).map(|()| stamp(true)),
            (Side::Tune, true) => {
                stamp(false);
                self.take_up(home, target)
            }
        };
        if let Err(why) = done {
            if let Some(marks) = marks {
                self.restore_marks(home, target.id, marks);
            }
            let end = End::NotSwitched(why);
            let (_, change) = self.end_test_locked(home, targets, id, end, None)?;
            return Ok((true, change));
        }
        let now = self.validation.now();
        if let Some(run) = &mut self.validation.mem().run {
            run.switched(piece, side, now);
        }
        Ok((false, TestChange { state: self.publish_test(home), lines: Vec::new() }))
    }

    /// Has the test under way stopped: its load is told so with the next
    /// report. `false` when none is under way.
    pub(crate) fn cancel_test(&self, home: &Home<'_>, who: &str) -> Option<TestChange> {
        let now = self.validation.now();
        let first = self.validation.mem().run.as_mut()?.cancel(now);
        let lines = first.then(|| format!("test: it is to stop, asked by {who}")).into_iter().collect();
        Some(TestChange { state: self.publish_test(home), lines })
    }

    /// Gathers one sample of `gpu` for the test under way there.
    pub(crate) fn sample_test(&self, gpu: &GpuId, sample: &TelemetrySample) {
        let now = self.validation.now();
        if let Some(run) = self.validation.mem().run.as_mut().filter(|run| &run.subject.gpu == gpu) {
            run.sample(sample, now);
        }
    }

    /// Gathers one sample of the machine's for the test under way.
    pub(crate) fn system_sample_test(&self, sample: &SystemSample) {
        if let Some(run) = self.validation.mem().run.as_mut() {
            run.system_sample(sample);
        }
    }

    /// One look at the test under way: ends it when its reports stopped,
    /// the machine slept, the adapter was unplugged (`on_battery`), or what
    /// it tests is no longer applied. Returns the lines for the log.
    pub(crate) fn tick_test(
        &self,
        home: &Home<'_>,
        targets: &[Target<'_>],
        on_battery: bool,
    ) -> Vec<String> {
        let now = self.validation.now();
        let (id, end) = {
            let mut mem = self.validation.mem();
            let Some(run) = &mut mem.run else { return Vec::new() };
            let gone = self.taken_from(&run.subject, run.started_at_unix_s);
            let battery = on_battery.then_some(End::OnBattery);
            let Some(end) = gone.or(battery).or_else(|| run.overdue(now)) else { return Vec::new() };
            (run.id, end)
        };
        self.end_test(home, targets, id, end, None).map(|(_, change)| change.lines).unwrap_or_default()
    }

    /// Ends the test `id` as `end` says, and does what follows from it. **A
    /// failure writes to hardware**: what is applied is put back. A test
    /// that has ended already answers what it came to.
    fn end_test(
        &self,
        home: &Home<'_>,
        targets: &[Target<'_>],
        id: u64,
        end: End,
        said: Option<Counted>,
    ) -> Result<(TestResult, TestChange), TestError> {
        let _op = self.begin();
        self.end_test_locked(home, targets, id, end, said)
    }

    /// [`Tuning::end_test`] for a caller that holds the operation. **Writes
    /// to hardware** also when a comparison ends with what is applied switched
    /// off: it is switched on again, or put back for good when the GPU went
    /// wrong just then. With no `targets`, for a stop of the service, it is
    /// left to what the stop does with everything that is applied.
    fn end_test_locked(
        &self,
        home: &Home<'_>,
        targets: &[Target<'_>],
        id: u64,
        end: End,
        said: Option<Counted>,
    ) -> Result<(TestResult, TestChange), TestError> {
        let now = self.validation.now();
        let run = {
            let mut mem = self.validation.mem();
            match mem.run.take() {
                Some(run) if run.id == id => run,
                other => {
                    mem.run = other;
                    let last = mem.last.as_ref().filter(|(last, _)| *last == id);
                    let result = last.ok_or(TestError::NoSuchTest(id))?.1.clone();
                    drop(mem);
                    let state = self.validation.state();
                    return Ok((result, TestChange { state, lines: Vec::new() }));
                }
            }
        };
        let mut run = run;
        if let Some(counted) = said {
            run.counted(counted);
        }
        // What the client says is judged against what is in force now: the
        // watch may not have looked since the driver was reset.
        let end = match (&end, self.taken_from(&run.subject, run.started_at_unix_s)) {
            (End::Load { end: gt_core::validation::LoadEnd::Clean, .. }, Some(gone)) => gone,
            _ => end,
        };
        let mut result = run.result(&end, now, unix_now());
        if run.subject.search_step.is_some() {
            // The search puts back what there is to put back, and it alone
            // says what this comes to.
            self.forget_aside();
            self.search_took(home, &run, &end, &result);
            self.validation.mem().last = Some((id, result.clone()));
            let state = self.publish_test(home);
            return Ok((result, TestChange { state, lines: Vec::new() }));
        }
        let mut lines = Vec::new();
        let target = targets.iter().find(|target| target.id == &run.subject.gpu);
        if let Some(target) = target.filter(|target| self.is_aside(target.id)) {
            result.detail.push_str(&self.after_aside(home, target, end.is_trouble()));
        }
        if result.outcome == TestOutcome::Failed && run.subject.values.is_some() {
            let gpu = &run.subject.gpu;
            result.detail.push_str(&self.put_back_tested(home, target, &run.subject));
            let detail = format!("a test failed: {}", result.detail);
            self.incident(home, gpu, IncidentKind::TestFailed, detail, |_| {});
        }
        lines.extend(self.conclude(home, &run.subject, &result, !end.by_the_user()));
        self.validation.mem().last = Some((id, result.clone()));
        let state = self.publish_test(home);
        Ok((result, TestChange { state, lines }))
    }

    /// What becomes of what is laid aside on `target` when its comparison
    /// ends: it is in force again, or after `trouble` put back for good, as a
    /// tune is not written to a GPU that has just gone wrong. Returns the end
    /// of the result's sentence; empty when it is as it was before.
    fn after_aside(&self, home: &Home<'_>, target: &Target<'_>, trouble: bool) -> String {
        if trouble {
            return match self.revert_locked(home, target) {
                Ok(_) => ". What was applied stays off".to_owned(),
                Err(error) => format!(". What was applied could not be put back: {error}"),
            };
        }
        match self.take_up(home, target) {
            Ok(()) => String::new(),
            Err(why) => format!(". What was applied could not be switched on again: {why}"),
        }
    }

    /// Puts back what `subject` had applied, when it is applied still.
    /// Returns what came of it, as the end of the result's sentence.
    fn put_back_tested(
        &self,
        home: &Home<'_>,
        target: Option<&Target<'_>>,
        subject: &Subject,
    ) -> String {
        let state = self.state(&subject.gpu);
        if !state.is_applied() || state.applied_at_unix_s != subject.applied_at_unix_s {
            return String::new();
        }
        let Some(target) = target else {
            return ". It could not be put back, because the GPU is not there to be written".to_owned();
        };
        match self.revert_locked(home, target) {
            Ok(_) => ". What was applied was put back".to_owned(),
            Err(error) => format!(". What was applied could not be put back: {error}"),
        }
    }

    /// Clears the stamp and, with `keep`, keeps `result`: with every profile
    /// of the values that were tested, and as the newest of the GPU.
    fn conclude(
        &self,
        home: &Home<'_>,
        subject: &Subject,
        result: &TestResult,
        keep: bool,
    ) -> Vec<String> {
        if let Some(profile) = subject.profile.as_ref().filter(|_| keep) {
            self.profiles.tested(home, &profile.id, &profile.values, result);
        }
        let kept = StoredTest {
            gpu: subject.gpu.clone(),
            profile: subject.profile.as_ref().map(|profile| profile.id.clone()),
            values: subject.values,
            result: result.clone(),
        };
        let failed = result.outcome == TestOutcome::Failed;
        let failed = subject.values.zip(subject.driver_version.clone()).filter(|_| failed);
        let failed = failed.map(|(values, driver_version)| FailedValues {
            gpu: subject.gpu.clone(),
            driver_version,
            values,
            after_s: result.figures.lasted_s,
            at_unix_s: result.at_unix_s,
        });
        let mut lines = vec![ended_line(subject, result)];
        let stored = self.validation.store(home, |file| {
            file.under_way = None;
            if keep {
                file.keep(kept);
            }
            if let Some(failed) = failed {
                file.note_failed(failed);
            }
        });
        if let Err(error) = stored {
            lines.push(format!("test: its record could not be stored: {error}"));
        }
        lines
    }

    /// Ends the test under way for a stop of the service or a shutdown of
    /// Windows. Files only: nothing is written to hardware.
    pub(crate) fn end_test_for_stop(&self, home: &Home<'_>, why: &str) -> Vec<String> {
        let Some(id) = self.validation.mem().run.as_ref().map(|run| run.id) else {
            return Vec::new();
        };
        let end = End::ServiceStops(why.to_owned());
        self.end_test(home, &[], id, end, None).map(|(_, change)| change.lines).unwrap_or_default()
    }

    /// What a start of the service finds of a test: a stamp with no test
    /// under way in this process was left by a service or a machine that
    /// went down under it. To be called after the recovery of what is
    /// applied and before anything is applied at start. Files only.
    pub(crate) fn test_at_start(&self, home: &Home<'_>, session: Option<u64>) -> Vec<String> {
        let _op = self.begin();
        let stamp = {
            let mem = self.validation.mem();
            if mem.run.is_some() {
                return Vec::new();
            }
            match &mem.file {
                Ok(file) => file.under_way.clone(),
                Err(why) => return vec![format!("test: the record of tests cannot be read: {why}")],
            }
        };
        let Some(stamp) = stamp else { return Vec::new() };
        // Only a run of Windows known to be the same clears the tune.
        let same_run = session.is_some() && stamp.boot_session == session;
        let subject = stamp.subject();
        let result = found_at_start(&subject, same_run, stamp.laid_aside, unix_now());
        if result.outcome == TestOutcome::Failed && subject.values.is_some() {
            let detail = format!("a test failed: {}", result.detail);
            self.incident(home, &subject.gpu, IncidentKind::TestFailed, detail, |_| {});
        }
        let lines = self.conclude(home, &subject, &result, true);
        self.publish_test(home);
        lines
    }

    fn publish_test(&self, home: &Home<'_>) -> TestState {
        let state = self.validation.state();
        home.events.publish_test(&state);
        state
    }

    /// Ends the test `id` as the client that ran its load says.
    pub(crate) fn end_test_as_reported(
        &self,
        home: &Home<'_>,
        targets: &[Target<'_>],
        id: u64,
        said: LoadSaid,
    ) -> Result<(TestResult, TestChange), TestError> {
        let detail = said.detail.map(|text| text.chars().take(MOST_DETAIL).collect());
        let end = End::Load { end: said.end, every_kind_checked: said.every_kind_checked, detail };
        let LoadSaid { checks, measured, memory_bytes_per_s: memory_per_s, .. } = said;
        self.end_test(home, targets, id, end, Some(Counted { checks, measured, memory_per_s }))
    }
}

/// The most characters of the client's own words that are kept.
const MOST_DETAIL: usize = 400;

/// What a client says of the end of its load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadSaid {
    /// How it ended.
    pub end: gt_core::validation::LoadEnd,
    /// Its own words about that.
    pub detail: Option<String>,
    /// Whether it checked every kind of work.
    pub every_kind_checked: bool,
    /// How many answers it checked.
    pub checks: u64,
    /// What a comparison measured, once it ran to its end.
    pub measured: Option<Measured>,
    /// How fast the memory was, in bytes a second, where the load measures it.
    pub memory_bytes_per_s: Option<u64>,
}

fn what(subject: &Subject) -> String {
    match (&subject.profile, &subject.values) {
        (Some(profile), _) => format!("the profile {}", profile.id),
        (None, Some(values)) => crate::tuning::describe(values),
        (None, None) => "the GPU's own settings".to_owned(),
    }
}

fn begun_line(subject: &Subject) -> String {
    format!("test: begun on GPU {}, of {}", subject.gpu, what(subject))
}

fn ended_line(subject: &Subject, result: &TestResult) -> String {
    let outcome = match result.outcome {
        TestOutcome::Passed => "passed",
        TestOutcome::Failed => "FAILED",
        TestOutcome::NotFinished => "not finished",
        TestOutcome::Measured => "compared",
    };
    format!("test: {outcome} on GPU {}, of {}: {}", subject.gpu, what(subject), result.detail)
}
