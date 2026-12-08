//! One control of the fake backend: a limit that holds one number and lives
//! in memory. Nothing here touches hardware.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gt_core::limits::{PowerLimits, ThermalLimits};
use gt_core::{ControlId, ControlReading, GpuError, Partial};

use super::platform::{FakeWrite, WriteOrder};
use super::FakeCeiling;

/// What a test wants to happen when the fake limit is written.
type WriteHook = Box<dyn FnMut(i64) + Send>;

struct LimitState {
    id: ControlId,
    min: Option<i64>,
    default: Option<i64>,
    max: Option<i64>,
    current: Option<i64>,
    writable: bool,
    read_error: Option<GpuError>,
    failing_writes: Option<(usize, GpuError)>,
    ignored_writes: usize,
    next_write_lands_on: Option<i64>,
    hook: Option<WriteHook>,
    after_hook: Option<WriteHook>,
    reads: usize,
    writes: Vec<i64>,
    /// For a power limit that is the board power policy's own limit: the
    /// driver whose board power maximum it reads, and the top of its range,
    /// while it holds no limit of its own (`current` is then `None`).
    follows: Option<FakeCeiling>,
    /// The record of writes in order across this limit and a platform
    /// controller's GPU target, when a [`super::FakePlatform`] clears it.
    order: Option<WriteOrder>,
}

/// A limit that lives in memory, for a [`super::Fake`] backend: one control
/// that holds one number. [`FakeLimit::new`] and [`FakeLimit::laptop`] give
/// a GPU temperature limit, in milli-degrees C; [`FakeLimit::power`] a
/// power limit and [`FakeLimit::current_limit`] a current limit; [`FakeLimit::of`]
/// gives any control, in that control's unit. It can be read, written, made to fail,
/// made to read back a different value, and changed behind the engine's
/// back. Clones share one limit, so a test keeps a handle to the limit of a
/// backend it has handed to an engine.
#[derive(Clone)]
pub struct FakeLimit {
    state: Arc<Mutex<LimitState>>,
}

impl FakeLimit {
    /// A writable GPU temperature limit the driver reports as
    /// `min_mc..=max_mc` with the default `default_mc`, which is also what
    /// it holds now.
    pub fn new(min_mc: i64, default_mc: i64, max_mc: i64) -> Self {
        let range = (Some(min_mc), Some(default_mc), Some(max_mc));
        Self::of(ControlId::GpuTempLimit, range, default_mc)
    }

    /// The limit of the development laptop: 75 to 87 C, at its default 87 C.
    pub fn laptop() -> Self {
        Self::new(75_000, 87_000, 87_000)
    }

    /// A writable control `id` that holds one number: the driver reports
    /// `range` for it (minimum, default and maximum; `None` is a value it
    /// does not report) and it holds `current` now, all in the control's
    /// unit.
    pub fn of(
        id: ControlId,
        range: (Option<i64>, Option<i64>, Option<i64>),
        current: i64,
    ) -> Self {
        let state = LimitState {
            id,
            min: range.0,
            default: range.1,
            max: range.2,
            current: Some(current),
            writable: true,
            read_error: None,
            failing_writes: None,
            ignored_writes: 0,
            next_write_lands_on: None,
            hook: None,
            after_hook: None,
            reads: 0,
            writes: Vec::new(),
            follows: None,
            order: None,
        };
        Self { state: Arc::new(Mutex::new(state)) }
    }

    /// A power limit, in milliwatts, that is the `total_board_power`
    /// policy's own limit, as on a laptop whose platform controller follows
    /// the board power maximum: the driver reports `min_mw..=` the board
    /// power maximum that `driver` reports now, with the default
    /// `default_mw`. It holds no limit of its own to begin with, and then
    /// reads as that maximum, so after a "restart" with a raised maximum it
    /// reads the raised one. A write gives it a limit of its own; a driver
    /// reset takes it away again ([`FakeLimit::drop_own_limit`]).
    pub fn following(driver: &FakeCeiling, min_mw: i64, default_mw: i64) -> Self {
        let limit = Self::of(ControlId::PowerLimit, (Some(min_mw), Some(default_mw), None), 0);
        {
            let mut state = limit.lock();
            state.current = None;
            state.follows = Some(driver.clone());
        }
        limit
    }

    /// A driver reset: a power limit made with [`FakeLimit::following`]
    /// loses the limit of its own, and reads as the maximum again.
    pub fn drop_own_limit(&self) {
        self.lock().current = None;
    }

    /// What writing the platform controller's GPU target does to the board
    /// power policy's own limit on the real controller: it is cleared. A
    /// power limit made with [`FakeLimit::following`] then holds none and
    /// reads as the maximum; any other reads as the maximum it reports.
    pub fn clear_own_limit(&self) {
        let mut state = self.lock();
        state.current = if state.follows.is_some() { None } else { state.max };
    }

