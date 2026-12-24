//! A search, step by step: its beginning, the values it puts in force, what
//! their tests came to, and its end. The caller of what writes to hardware
//! holds the operation; the rules are in [`super::rules`].

use gt_core::search::{
    offset_words, FailedBefore, LoadWork, SearchFault, SearchGoal, SearchOutcome, SearchResult,
    SearchState, SearchStep,
};
use gt_core::validation::{Comparison, LoadEnd, StoredTest, TestKind, TestOutcome, TestResult};
use gt_core::vf::millivolts_text;
use gt_core::{Automatic, ControlId, GpuId, ProfileDraft, TuningSource, TuningValues};

use super::file::{self, Record, SearchFile};
use super::quiet::Measured;
use super::rules::{Clocks, Course, Next, Tune};
use super::{done, Live, SearchChange, SearchError, ANSWERS_WITHIN_MS};
use crate::profiles::DraftGpu;
use crate::tuning::aside::compared_part;
use crate::tuning::searching::{tuned, NotSet};
use crate::tuning::store::TuningStoreError;
use crate::tuning::{raised_words, unix_now, without, ApplyLevel, Home, Request, Target, Tuning};
use crate::validation::silence::Silence;
use crate::validation::file::FailedValues;
use crate::validation::{compared_words, End, Run, Subject};

/// The name of the profile that comes out of a search for `goal`.
fn profile_name(goal: SearchGoal) -> &'static str {
    match goal {
        SearchGoal::Faster => "Auto-tuned",
        SearchGoal::Quieter => "Auto-tuned quiet",
        SearchGoal::Memory => "Auto-tuned memory",
    }
}

/// What a client asks a search to be.
#[derive(Debug, Clone)]
pub(crate) struct Asked<'a> {
    pub goal: SearchGoal,
    /// The version of the load it will run.
    pub load_version: &'a str,
    /// Whether to go on with the one the machine went down under.
    pub resume: bool,
    pub boot_session: Option<u64>,
    /// What the engine knows that stands in the way.
    pub why_not: Option<String>,
    /// Why it cannot begin at this moment, though it could at another: said
    /// only when nothing that lasts stands in the way.
    pub disturbed: Option<String>,
}

/// What the machine is like at a step.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Around {
    pub boot_session: Option<u64>,
    pub on_battery: bool,
}

/// What of the end of a step's test speaks against the GPU.
fn fault_of(end: &End) -> Option<SearchFault> {
    match end {
        End::Load { end: LoadEnd::Wrong, .. } => Some(SearchFault::Wrong),
        End::Load { end: LoadEnd::Lost | LoadEnd::Crashed, .. }
        | End::Gone(_)
        | End::NotSwitched(_) => Some(SearchFault::Reset),
        _ => None,
    }
}

/// Whether a comparison found any speed measurably higher that a search for
/// `goal` is about.
fn is_faster(goal: SearchGoal, result: &TestResult) -> bool {
    result.comparison.as_ref().is_some_and(|found| {
        let all = [found.memory, found.full, found.narrow];
        let of = if goal == SearchGoal::Memory { &all[..1] } else { &all[..] };
        of.iter().any(|one| one.clear && one.hundredths > 0)
    })
}

/// The clock a search for `goal` tries.
fn clock_of(goal: SearchGoal) -> ControlId {
    match goal {
        SearchGoal::Faster | SearchGoal::Quieter => ControlId::VfCurve,
        SearchGoal::Memory => ControlId::MemClockOffset,
    }
}

/// What of `before` stays applied beside what a search for `goal` tries: all
/// but its clock, and but the power limit where it looks for that too.
fn left_alone(goal: SearchGoal, before: Option<&TuningValues>) -> TuningValues {
    let beside = before.map(|before| without(before, &[clock_of(goal)])).unwrap_or_default();
    match goal {
        SearchGoal::Faster | SearchGoal::Memory => beside,
        SearchGoal::Quieter => TuningValues { power_limit_mw: None, ..beside },
    }
}

/// Whether `beside` changes a clock.
fn has_a_clock(beside: &TuningValues) -> bool {
    beside.vf_curve.is_some() || beside.memory_clock_offset_khz.is_some_and(|khz| khz != 0)
}

impl Record {
    /// What is applied beside what it tries.
    fn beside(&self) -> TuningValues {
        left_alone(self.goal, self.before.as_ref())
    }
}

impl Tuning {
    fn change_search(&self, lines: Vec<String>) -> SearchChange {
        SearchChange { state: self.search_state(), lines }
    }

    /// The search under way, one that was cut short, and how the last one
    /// ended. From memory.
    pub(crate) fn search_state(&self) -> SearchState {
        self.search.state(self.validation.step_left_s())
    }

    pub(crate) fn publish_search(&self, home: &Home<'_>) {
        home.events.publish_search(&self.search_state());
    }

    /// Changes the record: the file first, memory after it.
    fn store_search(
        &self,
        home: &Home<'_>,
        change: impl FnOnce(&mut SearchFile),
    ) -> Result<(), TuningStoreError> {
        let mut next = match &self.search.mem().file {
            Ok(file) => file.clone(),
            // Never rewritten: what it held is not known.
            Err(_) => return Ok(()),
        };
        change(&mut next);
        let written = match home.writable() {
            Some((dir, trust)) => file::save(dir, trust, &next),
            None => Ok(()),
        };
        self.search.mem().file = Ok(next);
        written
    }

