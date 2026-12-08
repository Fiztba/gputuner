//! The fans of the fake backend: a count, a range, and per fan a control
//! policy and a target speed, all in memory. Nothing here touches hardware.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gt_core::{
    ControlId, ControlReading, FanPolicy, FanRead, FanSetting, FansReading, GpuError, ItemError,
    Partial, NO_FANS_OF_ITS_OWN,
};

/// How the fake driver takes a set that it accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FanDriver {
    /// As it is asked.
    Exact,
    /// Drives every fan one percent under the speed it is given.
    RoundsByOne,
    /// Answers that it took the set and changes nothing.
    Ignores,
}

/// The policy word of the driver's own control and of manual control.
const DRIVER: u32 = 0;
const MANUAL: u32 = 1;

struct FansState {
    count: Result<u32, GpuError>,
    min_percent: u32,
    max_percent: u32,
    policies: Vec<u32>,
    targets: Vec<u32>,
    writable: bool,
    driver: FanDriver,
    /// A call for fan `.0` answers `.2`, and stops the write there: a set
    /// of a speed, or (`.1`) a give-back.
    faults: Vec<(u32, bool, GpuError)>,
    /// A read of the fans answers this.
    read_fault: Option<GpuError>,
    /// The temperature and the temperature limit every sample carries.
    temp_mc: Option<i32>,
    limit_mc: Option<i32>,
    /// Every setting the backend was asked to write, in order.
    writes: Vec<FanSetting>,
    /// Every fan call made: the fan and the speed (`None` for a give-back).
    calls: Vec<(u32, Option<u32>)>,
    /// Every speed the fan loop's write was asked for.
    speed_writes: Vec<u32>,
}

/// The fans of a [`super::Fake`] backend. Clones share one set, so a test
/// keeps a handle to the fans of a backend it has handed to an engine.
#[derive(Clone)]
pub struct FakeFans {
    state: Arc<Mutex<FansState>>,
}

impl FakeFans {
    /// `count` fans under the driver's control, driven to 40 %, with a
    /// range of 30 to 100 %; both set calls offered; a GPU at 55 C with a
    /// limit of 87 C.
    pub fn new(count: u32) -> Self {
        let state = FansState {
            count: Ok(count),
            min_percent: 30,
            max_percent: 100,
            policies: vec![DRIVER; count as usize],
            targets: vec![40; count as usize],
            writable: true,
            driver: FanDriver::Exact,
            faults: Vec::new(),
            read_fault: None,
            temp_mc: Some(55_000),
            limit_mc: Some(87_000),
            writes: Vec::new(),
            calls: Vec::new(),
            speed_writes: Vec::new(),
        };
        Self { state: Arc::new(Mutex::new(state)) }
    }

    fn state(&self) -> MutexGuard<'_, FansState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The range a user can set.
    pub fn with_range(self, min_percent: u32, max_percent: u32) -> Self {
        {
            let mut state = self.state();
            state.min_percent = min_percent;
            state.max_percent = max_percent;
        }
        self
    }

    /// A driver that takes sets as `driver` says.
    pub fn with_driver(self, driver: FanDriver) -> Self {
        self.state().driver = driver;
        self
    }

    /// A driver that offers no set call.
    pub fn read_only(self) -> Self {
        self.state().writable = false;
        self
    }

    /// The count could not be read.
    pub fn count_fails(self, error: GpuError) -> Self {
        self.state().count = Err(error);
        self
    }

    /// From now on, a set of a speed for fan `fan` answers `error`: with
    /// `fan` 1, a driver that takes the first fan and refuses the second.
    pub fn fail_fan(&self, fan: u32, error: GpuError) {
        self.state().faults.push((fan, false, error));
    }

    /// From now on, giving fan `fan` back to the driver answers `error`.
    pub fn fail_give_back(&self, fan: u32, error: GpuError) {
        self.state().faults.push((fan, true, error));
    }

    /// No call fails any more.
    pub fn clear_faults(&self) {
        self.state().faults.clear();
    }

    /// From now on, every read of the fans answers `error`; `None` reads.
    pub fn fail_reads(&self, error: Option<GpuError>) {
        self.state().read_fault = error;
    }

    /// What the samples say of the GPU's temperature and its limit.
    pub fn set_temps(&self, temp_mc: Option<i32>, limit_mc: Option<i32>) {
        let mut state = self.state();
        state.temp_mc = temp_mc;
        state.limit_mc = limit_mc;
    }

    /// Puts every fan under `policy` (0 driver, 1 manual, other unknown) at
    /// `target` %, behind the engine's back.
    pub fn set_all(&self, policy: u32, target: u32) {
        let mut state = self.state();
        state.policies.iter_mut().for_each(|p| *p = policy);
        state.targets.iter_mut().for_each(|t| *t = target);
    }

    /// Puts fan `fan` under `policy` at `target` %, behind the engine's
    /// back.
    pub fn set_fan(&self, fan: u32, policy: u32, target: u32) {
        let mut state = self.state();
        state.policies[fan as usize] = policy;
        state.targets[fan as usize] = target;
    }

    /// Every setting the backend was asked to write, in order.
    pub fn writes(&self) -> Vec<FanSetting> {
        self.state().writes.clone()
    }

    /// Every fan call made: the fan and the speed (`None` for a give-back).
    pub fn calls(&self) -> Vec<(u32, Option<u32>)> {
        self.state().calls.clone()
    }

    /// Every fan's policy word and target speed now.
    pub fn now(&self) -> Vec<(u32, u32)> {
        let state = self.state();
        state.policies.iter().copied().zip(state.targets.iter().copied()).collect()
    }

