//! The V/F curve of the fake backend: points with a voltage, a frequency
//! without offset and an offset, the range of the offsets, and a driver
//! whose way of taking a set a test chooses. The driver keeps an offset as
//! it is written and moves the reported frequency by the offset brought
//! down to its step of 15 MHz, as the development laptop's did; the GPU's
//! own frequencies can be moved between reads ([`FakeCurve::shift_own`]).
//! All in memory; nothing here touches hardware.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gt_core::{
    offset_in_steps, ControlId, ControlReading, GpuError, ItemError, Partial, VfCurve, VfOffset,
    VfOffsets, VfPoint, VfSetting,
};

/// How the fake driver takes a set of the curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurveDriver {
    /// Takes every offset as it is asked.
    Takes,
    /// Refuses the call.
    Refuses,
    /// Takes the call, and rounds every offset to the nearest 15 MHz.
    RoundsTo15,
    /// Answers that it took the call and changes nothing.
    Ignores,
    /// Takes every offset, and on the first set changes one point it was
    /// not asked to change: the first whose offset the set leaves as it was
    /// (point 1 when the set changes every point) reads 15 MHz more. From
    /// then on it takes sets as [`CurveDriver::Takes`] does, so that what
    /// the engine puts back lands.
    ChangesAnother,
}

struct CurveState {
    points: Vec<VfPoint>,
    /// The range of every offset, in kHz; `None` when it cannot be read.
    range: Option<(i64, i64)>,
    /// The graphics clock offset the library reports, in kHz.
    library_offset_khz: Option<i64>,
    writable: bool,
    driver: CurveDriver,
    /// A read of the curve answers this.
    read_fault: Option<GpuError>,
    /// Every set of offsets the backend was asked to write, in order.
    writes: Vec<VfOffsets>,
}

/// The V/F curve of a [`super::Fake`] backend. Clones share one curve, so a
/// test keeps a handle to the curve of a backend it has handed to an engine.
#[derive(Clone)]
pub struct FakeCurve {
    state: Arc<Mutex<CurveState>>,
}

/// The voltage of point `i` of a curve like the development laptop's, in
/// microvolts.
pub fn laptop_voltage_uv(i: u32) -> u32 {
    (450 + 10 * i.min(32) + 5 * i.saturating_sub(32)) * 1000
}

/// The frequency without offset of point `i` of that curve, in kHz.
pub fn laptop_frequency_khz(i: u32) -> u32 {
    (210 + 15 * (i * 159 / 126)) * 1000
}

impl FakeCurve {
    /// A curve like the development laptop's: 127 points, the first fixed,
    /// 450 mV at 210 MHz to 1240 mV at 2595 MHz, every offset 0; offsets
    /// from -1000 to +1000 MHz, the library's graphics offset at 0; the set
    /// call offered, and a driver that takes it.
    pub fn laptop() -> Self {
        Self::laptop_first(127)
    }

    /// The first `count` points of [`FakeCurve::laptop`]'s curve, and
    /// everything else as it has it: the short curve of the examples in
    /// `schemas/` is the first five.
    pub fn laptop_first(count: u32) -> Self {
        let points = (0..count)
            .map(|i| VfPoint {
                index: i,
                voltage_uv: Some(laptop_voltage_uv(i)),
                stock_frequency_khz: Some(laptop_frequency_khz(i)),
                effective_frequency_khz: Some(laptop_frequency_khz(i)),
                delta_khz: (i >= 1).then_some(0),
                editable: i >= 1,
            })
            .collect();
        let state = CurveState {
            points,
            range: Some((-1_000_000, 1_000_000)),
            library_offset_khz: Some(0),
            writable: true,
            driver: CurveDriver::Takes,
            read_fault: None,
            writes: Vec::new(),
        };
        Self { state: Arc::new(Mutex::new(state)) }
    }

    fn state(&self) -> MutexGuard<'_, CurveState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A driver that takes sets as `driver` says.
    pub fn with_driver(self, driver: CurveDriver) -> Self {
        self.set_driver(driver);
        self
    }

    /// From now on the driver takes sets as `driver` says.
    pub fn set_driver(&self, driver: CurveDriver) {
        self.state().driver = driver;
    }

    /// A range of `min_khz..=max_khz`.
    pub fn with_range(self, min_khz: i64, max_khz: i64) -> Self {
        self.state().range = Some((min_khz, max_khz));
        self
    }

    /// A range that cannot be read.
    pub fn without_range(self) -> Self {
        self.state().range = None;
        self
    }

    /// A driver that offers no set call.
    pub fn read_only(self) -> Self {
        self.state().writable = false;
        self
    }

    /// The library's graphics clock offset, in kHz.
    pub fn with_library_offset(self, khz: Option<i64>) -> Self {
        self.state().library_offset_khz = khz;
        self
    }

    /// From now on a read of the curve answers `fault` (or reads again).
    pub fn fail_reads(&self, fault: Option<GpuError>) {
        self.state().read_fault = fault;
    }

    /// Changes the offset of point `index` behind the engine's back.
    pub fn change(&self, index: u32, offset_khz: i32) {
        let mut state = self.state();
        if let Some(point) = state.points.iter_mut().find(|point| point.index == index) {
            hold(point, offset_khz);
        }
    }

    /// Every offset back to 0, as a restart of the driver leaves them.
    pub fn reset(&self) {
        for point in self.state().points.iter_mut().filter(|point| point.editable) {
            hold(point, 0);
        }
    }