    /// Begins a search on `target`. Nothing is written to hardware yet: the
    /// client asks for the first step.
    pub(crate) fn start_search(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        asked: &Asked<'_>,
    ) -> Result<(u64, SearchChange), SearchError> {
        let refuse = |why: String| Err(SearchError::NotAvailable(why));
        let _op = self.begin();
        if let Some(why) = &asked.why_not {
            return refuse(why.clone());
        }
        if self.search.under_way() {
            return refuse("a search is under way already; `gputuner tune auto stop` stops it".into());
        }
        if self.validation.under_way() {
            return refuse("a test is under way; start the search after it".into());
        }
        if home.writable().is_none() {
            return refuse(format!(
                "no search can begin here: {}. A search needs the installed service",
                home.memory_reason
            ));
        }
        if let Err(why) = &self.search.mem().file {
            return refuse(format!("no search can begin, because its record cannot be read: {why}"));
        }
        if let Some(unreadable) = self.profiles.unreadable() {
            return refuse(format!(
                "no search can begin, because the stored profiles cannot be read: {}",
                unreadable.reason
            ));
        }
        if self.state(target.id).is_unknown() {
            return refuse("what is applied to this GPU is not known, so nothing is tried on it".into());
        }
        let above = self.raised_now(target.id);
        if !above.is_empty() {
            return refuse(format!(
                "a limit above the factory maximum is applied ({}): when something fails it could \
                 not be said which of the two it was. Put it back, search, and raise it again",
                raised_words(&above)
            ));
        }
        let of_memory = asked.goal == SearchGoal::Memory;
        let clock = if of_memory { "memory" } else { "core" };
        let (step, most) = match self.clock_range(home, target, clock_of(asked.goal)) {
            Ok(range) => range,
            Err(why) => return refuse(format!("the {clock} clock of this GPU cannot be changed: {why}")),
        };
        if let Some(khz) = self.memory_clock_of_others(target).filter(|_| of_memory) {
            return refuse(format!(
                "another program has changed the memory clock by {}, so it is not known what is this \
                 GPU's own; set it back there and start again",
                offset_words(khz)
            ));
        }
        let (before, before_profile) = self.applied_as_asked(target.id).unzip();
        let course = if asked.resume {
            let left = self.search.mem().file.as_ref().ok().and_then(|file| file.left.clone());
            let left = left.filter(|left| &left.gpu == target.id && left.goal == asked.goal);
            let Some(left) = left else {
                return refuse("there is no search to go on with on this GPU".into());
            };
            if left.driver_version != target.driver_version {
                return refuse(
                    "the graphics driver is another one than when the search was cut short; start \
                     a new one"
                        .into(),
                );
            }
            left.course
        } else {
            let course = if of_memory { Course::memory(step, most) } else { Course::new(step, most) };
            let Some(course) = course else {
                return refuse(format!("this GPU's {clock} clock cannot be raised"));
            };
            let course = course.beside(has_a_clock(&left_alone(asked.goal, before.as_ref())));
            match asked.goal {
                SearchGoal::Faster | SearchGoal::Memory => course,
                SearchGoal::Quieter => course.quieter(self.power_range(home, target)),
            }
        };
        if let Some(why) = &asked.disturbed {
            return refuse(why.clone());
        }
        let beside = left_alone(asked.goal, before.as_ref());
        let own_limit_mw = self.own_power_limit(home, target, &beside);
        let started = unix_now();
        // Stopped before it tries anything, it stays as it was.
        let left = asked.resume.then(|| course.clone());
        let record = Record {
            gpu: target.id.clone(),
            goal: asked.goal,
            before,
            before_profile: before_profile.flatten(),
            started_at_unix_s: started,
            boot_session: asked.boot_session,
            driver_version: target.driver_version.clone(),
            course,
        };
        let stored = self.store_search(home, |file| {
            let version = file.version;
            *file = SearchFile { version, under_way: Some(record.clone()), left: None, last: None };
        });
        if let Err(error) = stored {
            let _ = self.store_search(home, |file| file.under_way = None);
            return Err(SearchError::Store(error));
        }
        let now = self.validation.now();
        let id = {
            let mut mem = self.search.mem();
            // The time, unless two begin within a second.
            let id = mem.ended.as_ref().map_or(started, |(last, _)| started.max(last + 1));
            mem.run = Some(Live {
                id,
                record,
                load_version: asked.load_version.to_owned(),
                began: now,
                silence: Silence::broken(now),
                test: None,
                in_force: None,
                lost: None,
                waits: None,
                own_limit_mw,
                away: None,
                failed_before: false,
                touched: false,
                stopping: false,
                taken_away: false,
                ending: None,
                proof: None,
                compared: None,
                left,
            });
            id
        };
        self.publish_search(home);
        let line = format!("search: begun on GPU {}", target.id);
        Ok((id, self.change_search(vec![line])))
    }

