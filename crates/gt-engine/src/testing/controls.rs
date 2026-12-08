//! Several controls of the fake backend at once, and, on request, the way
//! the real platform controller keeps its envelope at or above its GPU
//! target. Nothing here touches hardware.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gt_core::{ControlId, ControlReading, GpuError, Partial};

use super::FakeLimit;

struct ControlsState {
    limits: Vec<FakeLimit>,
    absent: Vec<(ControlId, GpuError)>,
    budget_floor: Option<i64>,
    writes: Vec<(ControlId, i64)>,
}

/// The sentence a backend gives for a memory rail current limit on a GPU
/// whose driver has no policy for that current, as on the development
/// laptop.
pub const NO_MEMORY_RAIL_POLICY: &str =
    "the graphics driver reports no limit for the current of the video memory rail";

/// The controls of a [`super::Fake`] backend that hold one number each, all
/// in memory: any of the GPU temperature limit, the power limit, the three
/// current limits, the platform power budget and the memory clock offset,
/// each a [`FakeLimit`] that
/// can be read, written, made to fail or to read back differently on its
/// own.
///
/// It keeps one record of every write in the order the backend was asked
/// ([`FakeControls::writes`]), across the controls, so that a test sees the
/// order of an apply or a put-back. On request it keeps a floor under the
/// platform power budget as the real platform controller does: a budget
/// written below it reads back as the floor
/// ([`FakeControls::keep_budget_floor`]). Every control is otherwise
/// written on its own.
///
/// A control can also be one the backend knows and has no reading for
/// ([`FakeControls::without`]): an error under the control's wire name, as
/// a machine without a platform power controller reports it.
///
/// Clones share one set, so a test keeps a handle to the controls of a
/// backend it has handed to an engine.
#[derive(Clone)]
pub struct FakeControls {
    state: Arc<Mutex<ControlsState>>,
}

impl Default for FakeControls {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeControls {
    /// No control yet, and no floor under the platform power budget.
    pub fn new() -> Self {
        let state = ControlsState {
            limits: Vec::new(),
            absent: Vec::new(),
            budget_floor: None,
            writes: Vec::new(),
        };
        Self { state: Arc::new(Mutex::new(state)) }
    }

    /// What the development laptop reports: a GPU temperature limit of 75
    /// to 87 C at 87 C, a power limit of 5 to 175 W (default 150 W) with
    /// 175 W in force, and a platform power budget of 305 W whose reported
    /// minimum, the platform controller's GPU target, is 175 W.
    pub fn laptop() -> Self {
        Self::new()
            .with(FakeLimit::laptop())
            .with(FakeLimit::laptop_power())
            .with(FakeLimit::budget_over(175_000, 305_000))
    }

    /// [`FakeControls::laptop`] with the development laptop's current
    /// limits as well: a core rail current limit of 189 A and an input
    /// current limit of 12.434 A, each at its default and maximum, and no
    /// policy for the memory rail, which the backend reports as "not
    /// supported" with [`NO_MEMORY_RAIL_POLICY`].
    pub fn laptop_with_currents() -> Self {
        let none = GpuError::not_supported(NO_MEMORY_RAIL_POLICY);
        Self::laptop()
            .with(FakeLimit::laptop_core_rail())
            .with(FakeLimit::laptop_input_current())
            .without(ControlId::MemoryRailCurrentLimit, none)
    }

    fn lock(&self) -> MutexGuard<'_, ControlsState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// These controls with `limit` among them, in place of the control of
    /// the same kind when there was one.
    #[must_use]
    pub fn with(self, limit: FakeLimit) -> Self {
        let id = limit.id();
        {
            let mut state = self.lock();
            state.limits.retain(|held| held.id() != id);
            state.absent.retain(|(absent, _)| *absent != id);
            state.limits.push(limit);
        }
        self
    }

