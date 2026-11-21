//! A GPU with a power ceiling of this app's in force, for the tests of a
//! limit above the factory maximum. Everything lives in memory or in the
//! test's own temporary folder: nothing touches hardware, and no registry
//! value is created, changed or deleted anywhere.

use std::path::Path;

use gt_core::GpuId;
use gt_engine::discovery::{DiscoveredGpu, Guarded};
use gt_engine::testing::{
    identity, Fake as LimitFake, FakeCeiling, FakeControls, FakeLimiter, FakePlatform,
};
use gt_engine::Engine;

use super::{engine_in, test_trust};

/// A GPU on the engine crate's fake backend with `controls` as its controls
/// and `ceiling` as its power-ceiling side, and `platform` as its platform
/// power controller when it has one: all live in memory. Nothing is read
/// from any hardware, the registry or a real image.
fn raised_gpu(
    id: &str,
    controls: &FakeControls,
    ceiling: &FakeCeiling,
    platform: Option<&FakePlatform>,
    limiter: Option<&FakeLimiter>,
) -> DiscoveredGpu {
    let backend = LimitFake {
        name: "fake",
        controls: Some(controls.clone()),
        ceiling: Some(ceiling.clone()),
        platform: platform.cloned(),
        limiter: limiter.cloned(),
        ..LimitFake::default()
    };
    DiscoveredGpu {
        identity: identity(id, 0x10de, "1.0"),
        backend: Guarded::new(Box::new(backend)),
        fallback_reason: None,
        identity_errors: Vec::new(),
    }
}

/// An engine in `dir` over one GPU, `id`, with `controls` as its controls
/// and a power ceiling of this app's in force: the firmware image's map
/// gives the board power the factory maximum `factory_mw` (and holds no
/// other policy), and an override journal of ceilings whose check has
/// passed, saved to `dir`, raised it to `ceiling_mw`; the driver key, held
/// in memory, holds what that journal names, and the driver's power
/// policies report the board power maximum at `ceiling_mw` (it loaded
/// them). The power limit is whatever `controls` report. Nothing touches
/// hardware or the registry.
pub fn raised_engine(
    dir: &Path,
    id: &str,
    controls: &FakeControls,
    raised: (u32, u32),
) -> Engine {
    raised_engine_with(dir, id, controls, raised, None)
}

/// [`raised_engine`] on a laptop with `platform` as its platform power
/// controller, when one is given: its GPU target lives in memory, and a
/// write of it clears whatever limit the platform was made to clear.
pub fn raised_engine_with(
    dir: &Path,
    id: &str,
    controls: &FakeControls,
    raised: (u32, u32),
    platform: Option<&FakePlatform>,
) -> Engine {
    raised_engine_sampled(dir, id, controls, raised, platform, None)
}

/// [`raised_engine_with`], whose samples carry the limiter reasons that
/// `limiter` holds at the moment each is taken, when one is given. The
/// reasons live in memory; nothing is read from any hardware.
pub fn raised_engine_sampled(
    dir: &Path,
    id: &str,
    controls: &FakeControls,
    (factory_mw, ceiling_mw): (u32, u32),
    platform: Option<&FakePlatform>,
    limiter: Option<&FakeLimiter>,
) -> Engine {
    use gt_core::{PowerPolicyRole, PowerPolicyUnit};
    use gt_engine::testing::{fake_ceiling_on_trial, fake_key_of, fake_map, fake_raised_value};
    let ceiling = FakeCeiling::new();
    let mut map = fake_map();
    map.policies.retain(|policy| policy.role == PowerPolicyRole::TotalBoardPower);
    map.policies[0].max.factory = factory_mw;
    let image = format!("the firmware image of {id}").into_bytes();
    ceiling.set_map(&image, Ok(map));
    let (role, unit) = (PowerPolicyRole::TotalBoardPower, PowerPolicyUnit::Milliwatt);
    let written = vec![fake_raised_value(0, role, unit, factory_mw, ceiling_mw)];
    ceiling.set_key_values(fake_key_of(&written));
    // The driver loaded the raise: it reports the board power maximum at the
    // ceiling, which is what the hold goes by.
    let mut power = gt_engine::testing::fake_policies();
    power.policies.retain(|policy| policy.role == PowerPolicyRole::TotalBoardPower);
    power.policies[0].max_raw = Some(ceiling_mw);
    ceiling.set_power(Some(power));
    let journal = fake_ceiling_on_trial(id, written);
    gt_engine::ceiling::journal::save(dir, &test_trust(), &journal).unwrap();
    let engine = engine_in(dir, vec![raised_gpu(id, controls, &ceiling, platform, limiter)]);
    engine.put_firmware_image(&GpuId::new(id), &image).unwrap();
    engine
}