    /// Moves the GPU's own frequency of point `index` by `khz`, the offset
    /// left as it is: the curve that moved between two days on the
    /// development laptop (43 points, each by one step). The reported
    /// frequency moves with it.
    pub fn shift_own(&self, index: u32, khz: i32) {
        let mut state = self.state();
        if let Some(point) = state.points.iter_mut().find(|point| point.index == index) {
            let moved = |at: Option<u32>| at.and_then(|at| u32::try_from(i64::from(at) + i64::from(khz)).ok());
            point.stock_frequency_khz = moved(point.stock_frequency_khz);
            point.effective_frequency_khz = moved(point.effective_frequency_khz);
        }
    }

    /// The offsets in force at every changeable point.
    pub fn offsets(&self) -> VfOffsets {
        VfOffsets::in_force(&VfCurve::new(self.state().points.clone())).expect("every offset reads")
    }

    /// The curve as it is now.
    pub fn curve(&self) -> VfCurve {
        VfCurve::new(self.state().points.clone())
    }

    /// Every set of offsets the backend was asked to write, in order.
    pub fn writes(&self) -> Vec<VfOffsets> {
        self.state().writes.clone()
    }

    /// What `read_curve` answers.
    pub(super) fn read_curve(&self) -> Partial<Option<VfCurve>> {
        let state = self.state();
        match &state.read_fault {
            Some(fault) => Partial::failed("vf_curve", fault.clone()),
            None => Partial::complete(Some(VfCurve::new(state.points.clone()))),
        }
    }

    /// The control's reading, as the NVIDIA backend makes it: the range in
    /// kHz, a default of 0, the library's graphics offset as `current`.
    pub(super) fn read_control(&self) -> Partial<Vec<ControlReading>> {
        let state = self.state();
        let id = ControlId::VfCurve;
        let (min, max) = state.range.unzip();
        let reading = ControlReading {
            id,
            min,
            default: Some(0),
            max,
            current: state.library_offset_khz,
            writable: state.writable,
        };
        let errors = match state.range {
            Some(_) => Vec::new(),
            None => vec![ItemError::new(
                id.as_str(),
                GpuError::other(
                    "the graphics clock offset could not be read, so the V/F curve has no range, \
                     and this app does not write a clock without a range",
                ),
            )],
        };
        Partial::with_errors(vec![reading], errors)
    }

    /// A write of `setting`, checked as the NVIDIA backend checks it (the
    /// offsets made, the set call offered, a range, the changeable points,
    /// every offset within the range as the library reports it, no step)
    /// and then taken as the driver chosen takes it.
    pub(super) fn write(&self, setting: VfSetting) -> Result<(), GpuError> {
        let Some(offsets) = setting.offsets() else {
            return Err(GpuError::InvalidArgument { what: "a shape that was not made into offsets".into() });
        };
        let mut state = self.state();
        state.writes.push(offsets);
        if !state.writable {
            return Err(GpuError::not_supported("writing the V/F curve"));
        }
        let Some((min, max)) = state.range else {
            return Err(GpuError::other("the V/F curve has no range"));
        };
        let changeable: Vec<u32> =
            state.points.iter().filter(|point| point.editable).map(|point| point.index).collect();
        let named: Vec<u32> = offsets.points().iter().map(|point| point.index).collect();
        if named != changeable {
            return Err(GpuError::InvalidArgument { what: "not the changeable points".into() });
        }
        let out = |point: &VfOffset| {
            let offset = i64::from(point.offset_khz);
            offset < min || offset > max
        };
        if offsets.points().iter().any(out) {
            return Err(GpuError::InvalidArgument { what: "an offset outside the range".into() });
        }
        let driver = state.driver;
        let take = |offset: i32| match driver {
            CurveDriver::RoundsTo15 => (f64::from(offset) / 15_000.0).round() as i32 * 15_000,
            _ => offset,
        };
        match driver {
            CurveDriver::Refuses => return Err(GpuError::vendor_call("NVAPI", -5)),
            CurveDriver::Ignores => return Ok(()),
            CurveDriver::Takes | CurveDriver::RoundsTo15 | CurveDriver::ChangesAnother => {}
        }
        let before: Vec<Option<i32>> = state.points.iter().map(|point| point.delta_khz).collect();
        for wanted in offsets.points() {
            if let Some(point) = state.points.iter_mut().find(|point| point.index == wanted.index) {
                hold(point, take(wanted.offset_khz));
            }
        }
        if driver == CurveDriver::ChangesAnother {
            let kept = offsets.points().iter().find(|wanted| {
                let at = state.points.iter().position(|point| point.index == wanted.index);
                at.is_some_and(|at| before[at] == Some(wanted.offset_khz))
            });
            let index = kept.map_or(1, |wanted| wanted.index);
            if let Some(point) = state.points.iter_mut().find(|point| point.index == index) {
                let now = point.delta_khz.unwrap_or(0);
                hold(point, now + 15_000);
            }
            state.driver = CurveDriver::Takes;
        }
        Ok(())
    }
}

/// The step the fake driver's frequencies move in, in kHz: the development
/// laptop's.
pub const DRIVER_STEP_KHZ: i64 = 15_000;

/// Puts `offset_khz` on `point` as it is, its reported frequency moving as
/// the laptop's did: by the offset brought down to the driver's step (+10
/// MHz moves nothing).
fn hold(point: &mut VfPoint, offset_khz: i32) {
    point.delta_khz = Some(offset_khz);
    let follows = offset_in_steps(i64::from(offset_khz), DRIVER_STEP_KHZ);
    point.effective_frequency_khz =
        point.stock_frequency_khz.and_then(|stock| u32::try_from(i64::from(stock) + follows).ok());
}