    /// Records every write of this limit from now on in `order`, beside
    /// the writes of a platform controller's GPU target.
    pub(super) fn record_in(&self, order: WriteOrder) {
        self.lock().order = Some(order);
    }

    /// The limit of its own a power limit made with
    /// [`FakeLimit::following`] holds; `None` while it holds none.
    pub fn own_limit(&self) -> Option<i64> {
        let state = self.lock();
        state.follows.as_ref().and(state.current)
    }

    /// The maximum and the value in force as they read now: for a limit
    /// made with [`FakeLimit::following`], the driver's board power maximum,
    /// and the limit of its own or else that maximum.
    fn now(state: &LimitState) -> (Option<i64>, Option<i64>) {
        match &state.follows {
            None => (state.max, state.current),
            Some(driver) => {
                let max = driver.board_max();
                (max, state.current.or(max))
            }
        }
    }

    /// A power limit, in milliwatts: the driver reports `min_mw..=max_mw`
    /// with the default `default_mw`, and `current_mw` is in force.
    pub fn power(min_mw: i64, default_mw: i64, max_mw: i64, current_mw: i64) -> Self {
        let range = (Some(min_mw), Some(default_mw), Some(max_mw));
        Self::of(ControlId::PowerLimit, range, current_mw)
    }

    /// The power limit of the development laptop: 5 to 175 W with a default
    /// of 150 W, and 175 W in force.
    pub fn laptop_power() -> Self {
        Self::power(5_000, 150_000, 175_000, 175_000)
    }

    /// A current limit `id` (one of the three), in milliamperes: the driver
    /// reports `min_ma..=max_ma` with the default `default_ma`, and
    /// `current_ma` is in force.
    pub fn current_limit(
        id: ControlId,
        min_ma: i64,
        default_ma: i64,
        max_ma: i64,
        current_ma: i64,
    ) -> Self {
        Self::of(id, (Some(min_ma), Some(default_ma), Some(max_ma)), current_ma)
    }

    /// The core rail current limit of the development laptop: 189 A as
    /// default, maximum and value in force. The minimum, 1 mA, is the
    /// fake's own: the laptop's has not been written down.
    pub fn laptop_core_rail() -> Self {
        Self::current_limit(ControlId::CoreRailCurrentLimit, 1, 189_000, 189_000, 189_000)
    }

    /// The input current limit of the development laptop: 12.434 A as
    /// default, maximum and value in force, with the fake's own minimum of
    /// 1 A.
    pub fn laptop_input_current() -> Self {
        Self::current_limit(ControlId::InputCurrentLimit, 1_000, 12_434, 12_434, 12_434)
    }

    /// A platform power budget of `mw` milliwatts whose minimum is not
    /// reported: only the value in force.
    pub fn budget(mw: i64) -> Self {
        Self::of(ControlId::PlatformEnvelope, (None, None, None), mw)
    }

    /// A platform power budget of `mw` milliwatts whose backend reports
    /// `min_mw` as its minimum: the platform controller's GPU target, the
    /// lowest envelope the controller keeps. No default or maximum is
    /// reported, as on the real controller.
    pub fn budget_over(min_mw: i64, mw: i64) -> Self {
        Self::of(ControlId::PlatformEnvelope, (Some(min_mw), None, None), mw)
    }

    /// A memory clock offset, in kHz: the library reports
    /// `min_khz..=max_khz` with the default 0, and `current_khz` is in
    /// force.
    pub fn mem_clock_offset(min_khz: i64, max_khz: i64, current_khz: i64) -> Self {
        Self::of(ControlId::MemClockOffset, (Some(min_khz), Some(0), Some(max_khz)), current_khz)
    }

    /// The memory clock offset of the development laptop, as read on
    /// 2026-12-08: -2000 to +6000 MHz, at 0.
    pub fn laptop_mem_clock() -> Self {
        Self::mem_clock_offset(-2_000_000, 6_000_000, 0)
    }

    fn lock(&self) -> MutexGuard<'_, LimitState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Which control this is.
    pub fn id(&self) -> ControlId {
        self.lock().id
    }

    /// Changes the value the hardware holds, as the driver or another
    /// program would: behind the engine's back.
    pub fn set_current(&self, mc: i64) {
        self.lock().current = Some(mc);
    }

    /// The value the hardware holds now, as it reads.
    pub fn current(&self) -> Option<i64> {
        Self::now(&self.lock()).1
    }

    /// Changes what the driver reports as range and default; `None` is a
    /// value it does not report.
    pub fn set_range(&self, min_mc: Option<i64>, default_mc: Option<i64>, max_mc: Option<i64>) {
        let mut state = self.lock();
        (state.min, state.default, state.max) = (min_mc, default_mc, max_mc);
    }