    /// What the client that runs the search `id` does next. **Writes to
    /// hardware**: the value of the next step, or at the end what comes of
    /// the search. With no `target_of` the engine is being replaced.
    pub(crate) fn next_search_step<'a>(
        &self,
        home: &Home<'_>,
        target_of: Option<&dyn Fn() -> Target<'a>>,
        id: u64,
        around: Around,
    ) -> Result<(SearchStep, SearchChange), SearchError> {
        let _op = self.begin();
        let answer = |step| Ok((step, self.change_search(Vec::new())));
        let ended = |tuning: &Self, lines: Vec<String>| {
            let result = tuning.search.mem().ended.as_ref().filter(|(ended, _)| *ended == id).cloned();
            let (_, result) = result.ok_or(SearchError::NoSuchSearch(id))?;
            Ok((done(result), tuning.change_search(lines)))
        };
        let now = self.validation.now();
        let testing = {
            let mut mem = self.search.mem();
            match mem.run.as_mut().filter(|live| live.id == id) {
                Some(live) => {
                    live.silence = Silence::broken(now);
                    live.test.is_some()
                }
                None => {
                    drop(mem);
                    return ended(self, Vec::new());
                }
            }
        };
        if testing {
            let why = "a step of this search is under way; say how it ended first";
            return Err(SearchError::NotAvailable(why.to_owned()));
        }
        let Some(target_of) = target_of else { return answer(SearchStep::Wait) };
        if !self.search_may_go_on(home, target_of, around) {
            return if self.search.under_way() { answer(SearchStep::Wait) } else { ended(self, Vec::new()) };
        }
        let begun = self.begin_step(home, target_of, around);
        self.publish_search(home);
        if let Some(step) = begun {
            return answer(step);
        }
        let lines = self.settle_search_locked(home, target_of, around);
        if self.search.under_way() { answer(SearchStep::Wait) } else { ended(self, lines) }
    }

    /// Whether the search may write its next value: nothing has ended it,
    /// and the driver answers. One that was ended is ended here.
    fn search_may_go_on<'a>(
        &self,
        home: &Home<'_>,
        target_of: &dyn Fn() -> Target<'a>,
        around: Around,
    ) -> bool {
        self.log_search(self.settle_search_locked(home, target_of, around));
        let look = |live: &mut Live| {
            (live.waits, clock_of(live.record.goal), live.record.beside(), live.own_limit_mw)
        };
        let Some((waits, clock, beside, limit)) = self.search.with(look) else { return false };
        let Some(waits) = waits else { return true };
        if !waits.opened || !Self::answers_again(&target_of(), clock, &beside, limit.is_some()) {
            return false;
        }
        self.search.with(|live| live.waits = None);
        match Self::give_back_power_limit(&target_of(), limit) {
            Ok(line) => {
                self.log_search(line.into_iter().collect());
                true
            }
            // What was proved below another limit would say little of this one.
            Err(why) => {
                self.search.with(|live| live.end_as(SearchOutcome::Ended, why));
                false
            }
        }
    }

    /// Puts the next value in force and begins its test. `None` when it
    /// could not: then the driver was reset, or the search is to end.
    fn begin_step<'a>(
        &self,
        home: &Home<'_>,
        target_of: &dyn Fn() -> Target<'a>,
        around: Around,
    ) -> Option<SearchStep> {
        let wants = self.search.with(|live| live.record.course.wants_voltage()).flatten();
        if let Some((offset_khz, top_khz)) = wants {
            match self.voltage_limit_for(home, &target_of(), offset_khz, top_khz) {
                Ok(limit) => self.search.with(|live| live.record.course.has_voltage(limit)),
                Err(why) => {
                    self.not_set(NotSet::Failed(why), Tune::default());
                    return None;
                }
            };
        }
        let (record, load_version) = self.search.with(|live| {
            live.record.boot_session = around.boot_session;
            (live.record.clone(), live.load_version.clone())
        })?;
        let (_, tune) = record.course.stage();
        let usual = |kind: TestKind| (kind.least_seconds(), kind.seconds());
        // The memory's own minute is in all of its steps, so that its speeds
        // can be compared; it is a stability test as well.
        let (hard, cycle) = match record.goal {
            SearchGoal::Faster | SearchGoal::Quieter => (LoadWork::Hard, LoadWork::Cycle),
            SearchGoal::Memory => (LoadWork::Memory, LoadWork::Memory),
        };
        let (kind, work, length) = match record.course.next() {
            Next::Settle(least, most) => (TestKind::Check, hard, (least, most)),
            Next::Climb(_) => (TestKind::Check, hard, usual(TestKind::Check)),
            Next::Prove(_) => (TestKind::Stability, cycle, super::rules::PROOF_SECONDS),
            Next::Fit(_) | Next::Compare(_) => {
                (TestKind::Comparison, LoadWork::Compare, usual(TestKind::Comparison))
            }
            Next::End(..) => return None,
        };
        // On disk before anything is written: a machine that goes down now is
        // known to have gone down at this value.
        let beside = record.beside();
        if let Err(error) = self.store_search(home, |file| file.under_way = Some(record)) {
            let why = format!("its record could not be stored: {error}");
            self.search.with(|live| live.end_as(SearchOutcome::Ended, why));
            return None;
        }
        let in_force = self.search.with(|live| {
            live.touched = true;
            live.lost = None;
            live.in_force
        })?;
        let target = target_of();
        if in_force != Some(tune) {
            let marks = self.marks(target.id);
            if let Err(why) = self.set_tune(home, target_of, &beside, tune, in_force) {
                self.restore_marks(home, target.id, marks);
                self.not_set(why, tune);
                return None;
            }
        }
        let state = self.state(target.id);
        let subject = Subject {
            gpu: target.id.clone(),
            kind,
            values: state.applied,
            applied_at_unix_s: state.applied_at_unix_s,
            profile: None,
            raised_power_limit_mw: None,
            driver_version: target.driver_version.clone(),
            vbios_version: target.vbios_version.clone(),
            load_version,
            search_step: Some(length),
        };
        let test = self.begin_run(home, subject);
        self.search.with(|live| {
            live.in_force = Some(tune);
            live.test = Some(test);
        });
        Some(SearchStep::Test { id: test, kind, work, seconds: length.1 })
    }

    /// What it means that `tune` could not be put in force: a value the
    /// driver did not take has failed, as one is that resets it; the GPU's
    /// own clock is tried once more with the driver opened anew.
    fn not_set(&self, why: NotSet, tune: Tune) {
        let now = self.validation.now();
        self.search.with(|live| match why {
            NotSet::Refused(why) => {
                live.in_force = None;
                live.end_as(SearchOutcome::Ended, why);
            }
            NotSet::Failed(why) => {
                live.was_reset(now);
                if !tune.is_own() {
                    live.record.course.failed(0, SearchFault::Reset, &why);
                    live.left = live.record.course.clone().cut_short();
                } else if live.failed_before {
                    live.end_as(SearchOutcome::Ended, why);
                } else {
                    live.failed_before = true;
                }
            }
        });
    }

    /// Takes what the test of a step came to, which has just ended. Memory
    /// only. The caller holds the operation.
    pub(crate) fn search_took(&self, home: &Home<'_>, run: &Run, end: &End, result: &TestResult) {
        let now = self.validation.now();
        let line = self.search.with(|live| {
            if live.test != Some(run.id) {
                return None;
            }
            let tried = live.record.course.clone();
            let (_, tune) = tried.stage();
            let compared = result.comparison.as_ref();
            let mut line = compared.map(|found| compared_line(tune, found));
            if live.record.goal == SearchGoal::Memory && run.subject.kind == TestKind::Check {
                line = run.memory_per_s().map(|speed| memory_line(tune, speed));
            }
            live.test = None;
            live.silence = Silence::broken(now);
            let fault = fault_of(end);
            if fault == Some(SearchFault::Reset) {
                live.was_reset(now);
            }
            if run.subject.kind == TestKind::Comparison {
                // It may have ended with the values laid aside.
                live.in_force = None;
            }
            if let Some(fair) = live.took(run, end, result, fault).filter(|fair| compared != Some(fair)) {
                let line = line.get_or_insert_default();
                line.push_str(&format!("; against its own settings when hot {}", measured_words(&fair)));
            }
            if !tune.is_own() {
                live.left = match fault {
                    Some(_) => live.record.course.clone().cut_short(),
                    None => tried.stopped(result.figures.lasted_s),
                };
            }
            if live.stopping {
                live.end_as(SearchOutcome::Stopped, "it was stopped");
            }
            line
        });
        self.log_search(line.flatten().into_iter().collect());
        self.publish_search(home);
    }

    /// Ends the search when something has ended it and the driver answers,
    /// or has not for too long; for the service's every look, and after each
    /// test. **Writes to hardware** then. Returns the lines for the log.
    pub(crate) fn settle_search<'a>(
        &self,
        home: &Home<'_>,
        target_of: &dyn Fn() -> Target<'a>,
        around: Around,
    ) -> Vec<String> {
        // An operation in progress: the next look sees to it.
        let Some(_op) = self.try_begin() else { return Vec::new() };
        self.settle_search_locked(home, target_of, around)
    }

    /// The same while the GPU is not there: a search waits for it as long as
    /// for a driver that was reset, and then ends without it. Files only.
    pub(crate) fn settle_search_without_gpu(&self, home: &Home<'_>) -> Vec<String> {
        let Some(_op) = self.try_begin() else { return Vec::new() };
        let now = self.validation.now();
        let over = self.search.with(|live| {
            let since = *live.away.get_or_insert(now);
            let away = now.awake_ms.saturating_sub(since.awake_ms);
            live.test.is_none() && away >= ANSWERS_WITHIN_MS
        });
        if over != Some(true) {
            return Vec::new();
        }
        let Some(live) = self.search.mem().run.take() else { return Vec::new() };
        let gone = || (SearchOutcome::Ended, "the GPU was not there any more".to_owned());
        let (outcome, detail) = live.ending.unwrap_or_else(gone);
        // Nothing could be put back either.
        let result = result_without(&live.record, outcome, detail);
        self.conclude_search(home, live.id, &live.record, result, live.touched, None)
    }

    fn settle_search_locked<'a>(
        &self,
        home: &Home<'_>,
        target_of: &dyn Fn() -> Target<'a>,
        around: Around,
    ) -> Vec<String> {
        let now = self.validation.now();
        let look = self.search.with(|live| {
            live.away = None;
            if live.test.is_some() {
                return None;
            }
            if let Some(why) = live.stands_in_the_way(now, around.on_battery) {
                live.end_as(SearchOutcome::Ended, why);
            }
            if let Next::End(outcome, detail) = live.record.course.next() {
                live.end_as(outcome, detail);
            }
            let overdue = live.waits.is_some_and(|waits| {
                now.awake_ms.saturating_sub(waits.since.awake_ms) >= ANSWERS_WITHIN_MS
            });
            if overdue {
                let why = "the GPU did not answer again after its driver was reset";
                live.end_as(SearchOutcome::Ended, why);
            }
            let waits = live.waits.filter(|_| !overdue);
            let clock = clock_of(live.record.goal);
            Some((live.ending.clone()?, waits, clock, live.record.beside(), live.own_limit_mw))
        });
        let Some((mut ending, waits, clock, beside, limit)) = look.flatten() else { return Vec::new() };
        let mut lines = Vec::new();
        if let Some(waits) = waits {
            if !waits.opened || !Self::answers_again(&target_of(), clock, &beside, limit.is_some()) {
                return Vec::new();
            }
            match Self::give_back_power_limit(&target_of(), limit) {
                Ok(line) => lines.extend(line),
                Err(why) => ending.1 = format!("{}; {why}", ending.1),
            }
        }
        lines.extend(self.finish_search(home, target_of, ending));
        lines
    }

    /// Ends the search under way as `ending` says: with what it found stored
    /// as a profile and applied, or with what was applied before. **Writes to
    /// hardware.** Returns the lines for the log.
    fn finish_search<'a>(
        &self,
        home: &Home<'_>,
        target_of: &dyn Fn() -> Target<'a>,
        ending: (SearchOutcome, String),
    ) -> Vec<String> {
        let Some(live) = self.search.mem().run.take() else { return Vec::new() };
        let (mut outcome, mut detail) = ending;
        let mut profile = None;
        let mut failed_before = None;
        let (_, tune) = live.record.course.stage();
        if outcome == SearchOutcome::Found {
            // Asked first: the profile takes the new pass in its place.
            failed_before = self.failed_before(&live.record, target_of().pci, tune);
            match self.keep_found(home, target_of, &live, tune) {
                Ok((id, more)) => {
                    profile = Some(id);
                    detail.push_str(&more);
                }
                Err(why) => {
                    outcome = SearchOutcome::Ended;
                    detail = format!("{} was found, but could not be stored: {why}", tune_words(tune));
                    failed_before = None;
                }
            }
        }
        let mut trouble = false;
        if profile.is_none() && live.touched && !live.taken_away {
            let (before, id) = (live.record.before.as_ref(), live.record.before_profile.as_deref());
            if let Err(why) = self.as_before_the_search(home, target_of, before, id) {
                trouble = true;
                detail = format!("{detail}; {why}");
            }
        }
        let result = SearchResult {
            gpu: live.record.gpu.clone(),
            goal: live.record.goal,
            outcome,
            detail,
            at_unix_s: unix_now(),
            offset_khz: profile.is_some().then_some(tune.clock_khz()),
            limit_uv: tune.limit_uv.filter(|_| profile.is_some()),
            power_limit_mw: tune.power_limit_mw.filter(|_| profile.is_some()),
            profile,
            failures: live.record.course.failures().to_vec(),
            failed_before,
        };
        // Only a stop by the user, with everything as it was before.
        let kept = outcome == SearchOutcome::Stopped && !trouble && !live.taken_away;
        let left = live.left.filter(|_| kept).map(|course| Record { course, ..live.record.clone() });
        self.conclude_search(home, live.id, &live.record, result, trouble, left)
    }

    /// The lowest value at or below that of `tune` that had failed with this
    /// driver ([`asks_no_more`]): in a test, in an earlier search, or as a
    /// profile of the GPU's `model`. From memory.
    fn failed_before(
        &self,
        record: &Record,
        model: Option<gt_core::PciIds>,
        tune: Tune,
    ) -> Option<FailedBefore> {
        let driver = record.driver_version.as_deref()?;
        let found = record.beside().overlaid_with(&tuned(tune));
        let noted = self.validation.failed(&record.gpu, driver).into_iter();
        let noted = noted.map(|one| (one.values, one.after_s, one.at_unix_s));
        let profiles = self.profiles.list().into_iter().filter_map(|profile| {
            let test = profile.tests.stability?;
            let counts = Some(profile.gpu_model) == model
                && test.outcome == TestOutcome::Failed
                && test.driver_version.as_deref() == Some(driver);
            counts.then_some((profile.values, test.figures.lasted_s, test.at_unix_s))
        });
        noted
            .chain(profiles)
            .filter_map(|(values, after_s, at_unix_s)| {
                let offset_khz = asks_no_more(record.goal, &values, &found)?;
                Some(FailedBefore { offset_khz, after_s, at_unix_s })
            })
            .min_by_key(|one| (one.offset_khz, std::cmp::Reverse(one.at_unix_s)))
    }

    /// Notes what failed in the search of `record` with the values that
    /// failed, for later searches.
    fn note_search_failures(&self, home: &Home<'_>, record: &Record) {
        let Some(driver) = &record.driver_version else { return };
        let failed = record.course.failures().iter().map(|failure| FailedValues {
            gpu: record.gpu.clone(),
            driver_version: driver.clone(),
            values: record.beside().overlaid_with(&tuned(Tune::of_failure(record.goal, failure))),
            after_s: failure.after_s,
            at_unix_s: unix_now(),
        });
        self.validation.note_failed(home, failed.collect());
    }

    /// Records how the search `id` of `record` ended, and how it can be gone
    /// on with (`left`). The result of one the user stopped is not kept, unless
    /// there was `trouble`; what failed in it is.
    fn conclude_search(
        &self,
        home: &Home<'_>,
        id: u64,
        record: &Record,
        result: SearchResult,
        trouble: bool,
        left: Option<Record>,
    ) -> Vec<String> {
        self.note_search_failures(home, record);
        let mut lines = vec![ended_line(&result)];
        let keep = result.outcome != SearchOutcome::Stopped || trouble;
        let last = keep.then(|| result.clone());
        let stored = self.store_search(home, |file| {
            (file.under_way, file.left, file.last) = (None, left, last);
        });
        if let Err(error) = stored {
            lines.push(format!("search: its record could not be stored: {error}"));
        }
        self.search.mem().ended = Some((id, result));
        self.publish_search(home);
        lines
    }

    /// Stores what `live` found, `tune` with everything beside it, as a
    /// profile with its two results, and applies it: on trial. **Writes to
    /// hardware.** Returns the profile's id and the end of the sentence.
    fn keep_found<'a>(
        &self,
        home: &Home<'_>,
        target_of: &dyn Fn() -> Target<'a>,
        live: &Live,
        tune: Tune,
    ) -> Result<(String, String), String> {
        let target = target_of();
        let values = live.record.beside().overlaid_with(&tuned(tune));
        let of_model = |profile: &&gt_core::Profile| Some(profile.gpu_model) == target.pci;
        let list = self.profiles.list();
        // One that holds just this already is that one.
        let same = list.iter().filter(of_model).find(|profile| profile.values == values);
        let profile = match same {
            Some(profile) => profile.clone(),
            None => {
                let names: Vec<String> =
                    list.iter().filter(of_model).map(|profile| profile.name.to_lowercase()).collect();
                let draft = ProfileDraft {
                    id: None,
                    name: free_name(profile_name(live.record.goal), &names),
                    gpu: Some(target.id.clone()),
                    values,
                    automatic: Automatic::NONE,
                };
                let gpu = DraftGpu { id: target.id.clone(), pci: target.pci };
                let level = ApplyLevel::Tune;
                self.put_profile_locked(home, &draft, Some(&gpu), |_| Some(target_of()), level)
                    .map_err(|error| error.to_string())?
            }
        };
        let request = Request::of_profile(&profile, TuningSource::Profile, ApplyLevel::Tune);
        let applied = match live.in_force {
            Some(_) => Ok(()),
            // Not certain, as after a comparison: from the beginning.
            None => self.revert_locked(home, &target).map(|_| ()),
        };
        let applied = applied.and_then(|()| self.apply_locked(home, target_of, &request));
        for result in [&live.proof, &live.compared].into_iter().flatten() {
            self.profiles.tested(home, &profile.id, &profile.values, result);
        }
        let kept = [&live.proof, &live.compared].into_iter().flatten().map(|result| StoredTest {
            gpu: target.id.clone(),
            profile: Some(profile.id.clone()),
            values: Some(values),
            result: result.clone(),
        });
        self.validation.keep(home, kept.collect());
        let more = applied.err().map(|error| format!("; it is stored as {}, but could not be applied: {error}", profile.name));
        Ok((profile.id, more.unwrap_or_default()))
    }

    /// Has the search under way stopped, for the client `who`. The caller
    /// settles it afterwards ([`Tuning::settle_search`]).
    pub(crate) fn cancel_search(&self, home: &Home<'_>, who: &str) -> Result<SearchChange, SearchError> {
        let first = self.search.with(|live| {
            let first = !std::mem::replace(&mut live.stopping, true);
            if live.test.is_none() {
                live.end_as(SearchOutcome::Stopped, "it was stopped");
            }
            (first, live.test.is_some())
        });
        let Some((first, testing)) = first else {
            return Err(SearchError::NotAvailable("no search is under way".to_owned()));
        };
        if testing {
            self.cancel_test(home, who);
        }
        self.publish_search(home);
        let line = first.then(|| format!("search: it is to stop, asked by {who}"));
        Ok(self.change_search(line.into_iter().collect()))
    }

    /// Notes that somebody puts back what is applied to `gpu`: a search
    /// there has ended with it, and applies nothing again. The caller holds
    /// the operation and has put it back.
    pub(crate) fn search_put_back(&self, home: &Home<'_>, gpu: &GpuId) {
        let mut mem = self.search.mem();
        if !mem.run.as_ref().is_some_and(|live| &live.record.gpu == gpu) {
            return;
        }
        let Some(live) = mem.run.take() else { return };
        drop(mem);
        let why = "what was applied was put back".to_owned();
        let result = result_without(&live.record, SearchOutcome::Stopped, why);
        self.log_search(self.conclude_search(home, live.id, &live.record, result, false, None));
    }

    /// Tells the search on `gpu` that its values were found gone, as `what`
    /// says; false when none holds the GPU. The entry stays as it is, and
    /// the search puts everything back itself. A reset of the driver takes
    /// the clock it tries with it (`by_a_reset`, [`Searches::blames_a_reset`]),
    /// and only a raised one can have caused it: anything else is another
    /// program's doing, which ends the search and says nothing of the value.
    pub(crate) fn search_lost(&self, gpu: &GpuId, what: &str, by_a_reset: bool) -> bool {
        if !self.search.holds(gpu) {
            return false;
        }
        let now = self.validation.now();
        self.search.with(|live| {
            live.lost.get_or_insert_with(|| (what.to_owned(), by_a_reset));
            live.in_force = None;
            if live.test.is_some() || live.waits.is_some() {
                return;
            }
            if by_a_reset {
                live.was_reset(now);
            } else {
                live.end_as(SearchOutcome::Ended, format!("something else changed it: {what}"));
            }
        });
        true
    }

    /// How the test of the step under way on `gpu` ends when its values were
    /// found gone.
    pub(crate) fn search_loss(&self, gpu: &GpuId) -> Option<End> {
        let (what, by_a_reset) =
            self.search.with(|live| live.lost.clone().filter(|_| &live.record.gpu == gpu))??;
        Some(if by_a_reset { End::Gone(what) } else { End::Meddled(what) })
    }

    /// Forgets a search that was cut short, and how the last one ended.
    pub(crate) fn discard_search(&self, home: &Home<'_>) -> Result<SearchChange, SearchError> {
        let _op = self.begin();
        if self.search.under_way() {
            let why = "a search is under way; stop it instead";
            return Err(SearchError::NotAvailable(why.to_owned()));
        }
        self.store_search(home, |file| (file.left, file.last) = (None, None))
            .map_err(|error| SearchError::NotAvailable(format!("its record could not be stored: {error}")))?;
        self.publish_search(home);
        Ok(self.change_search(Vec::new()))
    }

    /// Ends a search for a stop of the service or a shutdown of Windows.
    /// Files only: the stop puts back what is applied.
    pub(crate) fn end_search_for_stop(&self, home: &Home<'_>, why: &str) -> Vec<String> {
        let _op = self.begin();
        let Some(live) = self.search.mem().run.take() else { return Vec::new() };
        let result = result_without(&live.record, SearchOutcome::Ended, format!("it ended {why}"));
        self.conclude_search(home, live.id, &live.record, result, false, None)
    }

    /// What an engine finds of a search when it is taken into use: one under
    /// way goes on, as the driver has just been opened anew. A record with
    /// none under way was left by a service or a machine that went down:
    /// then the value it tried has failed, and the search can be gone on with
    /// below it, once. To be called after the recovery of what is applied,
    /// which has put it back. Files only.
    pub(crate) fn search_at_start(&self, home: &Home<'_>, session: Option<u64>) -> Vec<String> {
        let _op = self.begin();
        let live = self.search.with(|live| {
            if let Some(waits) = &mut live.waits {
                waits.opened = true;
            }
        });
        if live.is_some() {
            return Vec::new();
        }
        let record = match &self.search.mem().file {
            Ok(file) => file.under_way.clone(),
            Err(why) => return vec![format!("search: its record cannot be read: {why}")],
        };
        let Some(mut record) = record else { return Vec::new() };
        // Only a run of Windows known to be the same clears the value.
        if session.is_some() && record.boot_session == session {
            let why = "the service ended while the search ran".to_owned();
            let result = result_without(&record, SearchOutcome::Ended, why);
            return self.conclude_search(home, 0, &record, result, false, None);
        }
        let goes_on = record.course.went_down();
        if !goes_on {
            let (outcome, detail) = match record.course.next() {
                Next::End(outcome, detail) => (outcome, detail),
                _ => (SearchOutcome::Ended, "the machine went down".to_owned()),
            };
            let result = result_without(&record, outcome, detail);
            return self.conclude_search(home, 0, &record, result, false, None);
        }
        self.note_search_failures(home, &record);
        let at = record.course.failures().last().map_or(0, |failure| failure.offset_khz);
        let mut lines = vec![format!(
            "search: the machine went down while {} was tried on GPU {}; it can be gone on with \
             below that",
            offset_words(at),
            record.gpu
        )];
        let stored = self.store_search(home, |file| (file.under_way, file.left) = (None, Some(record)));
        if let Err(error) = stored {
            lines.push(format!("search: its record could not be stored: {error}"));
        }
        self.publish_search(home);
        lines
    }

    /// Lines of a search that ended where nobody takes them for the log:
    /// kept for the next look of the service.
    fn log_search(&self, lines: Vec<String>) {
        self.search.mem().unsaid.extend(lines);
    }

    /// The lines that were kept.
    pub(crate) fn search_lines(&self) -> Vec<String> {
        std::mem::take(&mut self.search.mem().unsaid)
    }
}

