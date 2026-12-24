//! A closed engine (`close`): the flag, which backends closed and which did
//! not in time, the sampler that takes no sample, every tick that returns
//! at once (the watch of applied values, the hold, the override's tick, the
//! safeguard's samples) with the hold's failure count untouched and no
//! value taken for dropped, every writing call refused with its sentence,
//! a shutdown that writes nothing and leaves the journal entry, and the next
//! engine that settles what the closed one left. On the fake backend: no
//! hardware is touched, and no registry value is created, changed or
//! deleted anywhere.

use std::thread;
use std::time::{Duration, Instant};

use gt_core::{
    BackendHealth, GpuError, IncidentKind, LimiterReason, LimiterReasons, OverrideRequest,
    OverrideStatus, ProfileState, TuningStatus,
};

use super::tests::{gpu, test_trust};
use super::tests_ceiling::id;
use super::tests_ceiling_path::{has, Machine};
use super::tests_override::WHO;
use super::tests_override_after::THURSDAY;
use super::tests_raised_start::{kept_and_marked, power_limit};
use super::tests_store::start;
use super::*;
use crate::baseline_store::BaselineStore;
use crate::ceiling::OverrideError;
use crate::profiles::Settle;
use crate::testing::{Fake, FakeClose};
use crate::tuning::{TuningError, BRAKE_SAMPLES};
use crate::ApplyLevel::{Override, Tune};

const LIMIT: Duration = Duration::from_secs(3);

fn braking() -> LimiterReasons {
    LimiterReasons::new([LimiterReason::Power, LimiterReason::PowerBrake], 0)
}

fn restarting<T: std::fmt::Debug>(result: Result<T, TuningError>) {
    match result {
        Err(error @ TuningError::AdapterRestarting) => {
            assert_eq!(error.to_string(), ADAPTER_RESTARTING);
        }
        other => panic!("not refused as restarting: {other:?}"),
    }
}

fn override_restarting<T: std::fmt::Debug>(result: Result<T, OverrideError>) {
    match result {
        Err(error @ OverrideError::AdapterRestarting) => {
            assert_eq!(error.to_string(), ADAPTER_RESTARTING);
        }
        other => panic!("not refused as restarting: {other:?}"),
    }
}

#[test]
fn the_engine_is_closed_whatever_the_backends_answer_and_closing_again_is_harmless() {
    let (closing, refusing) = (FakeClose::closing(), FakeClose::refusing());
    let gpus = vec![
        gpu("g0", Fake { name: "fake", close: Some(closing.clone()), ..Fake::default() }),
        gpu("g1", Fake { name: "slow", close: Some(refusing.clone()), ..Fake::default() }),
    ];
    let engine = start(gpus, BaselineStore::Memory, JournalFinding::default());
    assert!(!engine.is_closed());
    assert_eq!(engine.degraded(), None);
    let closer = engine.closer();
    assert!(closer.closes(&engine) && !closer.is_closed());

    // One backend's call in flight does not end in time: the engine is
    // closed all the same, and the answer says which closed and which not.
    let report = engine.close_hardware(LIMIT);
    assert!(engine.is_closed() && closer.is_closed());
    assert_eq!(report.closed, [(GpuId::new("g0"), "fake".to_owned())]);
    assert_eq!(report.not_in_time, [(GpuId::new("g1"), "slow".to_owned())]);
    assert!(!report.complete() && !report.already);
    let summary = report.summary();
    assert!(summary.starts_with("closed: g0 (fake); did not close in time (a call in flight did not end): g1 (slow); it took "), "{summary}");
    // Each backend got at most what was left of the limit.
    assert_eq!(closing.calls().len(), 1);
    assert!(closing.calls()[0] <= LIMIT && refusing.calls()[0] <= closing.calls()[0]);

    // Again: the backend that closed is not asked again; the one that did
    // not is, and now it closes.
    refusing.refuse(false);
    let report = engine.close_hardware(LIMIT);
    assert_eq!((closing.calls().len(), refusing.calls().len()), (1, 2));
    assert!(report.complete() && !report.already && report.closed.len() == 2);
    // And once more: nothing is asked of anybody.
    let report = engine.close_hardware(LIMIT);
    assert_eq!((closing.calls().len(), refusing.calls().len()), (1, 2));
    assert!(report.already, "{report:?}");
    assert!(report.summary().starts_with("the engine was closed already"), "{}", report.summary());

    // Worse than any engine that is not closed: discovery is to be repeated.
    let why = engine.degraded().expect("degraded once closed");
    assert!(why.contains("closed its hardware"), "{why}");
    assert!(engine.shutdown_within(Duration::from_secs(5)));
}

