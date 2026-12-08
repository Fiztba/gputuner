//! Tests of the fans' reading and write, through a fake of NVML's fan
//! calls. Nothing here calls a library: no real set function is ever called
//! by any test.

use std::cell::RefCell;

use gt_core::fans::{present, FanPolicy, Present};

use super::*;

/// Which fan call a fault is put on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    Policy,
    Target,
    SetSpeed,
    SetDefault,
}

/// How the fake driver answers a set that succeeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Driver {
    /// Takes the speed as it is.
    Exact,
    /// Drives the fan one percent under the speed it was given.
    RoundsByOne,
    /// Answers success and changes nothing.
    Ignores,
}

/// The fan calls in memory: a count, a range, per-fan policy and target.
/// A set changes what the next read answers, as `driver` says, unless a
/// fault is put on that call for that fan.
struct FakeFans {
    count: Result<u32, NvmlError>,
    range: Result<(u32, u32), NvmlError>,
    policies: RefCell<Vec<u32>>,
    targets: RefCell<Vec<u32>>,
    can_speed: bool,
    can_default: bool,
    driver: Driver,
    faults: Vec<(Call, u32, NvmlError)>,
    /// Every set call made: the fan and the speed (`None` for a give-back).
    sets: RefCell<Vec<(u32, Option<u32>)>>,
}

impl FakeFans {
    /// `count` fans under the driver's control at 40 %, range 30 to 100 %.
    fn new(count: u32) -> Self {
        Self {
            count: Ok(count),
            range: Ok((30, 100)),
            policies: RefCell::new(vec![0; count as usize]),
            targets: RefCell::new(vec![40; count as usize]),
            can_speed: true,
            can_default: true,
            driver: Driver::Exact,
            faults: Vec::new(),
            sets: RefCell::new(Vec::new()),
        }
    }

    fn fault(&self, call: Call, fan: u32) -> Option<NvmlError> {
        self.faults.iter().find(|(c, f, _)| *c == call && *f == fan).map(|(_, _, e)| e.clone())
    }

    fn at(&self, fan: u32, values: &RefCell<Vec<u32>>) -> NvmlResult<u32> {
        values.borrow().get(fan as usize).copied().ok_or(NvmlError::InvalidArgument)
    }
}

impl FanCalls for FakeFans {
    fn fan_count(&self) -> NvmlResult<u32> {
        self.count.clone()
    }

    fn fan_range(&self) -> NvmlResult<(u32, u32)> {
        self.range.clone()
    }

    fn fan_policy(&self, fan: u32) -> NvmlResult<u32> {
        match self.fault(Call::Policy, fan) {
            Some(error) => Err(error),
            None => self.at(fan, &self.policies),
        }
    }

    fn fan_target(&self, fan: u32) -> NvmlResult<u32> {
        match self.fault(Call::Target, fan) {
            Some(error) => Err(error),
            None => self.at(fan, &self.targets),
        }
    }

    fn can_set_speed(&self) -> bool {
        self.can_speed
    }

    fn can_set_default(&self) -> bool {
        self.can_default
    }

    fn set_speed(&self, fan: u32, percent: u32) -> NvmlResult<()> {
        self.sets.borrow_mut().push((fan, Some(percent)));
        if let Some(error) = self.fault(Call::SetSpeed, fan) {
            return Err(error);
        }
        let driven = match self.driver {
            Driver::Exact => percent,
            Driver::RoundsByOne => percent - 1,
            Driver::Ignores => return Ok(()),
        };
        self.policies.borrow_mut()[fan as usize] = 1;
        self.targets.borrow_mut()[fan as usize] = driven;
        Ok(())
    }

    fn set_default(&self, fan: u32) -> NvmlResult<()> {
        self.sets.borrow_mut().push((fan, None));
        if let Some(error) = self.fault(Call::SetDefault, fan) {
            return Err(error);
        }
        if self.driver != Driver::Ignores {
            self.policies.borrow_mut()[fan as usize] = 0;
        }
        Ok(())
    }
}