impl Live {
    /// Takes what the test `run` of a step came to. Returns what a comparison
    /// is taken for that looks for the limits of the curve.
    fn took(
        &mut self,
        run: &Run,
        end: &End,
        result: &TestResult,
        fault: Option<SearchFault>,
    ) -> Option<Comparison> {
        let after_s = result.figures.lasted_s;
        if let Some(fault) = fault {
            let own = run.on_its_own() && !matches!(end, End::NotSwitched(_));
            if own {
                let why = format!("this GPU makes errors at its own settings: {}", result.detail);
                self.end_as(SearchOutcome::OwnErrors, why);
            } else {
                self.record.course.failed(after_s, fault, &result.detail);
            }
            return None;
        }
        match result.outcome {
            TestOutcome::Passed => {
                if run.subject.kind == TestKind::Stability {
                    self.proof = Some(result.clone());
                }
                let (full_khz, top_khz) = run.clocks_khz();
                let memory_per_s = run.memory_per_s();
                self.record.course.passed(Clocks { full_khz, top_khz, memory_per_s });
                if run.subject.kind == TestKind::Stability && self.record.goal == SearchGoal::Quieter {
                    // Its comparison came first.
                    let compared = self.compared.as_ref().and_then(|one| one.comparison.as_ref());
                    let saved = compared.map(saved_words).unwrap_or_default();
                    self.end_as(SearchOutcome::Found, self.held_words(&saved));
                }
            }
            TestOutcome::Measured if self.record.goal == SearchGoal::Quieter => {
                return self.took_fit(run, result);
            }
            TestOutcome::Measured => {
                // With other values beside the clock the comparison is with
                // the GPU's own settings of those too, and says little of the
                // clock: that it rose, or the memory's speed, was seen on the
                // way up.
                let beside = !compared_part(&self.record.beside()).is_empty();
                self.compared = Some(result.clone());
                let goal = self.record.goal;
                if self.record.course.compared(beside || is_faster(goal, result)).is_some() {
                    let gained = match (goal, result.comparison.as_ref()) {
                        (_, None) => result.detail.clone(),
                        (SearchGoal::Memory, Some(found)) => gained_memory_words(found),
                        (_, Some(found)) => gained_words(found),
                    };
                    self.end_as(SearchOutcome::Found, self.held_words(&gained));
                }
            }
            TestOutcome::Failed | TestOutcome::NotFinished => {
                self.taken_away = matches!(end, End::Changed);
                let outcome =
                    if end.by_the_user() { SearchOutcome::Stopped } else { SearchOutcome::Ended };
                self.end_as(outcome, result.detail.clone());
            }
        }
        None
    }