/// A backend that answers as [`Fake`] does, counts every read of the
/// hardware a client's fresh read could reach, and whose close takes
/// `close_takes` before it answers that it closed. Nothing touches
/// hardware.
struct Counting {
    reads: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    close_takes: Duration,
    closes: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl Counting {
    fn read(&self) -> Fake {
        self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Fake { name: "counting", ..Fake::default() }
    }
}

impl GpuBackend for Counting {
    fn describe(&self) -> gt_core::BackendDescription {
        self.read().describe()
    }
    fn capabilities(&self, gpu: &GpuId) -> gt_core::Partial<gt_core::CapabilitySet> {
        self.read().capabilities(gpu)
    }
    fn sample(&self, gpu: &GpuId, at: u64) -> gt_core::Partial<TelemetrySample> {
        Fake::default().sample(gpu, at)
    }
    fn read_limits(&self, gpu: &GpuId) -> gt_core::Partial<gt_core::GpuLimits> {
        self.read().read_limits(gpu)
    }
    fn read_curve(&self, gpu: &GpuId) -> gt_core::Partial<Option<gt_core::VfCurve>> {
        self.read().read_curve(gpu)
    }
    fn read_power(&self, gpu: &GpuId) -> gt_core::Partial<gt_core::PowerReading> {
        self.read().read_power(gpu)
    }
    fn detect_modifications(&self, gpu: &GpuId) -> gt_core::Partial<Vec<ExternalModification>> {
        self.read().detect_modifications(gpu)
    }
    fn read_override_values(&self, gpu: &GpuId) -> Result<Vec<gt_core::OverrideValue>, GpuError> {
        self.read().read_override_values(gpu)
    }
    fn close_within(&self, _: Duration) -> bool {
        self.closes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        thread::sleep(self.close_takes);
        true
    }
}

/// An engine over one [`Counting`] backend `g0`: the engine, its count of
/// reads and its count of closes.
fn counting_engine(
    close_takes: Duration,
) -> (Engine, std::sync::Arc<std::sync::atomic::AtomicUsize>, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let closes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let backend = Counting { reads: reads.clone(), close_takes, closes: closes.clone() };
    let mut found = gpu("g0", Fake::default());
    found.backend = Guarded::new(Box::new(backend));
    let engine = start(vec![found], BaselineStore::Memory, JournalFinding::default());
    (engine, reads, closes)
}

/// Brief P47-C, finding 2: a close that left a backend open is not the
/// end. The engine says so, and closing again asks that backend.
#[test]
fn the_engine_says_whether_every_backend_closed_not_only_whether_a_close_was_asked() {
    let refusing = FakeClose::refusing();
    let gpus = vec![gpu("g0", Fake { name: "slow", close: Some(refusing.clone()), ..Fake::default() })];
    let engine = start(gpus, BaselineStore::Memory, JournalFinding::default());
    let closer = engine.closer();
    assert!(!engine.every_backend_closed() && !closer.every_backend_closed());
    let report = engine.close_hardware(LIMIT);
    assert!(!report.complete());
    // Asked to close, but not closed: there is something left to do.
    assert!(engine.is_closed() && !engine.every_backend_closed());
    assert!(!closer.every_backend_closed());
    refusing.refuse(false);
    assert!(closer.close_within(LIMIT).complete());
    assert!(engine.every_backend_closed() && closer.every_backend_closed());
    assert_eq!(refusing.calls().len(), 2);
    assert!(engine.shutdown_within(Duration::from_secs(5)));
}

/// Brief P47-C, finding 2: the fresh reads for clients ask no backend on a
/// closed engine, and say that the adapter is restarting.
#[test]
fn the_fresh_reads_for_clients_ask_no_backend_on_a_closed_engine() {
    let (engine, reads, _) = counting_engine(Duration::ZERO);
    let g0 = GpuId::new("g0");
    // Open: both reach the backend.
    let before = reads.load(std::sync::atomic::Ordering::SeqCst);
    assert!(engine.power(&g0).unwrap().errors.is_empty());
    let report = engine.report("test");
    assert_eq!(report.gpus[0].backend.as_deref(), Some("counting"));
    assert!(!report.gpus[0].controls.is_empty());
    assert!(reads.load(std::sync::atomic::Ordering::SeqCst) > before);

    engine.close_hardware(LIMIT);
    let before = reads.load(std::sync::atomic::Ordering::SeqCst);
    let power = engine.power(&g0).expect("a GPU the engine knows");
    assert_eq!(power.value, gt_core::PowerReading::default());
    assert_eq!(power.errors.len(), 1);
    assert_eq!(power.errors[0].error.to_string(), close::ADAPTER_RESTARTING_READ);
    assert!(engine.power(&GpuId::new("nope")).is_none(), "an unknown GPU is still unknown");

    let report = engine.report("test");
    assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), before, "a backend was asked");
    let gpu = &report.gpus[0];
    assert_eq!(gpu.identity.id, g0);
    assert_eq!(gpu.backend.as_deref(), Some("counting"), "the name read at start");
    let said = gpu.errors.iter().map(|e| e.error.to_string()).collect::<Vec<_>>();
    assert!(said.iter().any(|e| e == close::ADAPTER_RESTARTING_READ), "{said:?}");
    assert_eq!(report.backends.len(), 1);
    assert_eq!(report.backends[0].name, "counting");
    assert!(!report.backends[0].is_available());
    assert!(gpu.controls.is_empty(), "a control cannot be read without the backend");
    assert!(engine.shutdown_within(Duration::from_secs(5)));
}