    /// These controls with `id` as one the backend has no reading for: it
    /// reports `error` under the control's wire name instead.
    #[must_use]
    pub fn without(self, id: ControlId, error: GpuError) -> Self {
        {
            let mut state = self.lock();
            state.limits.retain(|held| held.id() != id);
            state.absent.retain(|(absent, _)| *absent != id);
            state.absent.push((id, error));
        }
        self
    }

    /// The control `id`, when it is among these.
    pub fn get(&self, id: ControlId) -> Option<FakeLimit> {
        self.lock().limits.iter().find(|limit| limit.id() == id).cloned()
    }

    fn expect(&self, id: ControlId) -> FakeLimit {
        self.get(id).unwrap_or_else(|| panic!("the fake has no {id} control"))
    }

    /// The GPU temperature limit; panics when these controls have none.
    pub fn temp_limit(&self) -> FakeLimit {
        self.expect(ControlId::GpuTempLimit)
    }

    /// The power limit; panics when these controls have none.
    pub fn power_limit(&self) -> FakeLimit {
        self.expect(ControlId::PowerLimit)
    }

    /// The current limit `id` (or any other control of these); panics when
    /// these controls have none.
    pub fn current_limit(&self, id: ControlId) -> FakeLimit {
        self.expect(id)
    }

    /// The platform power budget; panics when these controls have none.
    pub fn budget(&self) -> FakeLimit {
        self.expect(ControlId::PlatformEnvelope)
    }

    /// The memory clock offset; panics when these controls have none.
    pub fn mem_clock(&self) -> FakeLimit {
        self.expect(ControlId::MemClockOffset)
    }

    /// [`FakeControls::laptop`] with the development laptop's memory clock
    /// offset as well ([`FakeLimit::laptop_mem_clock`]).
    pub fn laptop_with_mem_clock() -> Self {
        Self::laptop().with(FakeLimit::laptop_mem_clock())
    }

    /// Makes a platform power budget written below `floor` read back as
    /// `floor`, as the real platform controller does with an envelope below
    /// its GPU target: the write is answered with success. `None` takes the
    /// floor away again. The floor is the fake's own and need not be the
    /// minimum the budget reports.
    pub fn keep_budget_floor(&self, floor: Option<i64>) {
        self.lock().budget_floor = floor;
    }

    /// Every write the backend was asked for, in order and across the
    /// controls, whatever came of it.
    pub fn writes(&self) -> Vec<(ControlId, i64)> {
        self.lock().writes.clone()
    }

    /// Forgets the writes recorded so far, so that a test looks at what one
    /// operation wrote.
    pub fn forget_writes(&self) {
        self.lock().writes.clear();
    }

    /// One read of every control: the readings, and the errors of those
    /// that have none.
    pub(super) fn read(&self) -> Partial<Vec<ControlReading>> {
        let (limits, absent) = {
            let state = self.lock();
            (state.limits.clone(), state.absent.clone())
        };
        let mut read = Partial::complete(Vec::new());
        for limit in limits {
            let (reading, error) = limit.reading();
            if let Some(error) = error {
                read.push_error(reading.id.as_str(), error);
            }
            read.value.push(reading);
        }
        for (id, error) in absent {
            read.push_error(id.as_str(), error);
        }
        read
    }

    /// One write of the control `id`. `None` when it is not among these.
    pub(super) fn write(&self, id: ControlId, value: i64) -> Option<Result<(), GpuError>> {
        let (limit, floor) = {
            let mut state = self.lock();
            state.writes.push((id, value));
            (state.limits.iter().find(|limit| limit.id() == id).cloned()?, state.budget_floor)
        };
        // As the real controller does: an envelope below its floor is
        // answered with success and reads back as the floor.
        let below_floor = floor.filter(|floor| id == ControlId::PlatformEnvelope && value < *floor);
        if let Some(floor) = below_floor {
            limit.next_write_lands_on(floor);
        }
        Some(limit.write(value))
    }
}
