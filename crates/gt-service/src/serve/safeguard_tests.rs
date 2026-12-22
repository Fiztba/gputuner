//! A limit above the factory maximum through whole runs of the service
//! (slice 6, part (b)): a raised profile, applied and kept by an elevated
//! administrator and marked by one, is applied by the service at its next
//! start; the GPU then reports a hardware power brake, and the safeguard
//! sets it aside: put back, the profile `suspect` and unmarked, and nothing
//! applied at the start after that. The engines have one GPU on the engine
//! crate's fake backend: its controls and its limiter reasons live in
//! memory, the ceiling in force is an override journal made up in memory
//! and saved to the test's own temporary folder, and the run of Windows is a
//! value the test chooses. Every pipe is a private test pipe. No hardware is
//! touched, and no registry value is created, changed or deleted anywhere.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::Ordering;

use gt_core::{GpuId, IncidentKind, LimiterReason, ProfileDraft, ProfileState, TuningStatus};
use gt_core::{TuningSource, TuningValues};
use gt_engine::profiles::store::{load_profiles, load_stored};
use gt_engine::testing::{FakeControls, FakeLimiter};
use gt_engine::ApplyLevel::Override;
use gt_ipc::methods as m;
use serde_json::json;

use super::tests::{fast, Run};
use super::*;
use crate::pipe_server::wire_tests::Client;
use crate::testing::{
    in_session, raised_engine_sampled, temp_dir, test_trust, unique_gpu, wait_for, MONDAY,
    TUESDAY,
};

/// The run of Windows after [`TUESDAY`].
const WEDNESDAY: u64 = 134_074_080_000_000_789;

const CLEAN_STOP: Outcome = Outcome { requested: true, failure: None, abandon: false };

/// A data folder and the GPU's fakes, shared by every run of the service.
struct Machine {
    dir: PathBuf,
    gpu: String,
    controls: FakeControls,
    limiter: FakeLimiter,
}

impl Machine {
    fn new(tag: &str) -> Self {
        let (dir, gpu) = (temp_dir(tag), unique_gpu(tag));
        let controls = FakeControls::laptop();
        controls.power_limit().set_range(Some(5_000), Some(150_000), Some(200_000));
        controls.power_limit().set_current(175_000);
        Self { dir, gpu, controls, limiter: FakeLimiter::default() }
    }

    /// An engine over this machine in the run of Windows `session`.
    fn engine(&self, session: u64) -> Engine {
        let engine = raised_engine_sampled(
            &self.dir,
            &self.gpu,
            &self.controls,
            (175_000, 200_000),
            None,
            Some(&self.limiter),
        );
        in_session(engine, Some(session))
    }

    fn id(&self) -> GpuId {
        GpuId::new(&self.gpu)
    }

    /// Starts the service over this machine in the run of Windows `session`
    /// and waits until it owns its pipe.
    fn start(&self, tag: &str, session: u64) -> Run {
        let (dir, gpu) = (self.dir.clone(), self.gpu.clone());
        let (controls, limiter) = (self.controls.clone(), self.limiter.clone());
        let start = move || {
            let machine = Machine { dir: dir.clone(), gpu: gpu.clone(), controls: controls.clone(), limiter: limiter.clone() };
            Ok(machine.engine(session))
        };
        let run = Run::start(tag, Limits::default(), fast(), start);
        wait_for("the service to own its pipe", || run.ready.load(Ordering::SeqCst));
        run
    }

    fn power(&self) -> Option<i64> {
        self.controls.power_limit().current()
    }

    fn lines(&self, part: &str) -> Vec<String> {
        log::capture::containing(&self.gpu).into_iter().filter(|l| l.contains(part)).collect()
    }

    fn line(&self, part: &str) -> String {
        wait_for("the log line", || !self.lines(part).is_empty());
        self.lines(part).remove(0)
    }
}

/// A client of `run`, connected once discovery has finished, and so once
/// the start-up apply has been made: no client is served before it.
fn client_of(run: &Run) -> Client {
    let mut client = run.connect();
    wait_for("discovery to finish", || client.call(m::GetSystem::NAME, json!({})).is_ok());
    client
}

