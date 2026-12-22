//! Helpers for the tests of profiles and of start-up apply: data folders
//! that hold a profile, engines that are told which run of Windows this is,
//! and looks at the record of start-up applies. Everything lives in
//! temporary folders and on the engine crate's fake temperature limit.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use gt_core::{GpuId, Profile, ProfileDraft, ProfileState};
use gt_engine::discovery::{DiscoveredGpu, Guarded};
use gt_engine::profiles::store::{load_start_records, save_start_records};
use gt_engine::profiles::{StartPhase, StartRecord, StartRecords};
use gt_engine::testing::{identity, Fake as LimitFake, FakeLimit};
use gt_engine::Engine;

use super::{limit_mc, test_trust, tuning_engine};

/// Two runs of Windows, as the creation time of the System process names
/// them.
pub const MONDAY: u64 = 134_072_352_000_000_123;
/// The run of Windows after [`MONDAY`].
pub const TUESDAY: u64 = 134_073_216_000_000_456;

/// A draft for a new profile of the model of `gpu` that sets the GPU
/// temperature limit to `mc` and is not applied at start.
pub fn draft(name: &str, gpu: &str, mc: i32) -> ProfileDraft {
    ProfileDraft {
        id: None,
        name: name.to_owned(),
        gpu: Some(GpuId::new(gpu)),
        values: limit_mc(mc),
        automatic: gt_core::Automatic::NONE,
    }
}

/// The draft that changes nothing about `profile` but `apply_at_start`.
fn marked(profile: &Profile, apply_at_start: bool) -> ProfileDraft {
    ProfileDraft {
        id: Some(profile.id.clone()),
        name: profile.name.clone(),
        gpu: None,
        values: profile.values,
        automatic: apply_at_start.into(),
    }
}

/// Leaves in `dir` the profile `Quiet` (80 C) of the model of `gpu`, kept
/// and marked "apply at start", with nothing applied: what a user leaves
/// behind who applied it, kept it, ticked the box and put the values back.
/// The run that made it is over. The limit was written twice on the way
/// (80 C, and back).
pub fn kept_and_marked(dir: &Path, gpu: &str, limit: &FakeLimit) -> Profile {
    let engine = tuning_engine(dir, gpu, limit);
    let id = GpuId::new(gpu);
    let quiet = engine.put_profile(&draft("Quiet", gpu, 80_000)).unwrap();
    engine.apply_profile(&id, &quiet.id, gt_engine::ApplyLevel::Tune).unwrap();
    engine.keep(&id).unwrap();
    let quiet = engine.put_profile(&marked(&quiet, true)).unwrap();
    engine.revert(&id).unwrap();
    assert_eq!((quiet.state, quiet.automatic.any()), (ProfileState::Kept, true));
    assert!(engine.shutdown_within(Duration::from_secs(5)));
    drop(engine);
    quiet
}

/// Tells `engine` that this run of Windows is `session`; `None` is a run
/// that cannot be told from the last. To be called before the engine is
/// shared, as the tests of a whole run do in the closure that starts it.
pub fn in_session(mut engine: Engine, session: Option<u64>) -> Engine {
    engine.set_boot_session_source(Arc::new(move || session));
    engine
}

/// The record of the start-up apply on `gpu` in `dir`: the profile it
/// names, the run of Windows and how it ended; `None` when there is none.
pub fn start_record(dir: &Path, gpu: &str) -> Option<(String, u64, StartPhase)> {
    let records = load_start_records(dir, &test_trust()).unwrap();
    let record = records.record(&GpuId::new(gpu))?;
    Some((record.profile.clone(), record.boot_session, record.phase))
}

/// Writes into `dir` the record of a start-up apply of `profile` on `gpu`
/// in the run of Windows `session`, in `phase`: what an earlier start of
/// the service left behind.
pub fn leave_start_record(dir: &Path, gpu: &str, profile: &str, session: u64, phase: StartPhase) {
    let mut records = StartRecords::default();
    records.set(StartRecord {
        gpu: GpuId::new(gpu),
        profile: profile.to_owned(),
        boot_session: session,
        phase,
        at_unix_s: 1,
        raised: false,
    });
    save_start_records(dir, &test_trust(), &records).unwrap();
}

/// A GPU like [`super::limit_gpu`], of another model: the PCI device id is
/// `device_id` in place of the engine fakes' usual one.
pub fn limit_gpu_of_model(id: &str, device_id: u16, limit: &FakeLimit) -> DiscoveredGpu {
    let backend = LimitFake { name: "fake", limit: Some(limit.clone()), ..LimitFake::default() };
    let mut identity = identity(id, 0x10de, "1.0");
    if let Some(pci) = &mut identity.pci {
        pci.device_id = device_id;
    }
    DiscoveredGpu {
        identity,
        backend: Guarded::new(Box::new(backend)),
        fallback_reason: None,
        identity_errors: Vec::new(),
    }
}