    /// Takes what a comparison came to that looks for the limits of the
    /// curve. Returns what it is taken for.
    fn took_fit(&mut self, run: &Run, result: &TestResult) -> Option<Comparison> {
        let found = result.comparison.clone().zip(run.speeds());
        let found = found.map(|(found, speeds)| self.record.course.fairly(found, speeds));
        let measured = found.as_ref().and_then(|found| {
            let (own_mw, tune_mw) = found.power_own_mw.zip(found.power_tune_mw)?;
            let (faster, top_faster) = (found.full.hundredths, found.narrow.hundredths);
            Some(Measured { faster, top_faster, own_mw, tune_mw })
        });
        let Some(measured) = measured else {
            let why = "how much power this GPU draws could not be read";
            self.end_as(SearchOutcome::Ended, why);
            return found;
        };
        if self.record.course.fitted(measured) {
            let detail = found.as_ref().map(|found| compared_words(found.full));
            self.compared = Some(TestResult {
                detail: detail.unwrap_or_default(),
                comparison: found.clone(),
                ..result.clone()
            });
        }
        found
    }

    /// What has held, and what comes of it.
    fn held_words(&self, gained: &str) -> String {
        let (_, tune) = self.record.course.stage();
        let held = gt_core::validation::lasted_words(super::rules::PROOF_SECONDS.0);
        format!("{} held for {held}; {gained}", tune_words(tune))
    }
}