/// Brief P47-C, finding 7: a second close while the first one is under
/// way waits for it within its own limit only; it then answers "not in
/// time" without asking the backend, and the engine does not count as
/// closed until the first one has closed it.
#[test]
fn a_second_close_waits_for_the_first_only_within_its_own_limit() {
    let (engine, _, closes) = counting_engine(Duration::from_millis(800));
    let first_closer = engine.closer();
    let first = thread::spawn(move || first_closer.close_within(LIMIT));
    let begun = Instant::now();
    while closes.load(std::sync::atomic::Ordering::SeqCst) == 0 {
        assert!(begun.elapsed() < Duration::from_secs(5), "the first close never began");
        thread::sleep(Duration::from_millis(2));
    }
    let asked = Instant::now();
    let second = engine.close_hardware(Duration::from_millis(150));
    let took = asked.elapsed();
    assert!(took < Duration::from_millis(500), "the second close took {took:?}");
    assert!(second.behind_another && !second.complete() && !second.already, "{second:?}");
    assert_eq!(second.not_in_time, [(GpuId::new("g0"), "counting".to_owned())]);
    let summary = second.summary();
    assert!(summary.contains("another close of this engine was under way"), "{summary}");
    assert!(!engine.every_backend_closed());
    // The first one closes what it began with.
    assert!(first.join().unwrap().complete());
    assert!(engine.every_backend_closed());
    assert_eq!(closes.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(engine.shutdown_within(Duration::from_secs(5)));
}

#[test]
fn a_backend_that_panics_while_it_closes_did_not_close() {
    struct Panicking;
    impl GpuBackend for Panicking {
        fn describe(&self) -> gt_core::BackendDescription {
            Fake::default().describe()
        }
        fn capabilities(&self, gpu: &GpuId) -> gt_core::Partial<gt_core::CapabilitySet> {
            Fake::default().capabilities(gpu)
        }
        fn sample(&self, gpu: &GpuId, at: u64) -> gt_core::Partial<TelemetrySample> {
            Fake::default().sample(gpu, at)
        }
        fn read_limits(&self, gpu: &GpuId) -> gt_core::Partial<gt_core::GpuLimits> {
            Fake::default().read_limits(gpu)
        }
        fn read_curve(&self, gpu: &GpuId) -> gt_core::Partial<Option<gt_core::VfCurve>> {
            Fake::default().read_curve(gpu)
        }
        fn read_power(&self, gpu: &GpuId) -> gt_core::Partial<gt_core::PowerReading> {
            Fake::default().read_power(gpu)
        }
        fn detect_modifications(
            &self,
            gpu: &GpuId,
        ) -> gt_core::Partial<Vec<ExternalModification>> {
            Fake::default().detect_modifications(gpu)
        }
        fn close_within(&self, _: Duration) -> bool {
            panic!("close exploded (a test)")
        }
    }
    let guarded = Guarded::new(Box::new(Panicking));
    assert!(!guarded.close_within(LIMIT), "a panic is no proof of a closed backend");
    // Without one of its own, a backend has nothing to close.
    assert!(Guarded::new(Box::new(Fake::default())).close_within(LIMIT));
}

#[test]
fn a_closed_engine_takes_no_sample_and_its_sampler_is_not_taken_for_stuck() {
    let gpus = vec![gpu("g0", Fake { name: "fake", ..Fake::default() })];
    let engine = start(gpus, BaselineStore::Memory, JournalFinding::default());
    let g0 = GpuId::new("g0");
    let begun = Instant::now();
    while engine.latest(&g0).is_none() {
        assert!(begun.elapsed() < Duration::from_secs(5), "no sample was ever taken");
        thread::sleep(Duration::from_millis(5));
    }
    engine.close_hardware(LIMIT);
    // A pass that was in flight ends as it began.
    thread::sleep(Duration::from_millis(30));
    let (gpu_samples, system_samples) =
        (engine.history(&g0, None, usize::MAX).len(), engine.system_history(None, usize::MAX).samples.len());
    let events = engine.subscribe();
    thread::sleep(Duration::from_millis(150));
    assert_eq!(engine.history(&g0, None, usize::MAX).len(), gpu_samples, "a GPU sample was taken");
    assert_eq!(engine.system_history(None, usize::MAX).samples.len(), system_samples);
    assert!(events.try_recv().is_err(), "a sample was published");
    // Its passes complete with nothing to do: the watchdog sees no stall.
    let age = engine.last_pass_age().expect("still running");
    assert!(age < Duration::from_millis(100), "{age:?}");
    assert!(engine.shutdown_within(Duration::from_secs(5)));
}

#[test]
fn every_call_that_writes_is_refused_on_a_closed_engine_with_the_sentence() {
    let mut machine = Machine::new("close-refused");
    machine.ceiling_on_trial();
    let raised = kept_and_marked(&machine);
    let engine = machine.engine();
    engine.apply(&id(), &power_limit(160_000), Tune).unwrap();
    let (limit_writes, key_writes) = (machine.limit.writes(), machine.ceiling.writes());
    let key = machine.ceiling.key_now();
    let report = engine.close_hardware(LIMIT);
    assert!(report.complete());
    assert_eq!(machine.close.calls().len(), 1);

    restarting(engine.apply(&id(), &power_limit(170_000), Tune));
    restarting(engine.apply_profile(&id(), &raised.id, Override));
    restarting(engine.revert(&id()));
    override_restarting(engine.apply_override(&id(), &OverrideRequest::proof(), WHO));
    override_restarting(engine.remove_override(&id(), WHO));
    let (removed, lines) = engine.remove_override_logged(&id(), WHO);
    override_restarting(removed);
    assert!(lines.is_empty());
    override_restarting(engine.keep_override(&id(), WHO));
    override_restarting(engine.remove_foreign_override(&id()));
    // A GPU the engine does not know is still a mistake in the request.
    let other = GpuId::new("nope");
    assert!(matches!(engine.apply(&other, &power_limit(1), Tune), Err(TuningError::UnknownGpu(_))));
    // What the service runs on an engine taken into use does nothing.
    assert!(engine.recover_tuning_at_start().is_empty());
    assert!(engine.override_at_start(true).is_empty());
    assert!(engine.start_up_apply().is_empty());
    assert!(engine.settle_start_up_apply(Settle::Survived).is_empty());

    assert_eq!(machine.limit.writes(), limit_writes, "nothing was written to the power limit");
    assert_eq!(machine.ceiling.writes(), key_writes, "nothing was written to the key");
    assert_eq!(machine.ceiling.key_now(), key, "nothing was deleted from the key");
    assert_eq!(engine.tuning_state(&id()).status, TuningStatus::Applied);
    // Reads answer what the closed backend answers.
    assert!(engine.controls(&id()).is_ok());
    assert!(engine.override_state(&id()).is_ok());
}

#[test]
fn a_hold_that_cannot_be_written_while_closed_counts_no_failure() {
    let mut machine = Machine::new("close-hold");
    machine.ceiling_on_trial();
    let refused = GpuError::other("the driver refused the limit");
    // One failure before the adapter goes.
    machine.limit.drop_own_limit();
    machine.limit.fail_next_writes(1, refused.clone());
    assert!(machine.hold()[0].ends_with("(failure 1 of 3 in a row)"));
    // Closed: the hold returns at once however often it is asked, writes
    // nothing and removes nothing.
    machine.engine().close_hardware(LIMIT);
    machine.limit.fail_next_writes(10, refused.clone());
    let writes = machine.limit.writes();
    for _ in 0..5 {
        assert!(machine.hold().is_empty());
    }
    assert_eq!(machine.limit.writes(), writes);
    assert_eq!(machine.ceiling.key_now().len(), 1, "nothing was removed");
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
    // The next engine goes on counting from where the count was.
    machine.replace_beside(vec![machine.whole()]);
    machine.limit.fail_next_writes(1, refused);
    assert!(machine.hold()[0].ends_with("(failure 2 of 3 in a row)"), "the closed ticks were counted");
    assert!(has(&machine.hold(), "reads back so"));
}

#[test]
fn the_override_tick_does_nothing_while_closed_even_where_the_backend_answers_degraded() {
    let mut machine = Machine::new("close-tick");
    machine.ceiling_written();
    machine.boot(THURSDAY, 200_000);
    assert!(machine.journal().first_run_in_progress());
    // A closed backend answers as degraded, which an open engine takes for
    // a reason to delete the values before the check.
    let degraded = BackendHealth::Degraded("the graphics adapter is restarting".into());
    machine.replace_beside(vec![machine.gpu_with(degraded)]);
    machine.engine().close_hardware(LIMIT);
    for _ in 0..3 {
        assert!(machine.tick(120).is_empty());
    }
    assert_eq!(machine.ceiling.key_now().len(), 1, "nothing was deleted");
    assert!(machine.journal().first_run_in_progress() && machine.journal().check.is_none());
    // The engine of the next discovery makes the check: the closed one's
    // time did not count, so it is due after its own two minutes.
    machine.replace_beside(vec![machine.whole()]);
    assert!(machine.tick(60).is_empty());
    let lines = machine.tick(60);
    assert!(has(&lines, "The check after the driver loaded passed"), "{lines:?}");
    assert_eq!(machine.state().status, OverrideStatus::OnTrial);
}

#[test]
fn a_closed_engine_takes_nothing_for_dropped_and_the_next_engine_settles_it() {
    let mut machine = Machine::new("close-dropped");
    machine.ceiling_on_trial();
    machine.engine().apply(&id(), &power_limit(160_000), Tune).unwrap();
    machine.engine().close_hardware(LIMIT);
    // The driver goes and comes back: the applied limit is gone.
    machine.limit.drop_own_limit();
    for _ in 0..3 {
        assert_eq!(machine.engine().check_applied_logged(), (Vec::new(), Vec::new()));
    }
    assert_eq!(machine.engine().tuning_state(&id()).status, TuningStatus::Applied);
    // The next engine finds it gone: dropped, as the watch says.
    machine.replace_beside(vec![machine.whole()]);
    let dropped = machine.engine().check_applied();
    assert_eq!(dropped.len(), 1);
    let incident = dropped[0].last_incident.as_ref().expect("an incident");
    assert_eq!(incident.kind, IncidentKind::Dropped, "{incident:?}");
    assert_ne!(machine.engine().tuning_state(&id()).status, TuningStatus::Applied);
}

#[test]
fn a_raised_limit_is_neither_counted_nor_set_aside_while_closed_and_is_set_aside_after() {
    let mut machine = Machine::new("close-raised");
    machine.ceiling_on_trial();
    let raised = kept_and_marked(&machine);
    machine.engine().apply_profile(&id(), &raised.id, Override).unwrap();
    assert_eq!(machine.limit.current(), Some(190_000));
    machine.engine().close_hardware(LIMIT);
    let writes = machine.limit.writes();
    // Brakes while closed are not counted, and nothing is put back.
    for _ in 0..=BRAKE_SAMPLES {
        assert!(machine.engine().brake_sample(&id(), Some(&braking())).is_empty());
    }
    machine.limit.drop_own_limit();
    assert_eq!(machine.engine().check_applied_logged(), (Vec::new(), Vec::new()));
    assert_eq!(machine.limit.writes(), writes, "nothing was written while closed");
    assert!(machine.engine().holds_raised_limit(&id()));
    // The next engine: the raised limit is gone with the driver, and is set
    // aside, its profile suspect.
    machine.replace_beside(vec![machine.whole()]);
    let (states, lines) = machine.engine().check_applied_logged();
    assert_eq!(states.len(), 1, "{lines:?}");
    let incident = states[0].last_incident.as_ref().expect("an incident");
    assert_eq!(incident.kind, IncidentKind::SetAside, "{incident:?}");
    let profile = machine.profile(&raised.id);
    assert_eq!((profile.state, profile.automatic.any()), (ProfileState::Suspect, false));
}

#[test]
fn shutting_a_closed_engine_down_writes_nothing_and_leaves_the_journal_entry() {
    let mut machine = Machine::new("close-shutdown");
    machine.ceiling_on_trial();
    machine.engine().apply(&id(), &power_limit(160_000), Tune).unwrap();
    let writes = machine.limit.writes();
    machine.engine().close_hardware(LIMIT);
    // The service's stop puts back through the revert, which is refused.
    restarting(machine.engine().revert(&id()));
    assert!(machine.engine().settle_start_up_apply(Settle::Stopped).is_empty());
    assert!(machine.engine().shutdown_within(Duration::from_secs(5)));
    assert_eq!(machine.limit.writes(), writes, "nothing was put back");
    let journal = crate::tuning::store::load_journal(&machine.dir, &test_trust()).unwrap();
    assert!(journal.entry(&id()).is_some(), "the entry stays for the next engine's recovery");
    // A later start of the service settles it from what the hardware holds.
    machine.limit.drop_own_limit();
    machine.restart_with(THURSDAY, vec![machine.whole()]);
    let lines = machine.engine().recover_tuning_at_start();
    assert!(!lines.is_empty());
    let journal = crate::tuning::store::load_journal(&machine.dir, &test_trust()).unwrap();
    assert!(journal.entry(&id()).is_none(), "{lines:?}");
}