    /// Whether the backend claims a way to write the limit.
    pub fn set_writable(&self, writable: bool) {
        self.lock().writable = writable;
    }

    /// Makes every read of the control fail with `error`, until `None`.
    pub fn fail_reads(&self, error: Option<GpuError>) {
        self.lock().read_error = error;
    }

    /// Makes the next `count` writes fail with `error` and change nothing.
    pub fn fail_next_writes(&self, count: usize, error: GpuError) {
        self.lock().failing_writes = Some((count, error));
    }

    /// Makes the next `count` writes report success and change nothing, so
    /// that the value reads back as it was.
    pub fn ignore_next_writes(&self, count: usize) {
        self.lock().ignored_writes = count;
    }

    /// Makes the next write report success and leave `mc` in place instead
    /// of the value asked for, so that it reads back as something else.
    pub fn next_write_lands_on(&self, mc: i64) {
        self.lock().next_write_lands_on = Some(mc);
    }

    /// Runs `hook` at the start of every write, with the value asked for,
    /// before the write takes effect. For checks of what is on disk at
    /// that moment.
    pub fn on_write(&self, hook: impl FnMut(i64) + Send + 'static) {
        self.lock().hook = Some(Box::new(hook));
    }

    /// Runs `hook` at the end of every write that took effect, with the
    /// value the hardware now holds. For looks at the moment between a
    /// write and what the engine does next.
    pub fn after_write(&self, hook: impl FnMut(i64) + Send + 'static) {
        self.lock().after_hook = Some(Box::new(hook));
    }

    /// How often the control has been read.
    pub fn reads(&self) -> usize {
        self.lock().reads
    }

    /// Every value a write was called with, in order, whatever came of it.
    pub fn writes(&self) -> Vec<i64> {
        self.lock().writes.clone()
    }

    /// One read of the control: its reading, and the error that goes with
    /// it under the control's wire name while reads are made to fail.
    pub(super) fn reading(&self) -> (ControlReading, Option<GpuError>) {
        let mut state = self.lock();
        state.reads += 1;
        let id = state.id;
        if let Some(error) = &state.read_error {
            let unread = ControlReading {
                id,
                min: None,
                default: None,
                max: None,
                current: None,
                writable: state.writable,
            };
            return (unread, Some(error.clone()));
        }
        let (max, current) = Self::now(&state);
        let reading = ControlReading {
            id,
            min: state.min,
            default: state.default,
            max,
            current,
            writable: state.writable,
        };
        (reading, None)
    }

    /// One read of the control as a backend returns it.
    pub(super) fn read(&self) -> Partial<Vec<ControlReading>> {
        let (reading, error) = self.reading();
        let mut read = Partial::complete(vec![reading]);
        if let Some(error) = error {
            read.push_error(reading.id.as_str(), error);
        }
        read
    }

    pub(super) fn write(&self, mc: i64) -> Result<(), GpuError> {
        // The hook runs without the lock, so it may look at the limit.
        let hook = self.lock().hook.take();
        if let Some(mut hook) = hook {
            hook(mc);
            self.lock().hook.get_or_insert(hook);
        }
        let mut state = self.lock();
        state.writes.push(mc);
        if let Some(order) = &state.order {
            order.lock().unwrap_or_else(PoisonError::into_inner).push(FakeWrite::Policy(mc));
        }
        if let Some((left, error)) = state.failing_writes.take() {
            if left > 1 {
                state.failing_writes = Some((left - 1, error.clone()));
            }
            if left > 0 {
                return Err(error);
            }
        }
        if state.ignored_writes > 0 {
            state.ignored_writes -= 1;
            return Ok(());
        }
        let landed = state.next_write_lands_on.take().unwrap_or(mc);
        state.current = Some(landed);
        let after = state.after_hook.take();
        drop(state);
        if let Some(mut after) = after {
            after(landed);
            self.lock().after_hook.get_or_insert(after);
        }
        Ok(())
    }

    /// The limit as the thermal limits of a GPU report it.
    pub(super) fn thermal_limits(&self) -> ThermalLimits {
        let state = self.lock();
        let mc = |value: Option<i64>| value.and_then(|v| i32::try_from(v).ok());
        ThermalLimits {
            min_temp_mc: mc(state.min),
            default_temp_mc: mc(state.default),
            max_temp_mc: mc(state.max),
            current_temp_mc: mc(state.current),
        }
    }

    /// The limit as the power limits of a GPU report it.
    pub(super) fn power_limits(&self) -> PowerLimits {
        let state = self.lock();
        let mw = |value: Option<i64>| value.and_then(|v| u32::try_from(v).ok());
        let (max, current) = Self::now(&state);
        PowerLimits {
            min_power_mw: mw(state.min),
            default_power_mw: mw(state.default),
            max_power_mw: mw(max),
            current_power_mw: mw(current),
        }
    }
}