/// What `write_controls` does with the fans: the plan, then the write.
fn write_fans(calls: &FakeFans, setting: &FanSetting) -> Result<(), GpuError> {
    let plan = plan_fan_write(calls, setting)?;
    write_fan_plan(calls, plan)
}

#[test]
fn the_control_is_the_range_in_percent_with_no_present_number() {
    let read = read_fans_control(&FakeFans::new(2));
    assert!(read.errors.is_empty());
    assert_eq!(
        read.value,
        vec![ControlReading {
            id: ControlId::Fans,
            min: Some(30),
            default: None,
            max: Some(100),
            current: None,
            writable: true,
        }]
    );
    // Writable only where both set calls are exported.
    let fake = FakeFans { can_default: false, ..FakeFans::new(2) };
    assert!(!read_fans_control(&fake).value[0].writable);
    let fake = FakeFans { can_speed: false, ..FakeFans::new(2) };
    assert!(!read_fans_control(&fake).value[0].writable);
}

#[test]
fn a_gpu_without_fans_or_without_a_count_has_no_reading_and_says_why() {
    let read = read_fans_control(&FakeFans::new(0));
    assert!(read.value.is_empty());
    assert_eq!(read.errors[0].item, "fans");
    assert_eq!(read.errors[0].error, GpuError::not_supported("this GPU reports no fans of its own"));
    let fake = FakeFans { count: Err(NvmlError::GpuLost), ..FakeFans::new(1) };
    let read = read_fans_control(&fake);
    assert!(read.value.is_empty());
    assert_eq!(read.errors[0].error, GpuError::DeviceNotFound);
    let fake = FakeFans { range: Err(NvmlError::NotSupported), ..FakeFans::new(1) };
    assert!(read_fans_control(&fake).value.is_empty());
    assert_eq!(read_fans(&FakeFans::new(0)), Err(GpuError::not_supported(NO_FANS_OF_ITS_OWN)));
}

#[test]
fn the_read_holds_every_fans_policy_and_target_or_its_error() {
    let fake = FakeFans::new(2);
    fake.policies.borrow_mut()[1] = 7;
    let fake = FakeFans { faults: vec![(Call::Target, 1, NvmlError::NotSupported)], ..fake };
    let read = read_fans(&fake).unwrap();
    assert_eq!((read.min_percent, read.max_percent), (30, 100));
    assert_eq!(read.fans[0].policy, Ok(FanPolicy::Driver));
    assert_eq!(read.fans[0].target_percent, Ok(40));
    assert_eq!(read.fans[1].policy, Ok(FanPolicy::Unknown(7)));
    assert!(read.fans[1].target_percent.is_err());
    // No more than sixteen fans are read.
    let many = FakeFans { count: Ok(40), ..FakeFans::new(40) };
    assert_eq!(read_fans(&many).unwrap().fans.len(), 16);
}

#[test]
fn automatic_gives_every_fan_back_and_fixed_and_max_set_every_fan() {
    let fake = FakeFans::new(2);
    write_fans(&fake, &FanSetting::Fixed { percent: 60 }).unwrap();
    assert_eq!(*fake.sets.borrow(), vec![(0, Some(60)), (1, Some(60))]);
    assert_eq!(present(&read_fans(&fake).unwrap()), Present::One(FanSetting::Fixed { percent: 60 }));
    write_fans(&fake, &FanSetting::Max).unwrap();
    assert_eq!(fake.sets.borrow()[2..], [(0, Some(100)), (1, Some(100))]);
    write_fans(&fake, &FanSetting::Automatic).unwrap();
    assert_eq!(fake.sets.borrow()[4..], [(0, None), (1, None)]);
    assert_eq!(present(&read_fans(&fake).unwrap()), Present::One(FanSetting::Automatic));
    // The top of the range is the one read now.
    let narrow = FakeFans { range: Ok((20, 85)), ..FakeFans::new(1) };
    write_fans(&narrow, &FanSetting::Max).unwrap();
    assert_eq!(*narrow.sets.borrow(), vec![(0, Some(85))]);
}