#[test]
fn a_raised_profile_comes_back_at_every_start_until_a_brake_sets_it_aside() {
    let machine = Machine::new("safeguard-run");
    let id = machine.id();
    // An elevated administrator applies, keeps and marks `Raised`, then
    // puts its values back; the run of Windows MONDAY is over.
    let raised = {
        let engine = machine.engine(MONDAY);
        let draft = ProfileDraft {
            id: None,
            name: "Raised".into(),
            gpu: Some(id.clone()),
            values: TuningValues { power_limit_mw: Some(190_000), ..TuningValues::default() },
            automatic: gt_core::Automatic::NONE,
        };
        let raised = engine.put_profile_as(&draft, Override).unwrap();
        engine.apply_profile(&id, &raised.id, Override).unwrap();
        engine.keep(&id).unwrap();
        engine.pass_stability_test(&id);
        let marked = ProfileDraft { id: Some(raised.id.clone()), automatic: gt_core::Automatic::BOTH, ..draft };
        let raised = engine.put_profile_as(&marked, Override).unwrap();
        engine.revert(&id).unwrap();
        assert!(engine.shutdown_within(Duration::from_secs(5)));
        raised
    };
    assert_eq!(load_stored(&machine.dir, &test_trust()).unwrap().override_marks, [raised.id.clone()]);
    assert_eq!(machine.power(), Some(175_000));

    // TUESDAY: the service applies it at start, by itself.
    let run = machine.start("safeguard-run-1", TUESDAY);
    let mut client = client_of(&run);
    let state = client.ok::<m::GetTuningState>(json!({ "gpu": machine.gpu })).state;
    assert_eq!((state.status, state.source), (TuningStatus::Applied, Some(TuningSource::StartUp)));
    assert_eq!(machine.power(), Some(190_000));
    let applied = machine.line("start-up apply for");
    assert!(applied.contains("was applied: the power limit of 190.0 W; before: 175.0 W; above the factory maximum, with the `override` level its mark was made with"), "{applied}");
    // The GPU reports a hardware power brake: the service hands the
    // samples to the engine, and five in a row set the limit aside.
    machine.limiter.set(Some(&[LimiterReason::Power, LimiterReason::PowerBrake]));
    wait_for("the set aside", || !machine.lines("safeguard for").is_empty());
    assert_eq!(machine.power(), Some(175_000), "put back");
    let aside = machine.line("safeguard for");
    assert!(aside.contains("in 5 samples in a row; what was applied was put back at once, to 175.0 W"), "{aside}");
    let state = client.ok::<m::GetTuningState>(json!({ "gpu": machine.gpu })).state;
    assert_eq!(state.status, TuningStatus::None);
    assert_eq!(state.last_incident.map(|incident| incident.kind), Some(IncidentKind::SetAside));
    let listed = client.ok::<m::ListProfiles>(json!({})).profiles.remove(0);
    assert_eq!((listed.state, listed.automatic.any()), (ProfileState::Suspect, false));
    drop(client);
    run.stop.request();
    assert_eq!(run.outcome(), CLEAN_STOP);
    machine.limiter.set(None);

    // WEDNESDAY: nothing is applied at start.
    let writes = machine.controls.writes().len();
    let run = machine.start("safeguard-run-2", WEDNESDAY);
    let mut client = client_of(&run);
    let state = client.ok::<m::GetTuningState>(json!({ "gpu": machine.gpu })).state;
    assert_eq!(state.status, TuningStatus::None);
    assert_eq!(machine.controls.writes().len(), writes, "nothing was written");
    assert_eq!(machine.power(), Some(175_000));
    let stored = load_profiles(&machine.dir, &test_trust()).unwrap().remove(0);
    assert_eq!((stored.state, stored.automatic.any()), (ProfileState::Suspect, false));
    drop(client);
    run.stop.request();
    assert_eq!(run.outcome(), CLEAN_STOP);
    let _ = fs::remove_dir_all(&machine.dir);
}

#[test]
fn a_raised_start_up_apply_is_put_back_at_a_windows_shutdown_and_comes_back_at_the_next_start() {
    let machine = Machine::new("safeguard-shutdown");
    let id = machine.id();
    {
        let engine = machine.engine(MONDAY);
        let draft = ProfileDraft {
            id: None,
            name: "Raised".into(),
            gpu: Some(id.clone()),
            values: TuningValues { power_limit_mw: Some(185_000), ..TuningValues::default() },
            automatic: gt_core::Automatic::NONE,
        };
        let raised = engine.put_profile_as(&draft, Override).unwrap();
        engine.apply_profile(&id, &raised.id, Override).unwrap();
        engine.keep(&id).unwrap();
        engine.pass_stability_test(&id);
        let marked = ProfileDraft { id: Some(raised.id.clone()), automatic: gt_core::Automatic::BOTH, ..draft };
        engine.put_profile_as(&marked, Override).unwrap();
        engine.revert(&id).unwrap();
        assert!(engine.shutdown_within(Duration::from_secs(5)));
    }
    let run = machine.start("safeguard-shutdown-1", TUESDAY);
    drop(client_of(&run));
    assert_eq!(machine.power(), Some(185_000));
    // An orderly shutdown of Windows puts the raised limit back, so that the
    // next start does not take it for one a crash left behind.
    run.stop.request_shutdown();
    assert!(run.outcome().requested);
    assert_eq!(machine.power(), Some(175_000));
    assert_eq!(machine.lines("holds a limit above the factory maximum, so it is put back all the same").len(), 1);
    // The next start applies it again, and sets nothing aside.
    let run = machine.start("safeguard-shutdown-2", WEDNESDAY);
    drop(client_of(&run));
    assert_eq!(machine.power(), Some(185_000));
    assert!(machine.lines("safeguard for").is_empty());
    run.stop.request();
    assert_eq!(run.outcome(), CLEAN_STOP);
    assert_eq!(machine.power(), Some(175_000));
    let _ = fs::remove_dir_all(&machine.dir);
}