/// `name`, or with the first number that is free among `taken`, which are in
/// lower case.
fn free_name(name: &str, taken: &[String]) -> String {
    let free = |name: &String| !taken.contains(&name.to_lowercase());
    std::iter::once(name.to_owned())
        .chain((2..).map(|number| format!("{name} {number}")))
        .find(free)
        .unwrap_or_else(|| name.to_owned())
}

/// `+90 MHz`, or `+90 MHz with a voltage limit of 900 mV and a power limit of
/// 118 W`.
fn tune_words(tune: Tune) -> String {
    let Tune { limit_uv, power_limit_mw, .. } = tune;
    let voltage = limit_uv.map(|uv| format!("a voltage limit of {}", millivolts_text(uv)));
    let power = power_limit_mw.map(|mw| format!("a power limit of {} W", watts(mw)));
    let limits: Vec<String> = voltage.into_iter().chain(power).collect();
    let offset = offset_words(tune.clock_khz());
    if limits.is_empty() { offset } else { format!("{offset} with {}", limits.join(" and ")) }
}

/// What a comparison of the search measured, for the log: the numbers as they
/// are, also where they are no clear difference.
fn compared_line(tune: Tune, found: &Comparison) -> String {
    let heat = if found.heat_limited { "; held back by heat" } else { "" };
    let (tune, measured) = (tune_words(tune), measured_words(found));
    format!("search: {tune} compared with the GPU's own settings: {measured}{heat}")
}

/// How fast the memory was in a step of the way up, for the log.
fn memory_line(tune: Tune, bytes_per_s: u64) -> String {
    let speed = bytes_per_s as f64 / 1e9;
    format!("search: the memory ran at {speed:.1} GB/s with {}", offset_words(tune.clock_khz()))
}

fn measured_words(found: &Comparison) -> String {
    let percent = |hundredths: i32| format!("{:+.2} %", f64::from(hundredths) / 100.0);
    let drawn = found.power_own_mw.zip(found.power_tune_mw);
    let drawn = drawn.map(|(own, tune)| format!("; {} W instead of {} W", watts(tune), watts(own)));
    format!(
        "{} at full load, {} at its highest clock, {} in its memory{}",
        percent(found.full.hundredths),
        percent(found.narrow.hundredths),
        percent(found.memory.hundredths),
        drawn.unwrap_or_default(),
    )
}

fn watts(mw: u32) -> u32 {
    (mw + 500) / 1000
}