    /// The temperature and the limit a sample carries.
    pub fn temps(&self) -> (Option<i32>, Option<i32>) {
        let state = self.state();
        (state.temp_mc, state.limit_mc)
    }

    /// The reading of the control `fans`, or why there is none.
    pub fn read_control(&self) -> Partial<Vec<ControlReading>> {
        let state = self.state();
        let id = ControlId::Fans;
        let error = match &state.count {
            Ok(0) => GpuError::not_supported(NO_FANS_OF_ITS_OWN),
            Ok(_) => {
                return Partial::complete(vec![ControlReading {
                    id,
                    min: Some(i64::from(state.min_percent)),
                    default: None,
                    max: Some(i64::from(state.max_percent)),
                    current: None,
                    writable: state.writable,
                }])
            }
            Err(error) => error.clone(),
        };
        Partial::with_errors(Vec::new(), vec![ItemError::new(id.as_str(), error)])
    }

    /// The fans as the backend reads them.
    pub fn read(&self) -> Result<FansReading, GpuError> {
        let state = self.state();
        if let Some(error) = &state.read_fault {
            return Err(error.clone());
        }
        match &state.count {
            Ok(0) => return Err(GpuError::not_supported(NO_FANS_OF_ITS_OWN)),
            Err(error) => return Err(error.clone()),
            Ok(_) => {}
        }
        let fans = (0..state.policies.len())
            .map(|i| FanRead {
                index: i as u32,
                policy: Ok(FanPolicy::from_raw(state.policies[i])),
                target_percent: Ok(state.targets[i]),
            })
            .collect();
        Ok(FansReading { min_percent: state.min_percent, max_percent: state.max_percent, fans })
    }

    /// What a sample reads of every fan: the speed it is driven to, as the
    /// intended speed (`duty_percent`); no RPM.
    pub fn sample_fans(&self) -> Vec<gt_core::FanReading> {
        let state = self.state();
        let count = if state.count.as_ref().is_ok_and(|count| *count > 0) { state.targets.len() } else { 0 };
        (0..count)
            .map(|i| gt_core::FanReading { index: i as u32, speed_rpm: None, duty_percent: Some(state.targets[i]) })
            .collect()
    }

    /// Every speed the fan loop's write was asked for, in order.
    pub fn speed_writes(&self) -> Vec<u32> {
        self.state().speed_writes.clone()
    }

    /// Writes `setting` fan by fan, as the real backend does: a fan whose
    /// call fails stops a write of a speed with an error that names it; a
    /// give-back tries every fan and answers the first failure.
    pub fn write(&self, setting: FanSetting) -> Result<(), GpuError> {
        let mut state = self.state();
        state.writes.push(setting);
        if !state.writable {
            return Err(GpuError::not_supported("this driver offers no fan set call"));
        }
        let speed = match setting {
            FanSetting::Automatic => None,
            FanSetting::Fixed { percent } => Some(percent),
            FanSetting::Max => Some(state.max_percent),
            FanSetting::Curve { .. } | FanSetting::Target { .. } => {
                return Err(GpuError::not_supported(gt_core::RUN_BY_THE_LOOP));
            }
        };
        let every = speed.is_none();
        state.each_fan(speed, every)
    }

    /// The fan loop's write ([`gt_core::GpuBackend::set_fan_speed`]), as
    /// the real backend makes it: refused before any fan is touched without
    /// a set call, without fans, or outside the range; then every fan is
    /// tried, and the first failure is the answer.
    pub fn set_speed(&self, percent: u32) -> Result<(), GpuError> {
        let mut state = self.state();
        state.speed_writes.push(percent);
        if !state.writable {
            return Err(GpuError::not_supported("this driver offers no fan set call"));
        }
        match &state.count {
            Ok(0) => return Err(GpuError::not_supported(NO_FANS_OF_ITS_OWN)),
            Err(error) => return Err(error.clone()),
            Ok(_) => {}
        }
        if percent < state.min_percent || percent > state.max_percent {
            return Err(GpuError::InvalidArgument {
                what: format!("a fan speed of {percent} % is outside the range, so it was not written"),
            });
        }
        state.each_fan(Some(percent), true)
    }
}

impl FansState {
    /// Sets every fan to `speed`, or gives it back (`None`), fan by fan:
    /// with `every`, every fan is tried and the first failure is the
    /// answer; without, the first failure stops it.
    fn each_fan(&mut self, speed: Option<u32>, every: bool) -> Result<(), GpuError> {
        let mut first = None;
        for fan in 0..self.policies.len() {
            let index = fan as u32;
            self.calls.push((index, speed));
            let give_back = speed.is_none();
            let fault = self.faults.iter().find(|(f, back, _)| *f == index && *back == give_back);
            if let Some((_, _, error)) = fault {
                let what = match speed {
                    Some(percent) => format!("setting fan {index} to {percent} %"),
                    None => format!("giving fan {index} back to the driver"),
                };
                let error = GpuError::other(format!("{what} failed: {error}"));
                if !every {
                    return Err(error);
                }
                first.get_or_insert(error);
                continue;
            }
            match (self.driver, speed) {
                (FanDriver::Ignores, _) => {}
                (_, None) => self.policies[fan] = DRIVER,
                (driver, Some(percent)) => {
                    self.policies[fan] = MANUAL;
                    let off = u32::from(driver == FanDriver::RoundsByOne);
                    self.targets[fan] = percent.saturating_sub(off);
                }
            }
        }
        first.map_or(Ok(()), Err)
    }
}