#[test]
fn what_can_be_refused_beforehand_is_refused_before_any_fan_is_touched() {
    let refused = |fake: &FakeFans, setting: FanSetting| {
        let error = write_fans(fake, &setting).unwrap_err();
        assert!(fake.sets.borrow().is_empty(), "{error}");
        error
    };
    let curve = FanSetting::Curve {
        points: gt_core::fans::FanCurve::new(&[
            gt_core::fans::FanPoint { temp_mc: 40_000, percent: 30 },
            gt_core::fans::FanPoint { temp_mc: 80_000, percent: 100 },
        ])
        .unwrap(),
    };
    // Run by the engine's loop, one speed at a time: never written as such.
    assert_eq!(refused(&FakeFans::new(1), curve), GpuError::not_supported(RUN_BY_THE_LOOP));
    let target = FanSetting::Target { temp_mc: 70_000, floor_percent: None };
    assert_eq!(refused(&FakeFans::new(1), target), GpuError::not_supported(RUN_BY_THE_LOOP));
    let error = refused(&FakeFans::new(1), FanSetting::Fixed { percent: 20 });
    assert_eq!(
        error.to_string(),
        "invalid argument: a fan speed of 20 % is outside the 30 % to 100 % the graphics driver \
         reports for the fans now, so it was not written"
    );
    assert_eq!(
        refused(&FakeFans::new(0), FanSetting::Automatic),
        GpuError::not_supported(NO_FANS_OF_ITS_OWN)
    );
    let no_speed = FakeFans { can_speed: false, ..FakeFans::new(1) };
    assert_eq!(refused(&no_speed, FanSetting::Max), GpuError::not_supported(NO_SPEED_CALL));
    // Giving the fans back needs only its own call.
    assert!(write_fans(&no_speed, &FanSetting::Automatic).is_ok());
    let no_default = FakeFans { can_default: false, ..FakeFans::new(1) };
    assert_eq!(
        refused(&no_default, FanSetting::Automatic),
        GpuError::not_supported(NO_DEFAULT_CALL)
    );
    let unread = FakeFans { range: Err(NvmlError::NotSupported), ..FakeFans::new(1) };
    refused(&unread, FanSetting::Fixed { percent: 60 });
}

#[test]
fn a_fan_whose_call_fails_stops_the_write_and_is_named() {
    // A driver that takes the first fan and refuses the second.
    let fake = FakeFans {
        faults: vec![(Call::SetSpeed, 1, NvmlError::InvalidArgument)],
        ..FakeFans::new(3)
    };
    let error = write_fans(&fake, &FanSetting::Fixed { percent: 60 }).unwrap_err();
    assert_eq!(
        error,
        GpuError::InvalidArgument { what: "the graphics driver refused setting fan 1 to 60 %".into() }
    );
    assert_eq!(*fake.sets.borrow(), vec![(0, Some(60)), (1, Some(60))], "fan 2 is not touched");
    let read = read_fans(&fake).unwrap();
    assert!(matches!(present(&read), Present::NotOne(_)));

    let fake = FakeFans {
        faults: vec![(Call::SetDefault, 0, NvmlError::NoPermission)],
        ..FakeFans::new(2)
    };
    let error = write_fans(&fake, &FanSetting::Automatic).unwrap_err();
    assert!(error.to_string().contains("\"no permission\" to giving fan 0 back to the driver"));
    // The other codes the reference lists, each naming the fan.
    for (code, words) in [
        (NvmlError::Other(1), "setting fan 0 to 60 % failed: NVML failed with vendor status 1"),
        (NvmlError::NotSupported, "setting fan 0 to 60 % is not supported on this GPU"),
        (
            NvmlError::GpuLost,
            "setting fan 0 to 60 % failed: the graphics driver answered that the GPU is lost, as it \
             does when the GPU has stopped answering or the adapter is being restarted",
        ),
        (NvmlError::Other(999), "setting fan 0 to 60 % failed: NVML failed with vendor status 999"),
    ] {
        let text = set_error(0, Some(60), code).to_string();
        assert!(text.contains(words), "{text}");
    }
    let lost = set_error(1, None, NvmlError::GpuLost).to_string();
    assert!(lost.contains("giving fan 1 back to the driver failed: the graphics driver answered that the GPU is lost"), "{lost}");
}