/// The result of a search that found nothing.
fn result_without(record: &Record, outcome: SearchOutcome, detail: String) -> SearchResult {
    SearchResult {
        gpu: record.gpu.clone(),
        goal: record.goal,
        outcome,
        detail,
        at_unix_s: unix_now(),
        offset_khz: None,
        limit_uv: None,
        power_limit_mw: None,
        profile: None,
        failures: record.course.failures().to_vec(),
        failed_before: None,
    }
}

/// What the clock a search for `goal` looks for was raised by in `failed`,
/// when these values asked no more of the GPU than `found`: that clock raised
/// by as much or less, and no change of the other one that `found` does not
/// have, which could be to blame in its place. A limit makes no part of a
/// curve safer, so what the limits were is no matter; nor are the fans. Pure.
fn asks_no_more(goal: SearchGoal, failed: &TuningValues, found: &TuningValues) -> Option<i32> {
    let offset = |values: &TuningValues| Some(values.vf_curve?.shape()?.offset_khz);
    if goal == SearchGoal::Memory {
        let (failed_khz, found_khz) = (failed.memory_clock_offset_khz?, found.memory_clock_offset_khz?);
        let lowered_or_none = failed.vf_curve.is_none() || offset(failed).is_some_and(|khz| khz <= 0);
        let no_higher = offset(failed).zip(offset(found)).is_some_and(|(one, other)| one <= other);
        let blames_the_memory = lowered_or_none || no_higher || failed.vf_curve == found.vf_curve;
        return (failed_khz > 0 && failed_khz <= found_khz && blames_the_memory).then_some(failed_khz);
    }
    let (failed_khz, found_khz) = (offset(failed)?, offset(found)?);
    let memory = failed.memory_clock_offset_khz.filter(|&khz| khz != 0);
    let blames_the_curve = memory.is_none() || memory == found.memory_clock_offset_khz;
    (failed_khz > 0 && failed_khz <= found_khz && blames_the_curve).then_some(failed_khz)
}

/// What a value that was found saves, as a sentence. Pure.
fn saved_words(found: &Comparison) -> String {
    let speed = match found.full.in_words() {
        Some(words) => format!("is {words} than"),
        None => "is as fast as".to_owned(),
    };
    let drawn = found.power_own_mw.zip(found.power_tune_mw).map(|(own, tune)| {
        format!("draws {} W instead of {} W and ", watts(tune), watts(own))
    });
    format!("at full load it {}{speed} at the GPU's own settings", drawn.unwrap_or_default())
}

/// What a value that was found gains, as a sentence: the full load first. When
/// nothing could be measured there, the highest clock, and the power where it
/// fell. Pure.
fn gained_words(found: &Comparison) -> String {
    const THAN: &str = "than the GPU's own settings";
    if let Some(words) = found.full.in_words() {
        return format!("at full load it is {words} {THAN}");
    }
    let mut out = match found.narrow.in_words() {
        Some(words) => {
            format!("its highest clock is {words} {THAN}; at full load no difference was measured")
        }
        None => "at full load no difference to the GPU's own settings was measured".to_owned(),
    };
    // A few watts are the difference between two pieces of the same side.
    let less = |(own, tune): &(u32, u32)| u64::from(*tune) * 100 <= u64::from(*own) * 97;
    if let Some((own, tune)) = found.power_own_mw.zip(found.power_tune_mw).filter(less) {
        out.push_str(&format!(", with {} W instead of {} W", watts(tune), watts(own)));
    }
    out
}

/// The same for the memory clock: what its memory gained, and what the full
/// load gained or lost by it. Pure.
fn gained_memory_words(found: &Comparison) -> String {
    const THAN: &str = "than at the GPU's own settings";
    let Some(memory) = found.memory.in_words() else {
        return "no difference to the GPU's own settings was measured in its memory".to_owned();
    };
    let full = found.full.in_words().map(|full| format!("; at full load it is {full}"));
    format!("its memory is {memory} {THAN}{}", full.unwrap_or_default())
}

