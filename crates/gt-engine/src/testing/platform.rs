//! A laptop's platform power controller for the fake backend: its GPU
//! target and its envelope, held in memory, and the way the real controller
//! answers a write of the target. Nothing here touches hardware.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gt_core::{GpuError, Partial, PlatformPowerReading, PowerReading};

use super::FakeLimit;

/// One write, as the fake records them in order across the platform
/// controller's GPU target and the board power policy's own limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FakeWrite {
    /// The GPU target was asked to become this value, in milliwatts.
    Target(u32),
    /// The board power policy's own limit was asked to become this value,
    /// in milliwatts.
    Policy(i64),
}

/// The record of writes in order, shared by a [`FakePlatform`] and the
/// power limit it clears.
pub(super) type WriteOrder = Arc<Mutex<Vec<FakeWrite>>>;

/// What a test wants to happen when the target is written.
type TargetHook = Box<dyn FnMut(u32) + Send>;

struct PlatformState {
    envelope_mw: Option<u32>,
    target_mw: Option<u32>,
    floor_mw: Option<u32>,
    failing_writes: Option<(usize, GpuError)>,
    next_write_lands_on: Option<u32>,
    read_error: Option<GpuError>,
    clears: Option<FakeLimit>,
    hook: Option<TargetHook>,
    writes: Vec<u32>,
    order: WriteOrder,
}

/// A platform power controller that lives in memory, for a
/// [`super::Fake`] backend. Its GPU target and envelope are what the fake's
/// `read_power` reports in `platform`, and its `write_platform_target`
/// changes the target, as the real controller does:
///
/// - a write that is taken clears the board power policy's own limit (the
///   [`FakeLimit`] given to [`FakePlatform::clearing`]), which then reads as
///   its maximum;
/// - on request, a target written below a floor is answered with success
///   and ignored ([`FakePlatform::ignore_below`]), as the real controller
///   ignores a target below the value beside it;
/// - on request, writes fail, or land on another value.
///
/// The enforced limit it reports is the lower of the target and the
/// policy's limit, where both are known. Every write is recorded, in order,
/// beside the writes of the policy's limit ([`FakePlatform::order`]).
/// Clones share one controller.
#[derive(Clone)]
pub struct FakePlatform {
    state: Arc<Mutex<PlatformState>>,
}

impl FakePlatform {
    /// A controller with the GPU target `target_mw` and the envelope
    /// `envelope_mw`, that clears no policy limit.
    pub fn new(target_mw: u32, envelope_mw: u32) -> Self {
        let state = PlatformState {
            envelope_mw: Some(envelope_mw),
            target_mw: Some(target_mw),
            floor_mw: None,
            failing_writes: None,
            next_write_lands_on: None,
            read_error: None,
            clears: None,
            hook: None,
            writes: Vec::new(),
            order: Arc::new(Mutex::new(Vec::new())),
        };
        Self { state: Arc::new(Mutex::new(state)) }
    }

    /// The development laptop's controller with its GPU target at
    /// `target_mw` and an envelope of 305 W, whose writes of the target
    /// clear `policy`, the board power policy's own limit.
    pub fn clearing(policy: &FakeLimit, target_mw: u32) -> Self {
        let platform = Self::new(target_mw, 305_000);
        {
            let mut state = platform.lock();
            policy.record_in(Arc::clone(&state.order));
            state.clears = Some(policy.clone());
        }
        platform
    }

    fn lock(&self) -> MutexGuard<'_, PlatformState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The GPU target as it reads now; `None` while reads fail.
    pub fn target(&self) -> Option<u32> {
        let state = self.lock();
        state.target_mw.filter(|_| state.read_error.is_none())
    }

    /// Changes the GPU target behind the engine's back, as the controller
    /// itself or another program would. Clears nothing.
    pub fn set_target(&self, mw: u32) {
        self.lock().target_mw = Some(mw);
    }

    /// Changes the envelope; `None` is one that is not reported.
    pub fn set_envelope(&self, mw: Option<u32>) {
        self.lock().envelope_mw = mw;
    }

    /// Makes a target written below `floor_mw` be answered with success
    /// and change nothing, as the real controller does with a target below
    /// the value beside it.
    pub fn ignore_below(&self, floor_mw: Option<u32>) {
        self.lock().floor_mw = floor_mw;
    }

    /// Makes the next `count` writes of the target fail with `error` and
    /// change nothing.
    pub fn fail_next_writes(&self, count: usize, error: GpuError) {
        self.lock().failing_writes = Some((count, error));
    }

    /// Makes the next write of the target report success and leave `mw` in
    /// place instead of the value asked for.
    pub fn next_write_lands_on(&self, mw: u32) {
        self.lock().next_write_lands_on = Some(mw);
    }

    /// Makes every read of the controller fail with `error`, until `None`.
    pub fn fail_reads(&self, error: Option<GpuError>) {
        self.lock().read_error = error;
    }

    /// Runs `hook` at the start of every write of the target, with the
    /// value asked for, before it takes effect. For checks of what is on
    /// disk at that moment.
    pub fn on_write(&self, hook: impl FnMut(u32) + Send + 'static) {
        self.lock().hook = Some(Box::new(hook));
    }