#[test]
fn a_give_back_tries_every_fan_after_one_failed_and_reports_the_first_failure() {
    let fake = FakeFans {
        faults: vec![
            (Call::SetDefault, 0, NvmlError::NotSupported),
            (Call::SetDefault, 2, NvmlError::GpuLost),
        ],
        ..FakeFans::new(3)
    };
    fake.policies.borrow_mut().iter_mut().for_each(|p| *p = 1);
    let error = write_fans(&fake, &FanSetting::Automatic).unwrap_err();
    assert_eq!(*fake.sets.borrow(), vec![(0, None), (1, None), (2, None)], "every fan was tried");
    assert_eq!(
        error,
        GpuError::not_supported(
            "the graphics driver answered that giving fan 0 back to the driver is not supported on \
             this GPU"
        ),
        "the first failure"
    );
    assert_eq!(*fake.policies.borrow(), vec![1, 0, 1], "fan 1, which answered, is with the driver");
}

#[test]
fn the_loops_speed_is_checked_against_the_range_and_reaches_every_fan_that_answers() {
    let fake = FakeFans::new(3);
    write_fan_speed(&fake, 55).unwrap();
    assert_eq!(*fake.sets.borrow(), vec![(0, Some(55)), (1, Some(55)), (2, Some(55))]);
    assert_eq!(present(&read_fans(&fake).unwrap()), Present::One(FanSetting::Fixed { percent: 55 }));
    // Outside the range read now: refused before any fan is touched.
    let narrow = FakeFans { range: Ok((30, 80)), ..FakeFans::new(2) };
    let error = write_fan_speed(&narrow, 100).unwrap_err();
    assert!(error.to_string().contains("a fan speed of 100 % is outside the 30 % to 80 %"), "{error}");
    assert!(narrow.sets.borrow().is_empty());
    let no_call = FakeFans { can_speed: false, ..FakeFans::new(2) };
    assert_eq!(write_fan_speed(&no_call, 60), Err(GpuError::not_supported(NO_SPEED_CALL)));
    assert_eq!(write_fan_speed(&FakeFans::new(0), 60), Err(GpuError::not_supported(NO_FANS_OF_ITS_OWN)));
    // A fan that refuses does not keep the guard's maximum from the others.
    let fake = FakeFans { faults: vec![(Call::SetSpeed, 0, NvmlError::InvalidArgument)], ..FakeFans::new(3) };
    let error = write_fan_speed(&fake, 100).unwrap_err();
    assert_eq!(error, GpuError::InvalidArgument { what: "the graphics driver refused setting fan 0 to 100 %".into() });
    assert_eq!(*fake.sets.borrow(), vec![(0, Some(100)), (1, Some(100)), (2, Some(100))]);
    assert_eq!(*fake.targets.borrow(), vec![40, 100, 100]);
}

#[test]
fn a_driver_that_rounds_or_ignores_shows_in_the_next_read() {
    let rounds = FakeFans { driver: Driver::RoundsByOne, ..FakeFans::new(2) };
    write_fans(&rounds, &FanSetting::Fixed { percent: 60 }).unwrap();
    let read = read_fans(&rounds).unwrap();
    assert_eq!(read.fans[0].target_percent, Ok(59));
    assert_eq!(
        gt_core::fans::in_place(&FanSetting::Fixed { percent: 60 }, &read),
        gt_core::fans::InPlace::Yes(Some(
            "the fans were set to 60 % and fan 0 reads 59 %, fan 1 reads 59 %: taken as in place, \
             since a driver may round a speed by one percent"
                .into()
        ))
    );
    let ignores = FakeFans { driver: Driver::Ignores, ..FakeFans::new(2) };
    write_fans(&ignores, &FanSetting::Fixed { percent: 60 }).unwrap();
    let read = read_fans(&ignores).unwrap();
    assert_eq!(present(&read), Present::One(FanSetting::Automatic));
}