fn ended_line(result: &SearchResult) -> String {
    let outcome = match result.outcome {
        SearchOutcome::Found => "found",
        SearchOutcome::Nothing => "nothing found",
        SearchOutcome::OwnErrors => "ENDED",
        SearchOutcome::Stopped => "stopped",
        SearchOutcome::Ended => "ended",
    };
    let mut line = format!("search: {outcome} on GPU {}: {}", result.gpu, result.detail);
    for failure in &result.failures {
        line.push_str(&format!(
            "; {} failed after {} s ({})",
            offset_words(failure.offset_khz),
            failure.after_s,
            failure.detail
        ));
    }
    if let Some(before) = &result.failed_before {
        line.push_str(&format!("; CAREFUL: {} had failed a test before", offset_words(before.offset_khz)));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_counts_when_it_asked_no_more_with_the_same_beside_it() {
        use gt_core::vf::{VfSetting, VfShapeSetting};
        let shaped = |offset_khz, limit_uv| TuningValues {
            vf_curve: Some(VfSetting::of_shape(VfShapeSetting { offset_khz, limit_uv })),
            ..TuningValues::default()
        };
        let raised = |offset_khz| tuned(Tune::raised(offset_khz));
        let found = raised(150_000);
        let asks_no_more = |failed: &_, found: &_| asks_no_more(SearchGoal::Faster, failed, found);
        assert_eq!(asks_no_more(&raised(30_000), &found), Some(30_000));
        assert_eq!(asks_no_more(&raised(150_000), &found), Some(150_000));
        assert_eq!(asks_no_more(&shaped(90_000, Some(900_000)), &found), Some(90_000));
        assert_eq!(asks_no_more(&raised(165_000), &found), None);
        // Neither the GPU's own curve nor one that is lowered.
        assert_eq!(asks_no_more(&shaped(0, Some(900_000)), &found), None);
        assert_eq!(asks_no_more(&raised(-30_000), &found), None);
        // The memory may have been what failed.
        let memory = TuningValues { memory_clock_offset_khz: Some(500_000), ..raised(30_000) };
        assert_eq!(asks_no_more(&memory, &found), None);
        assert_eq!(asks_no_more(&memory, &TuningValues { vf_curve: found.vf_curve, ..memory }), Some(30_000));
        // Another limit beside it is no excuse, on either side.
        let held = TuningValues { power_limit_mw: Some(120_000), gpu_temp_limit_mc: Some(75_000), ..raised(30_000) };
        assert_eq!((asks_no_more(&held, &found), asks_no_more(&raised(30_000), &held)), (Some(30_000), Some(30_000)));
        // The fans fail nothing.
        let fans = TuningValues { fans: Some(gt_core::FanSetting::Automatic), ..raised(30_000) };
        assert_eq!(asks_no_more(&fans, &found), Some(30_000));
        assert_eq!(asks_no_more(&TuningValues::default(), &found), None);
    }

    #[test]
    fn a_failure_of_the_memory_counts_when_the_core_asked_no_more_either() {
        use gt_core::vf::{VfSetting, VfShapeSetting};
        let with = |core: Option<i32>, memory| TuningValues {
            vf_curve: core.map(|offset_khz| VfSetting::of_shape(VfShapeSetting { offset_khz, limit_uv: None })),
            ..tuned(Tune::memory(memory))
        };
        let asks_no_more = |failed: &_, found: &_| asks_no_more(SearchGoal::Memory, failed, found);
        let found = with(Some(90_000), 1_000_000);
        for core in [None, Some(-30_000), Some(60_000), Some(90_000)] {
            assert_eq!(asks_no_more(&with(core, 800_000), &found), Some(800_000), "{core:?}");
        }
        assert_eq!(asks_no_more(&with(None, 1_200_000), &found), None);
        // The core may have been what failed.
        assert_eq!(asks_no_more(&with(Some(120_000), 800_000), &found), None);
        assert_eq!(asks_no_more(&with(Some(30_000), 800_000), &with(None, 1_000_000)), None);
        assert_eq!(asks_no_more(&tuned(Tune::raised(30_000)), &found), None);
        // For the other clock's search it is the other way round.
        let failed = with(Some(30_000), 800_000);
        assert_eq!(super::asks_no_more(SearchGoal::Faster, &failed, &found), None);
    }

    #[test]
    fn what_the_memory_gained_is_said_with_what_the_full_load_lost() {
        use gt_core::validation::Difference;
        let one = |hundredths, clear| Difference { hundredths, clear };
        let found = Comparison {
            full: one(-61, true),
            narrow: one(0, false),
            memory: one(612, true),
            power_own_mw: None,
            power_tune_mw: None,
            core_temp_own_mc: None,
            core_temp_tune_mc: None,
            warm_up_s: 90,
            settled: true,
            heat_limited: false,
        };
        assert_eq!(
            gained_memory_words(&found),
            "its memory is 6.1 % faster than at the GPU's own settings; at full load it is 0.6 % slower"
        );
        let same = Comparison { full: one(-10, false), ..found.clone() };
        assert!(gained_memory_words(&same).ends_with("6.1 % faster than at the GPU's own settings"));
        let none = Comparison { memory: one(4, false), ..found };
        assert!(gained_memory_words(&none).starts_with("no difference"));
        assert_eq!(
            memory_line(Tune::memory(400_000), 533_900_000_000),
            "search: the memory ran at 533.9 GB/s with +400 MHz"
        );
    }

    #[test]
    fn what_was_gained_is_said_where_it_was_measured() {
        use gt_core::validation::Difference;
        let one = |hundredths, clear| Difference { hundredths, clear };
        let found = Comparison {
            full: one(200, true),
            narrow: one(655, true),
            memory: one(2, false),
            power_own_mw: Some(135_370),
            power_tune_mw: Some(128_313),
            core_temp_own_mc: None,
            core_temp_tune_mc: None,
            warm_up_s: 90,
            settled: true,
            heat_limited: true,
        };
        assert_eq!(gained_words(&found), "at full load it is 2.0 % faster than the GPU's own settings");
        let held_back = Comparison { full: one(232, false), ..found.clone() };
        assert_eq!(
            gained_words(&held_back),
            "its highest clock is 6.6 % faster than the GPU's own settings; at full load no \
             difference was measured, with 128 W instead of 135 W"
        );
        // Two watts are no news.
        let same_power = Comparison { power_tune_mw: Some(133_000), ..held_back.clone() };
        assert!(gained_words(&same_power).ends_with("no difference was measured"));
        let nothing = Comparison { narrow: one(10, false), power_own_mw: None, ..held_back };
        assert_eq!(
            gained_words(&nothing),
            "at full load no difference to the GPU's own settings was measured"
        );
    }

    #[test]
    fn a_comparison_is_logged_with_its_numbers() {
        use gt_core::validation::Difference;
        let one = |hundredths| Difference { hundredths, clear: false };
        let found = Comparison {
            full: one(-261),
            narrow: one(5),
            memory: one(0),
            power_own_mw: Some(134_200),
            power_tune_mw: Some(112_800),
            core_temp_own_mc: Some(88_000),
            core_temp_tune_mc: Some(86_000),
            warm_up_s: 60,
            settled: true,
            heat_limited: true,
        };
        let limits = Tune { limit_uv: Some(860_000), power_limit_mw: Some(113_000), ..Tune::default() };
        let tune = Tune { offset_khz: 210_000, ..limits };
        assert_eq!(
            compared_line(tune, &found),
            "search: +210 MHz with a voltage limit of 860 mV and a power limit of 113 W compared with \
             the GPU's own settings: -2.61 % at full load, +0.05 % at its highest clock, +0.00 % in its \
             memory; 113 W instead of 134 W; held back by heat"
        );
        let unread = Comparison { power_own_mw: None, heat_limited: false, ..found };
        assert!(compared_line(tune, &unread).ends_with("+0.00 % in its memory"));
    }

    #[test]
    fn what_was_saved_is_said_with_the_speed() {
        use gt_core::validation::Difference;
        let one = |hundredths, clear| Difference { hundredths, clear };
        let found = Comparison {
            full: one(20, false),
            narrow: one(10, false),
            memory: one(2, false),
            power_own_mw: Some(150_370),
            power_tune_mw: Some(128_313),
            core_temp_own_mc: None,
            core_temp_tune_mc: None,
            warm_up_s: 90,
            settled: true,
            heat_limited: false,
        };
        assert_eq!(
            saved_words(&found),
            "at full load it draws 128 W instead of 150 W and is as fast as at the GPU's own settings"
        );
        let slower = Comparison { full: one(-41, true), ..found };
        assert_eq!(
            saved_words(&slower),
            "at full load it draws 128 W instead of 150 W and is 0.4 % slower than at the GPU's own settings"
        );
        let limits = Tune { limit_uv: Some(905_000), power_limit_mw: Some(128_000), ..Tune::default() };
        let tune = Tune { offset_khz: 120_000, ..limits };
        assert_eq!(tune_words(tune), "+120 MHz with a voltage limit of 905 mV and a power limit of 128 W");
        assert_eq!(tune_words(Tune { limit_uv: None, ..tune }), "+120 MHz with a power limit of 128 W");
        assert_eq!(tune_words(Tune::raised(120_000)), "+120 MHz");
    }

    #[test]
    fn the_name_gets_the_first_number_that_is_free() {
        let name = |taken: &[&str]| {
            let taken: Vec<String> = taken.iter().map(|&name| name.to_owned()).collect();
            free_name(profile_name(SearchGoal::Faster), &taken)
        };
        assert_eq!(name(&["quiet"]), "Auto-tuned");
        assert_eq!(name(&["auto-tuned"]), "Auto-tuned 2");
        assert_eq!(name(&["auto-tuned", "auto-tuned 2", "auto-tuned 4"]), "Auto-tuned 3");
        let quiet = profile_name(SearchGoal::Quieter);
        assert_eq!(free_name(quiet, &["auto-tuned".to_owned()]), "Auto-tuned quiet");
        assert_eq!(free_name(quiet, &["auto-tuned quiet".to_owned()]), "Auto-tuned quiet 2");
        assert_eq!(profile_name(SearchGoal::Memory), "Auto-tuned memory");
    }
}