    /// Every value a write of the target was called with, in order,
    /// whatever came of it.
    pub fn writes(&self) -> Vec<u32> {
        self.lock().writes.clone()
    }

    /// Every write of the target and of the policy's limit it clears, in
    /// the order they were asked for, whatever came of them.
    pub fn order(&self) -> Vec<FakeWrite> {
        let order = Arc::clone(&self.lock().order);
        let held = order.lock().unwrap_or_else(PoisonError::into_inner).clone();
        held
    }

    /// Forgets the writes recorded so far, so that a test looks at what one
    /// operation wrote.
    pub fn forget_writes(&self) {
        let order = {
            let mut state = self.lock();
            state.writes.clear();
            Arc::clone(&state.order)
        };
        order.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }

    /// Puts what the controller reads into `reading`: its envelope and
    /// target, and the enforced limit, the lower of the target and the
    /// policy's limit where both are known. A read that fails leaves
    /// `platform` empty and says why.
    pub(super) fn overlay(&self, reading: &mut Partial<PowerReading>) {
        let (error, envelope, target, policy) = {
            let state = self.lock();
            let policy = state.clears.as_ref().map(FakeLimit::clone);
            (state.read_error.clone(), state.envelope_mw, state.target_mw, policy)
        };
        if let Some(error) = error {
            reading.value.platform = None;
            reading.push_error("platform_target", error);
            return;
        }
        let platform = reading.value.platform.get_or_insert_with(PlatformPowerReading::default);
        platform.envelope_mw = envelope;
        platform.target_mw = target;
        let policy_mw = policy.and_then(|limit| limit.current()).and_then(|mw| u32::try_from(mw).ok());
        reading.value.enforced_limit_mw = match (target, policy_mw) {
            (Some(target), Some(policy)) => Some(target.min(policy)),
            (target, policy) => target.or(policy),
        };
    }

    /// The fake's `write_platform_target`.
    pub(super) fn write(&self, mw: u32) -> Result<(), GpuError> {
        // The hook runs without the lock, so it may look at the controller.
        let hook = self.lock().hook.take();
        if let Some(mut hook) = hook {
            hook(mw);
            self.lock().hook.get_or_insert(hook);
        }
        let mut state = self.lock();
        state.writes.push(mw);
        state.order.lock().unwrap_or_else(PoisonError::into_inner).push(FakeWrite::Target(mw));
        if let Some((left, error)) = state.failing_writes.take() {
            if left > 1 {
                state.failing_writes = Some((left - 1, error.clone()));
            }
            if left > 0 {
                return Err(error);
            }
        }
        if state.floor_mw.is_some_and(|floor| mw < floor) {
            return Ok(());
        }
        let landed = state.next_write_lands_on.take().unwrap_or(mw);
        state.target_mw = Some(landed);
        let clears = state.clears.clone();
        drop(state);
        if let Some(policy) = clears {
            policy.clear_own_limit();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use gt_core::{GpuBackend, GpuId};

    use super::*;
    use crate::testing::Fake;

    #[test]
    fn a_target_write_clears_the_policy_and_the_enforced_limit_is_the_lower_of_the_two() {
        let (gpu, policy) = (GpuId::new("g0"), FakeLimit::laptop_power());
        policy.set_current(160_000);
        let platform = FakePlatform::clearing(&policy, 175_000);
        let fake = Fake { platform: Some(platform.clone()), ..Fake::default() };
        let read = fake.read_power(&gpu).value;
        let seen = read.platform.unwrap();
        assert_eq!((seen.target_mw, seen.envelope_mw), (Some(175_000), Some(305_000)));
        assert_eq!(read.enforced_limit_mw, Some(160_000));
        fake.write_platform_target(&gpu, 180_000).unwrap();
        // The policy holds no limit of its own any more: it reads its
        // maximum, and the target is the limit that counts.
        assert_eq!(policy.current(), Some(175_000));
        assert_eq!(fake.read_power(&gpu).value.enforced_limit_mw, Some(175_000));
        assert_eq!(platform.order(), [FakeWrite::Target(180_000)]);
        // Below the floor: answered with success, nothing changes, nothing
        // is cleared.
        policy.set_current(150_000);
        platform.ignore_below(Some(178_000));
        fake.write_platform_target(&gpu, 170_000).unwrap();
        assert_eq!((platform.target(), policy.current()), (Some(180_000), Some(150_000)));
        // A write that fails changes nothing either.
        platform.fail_next_writes(1, GpuError::other("refused"));
        assert!(fake.write_platform_target(&gpu, 185_000).is_err());
        assert_eq!((platform.target(), policy.current()), (Some(180_000), Some(150_000)));
        // A read that fails leaves the platform out and says why.
        platform.fail_reads(Some(GpuError::other("no answer")));
        let failed = fake.read_power(&gpu);
        assert!(failed.value.platform.is_none());
        assert!(failed.error_for("platform_target").is_some());
    }
}
