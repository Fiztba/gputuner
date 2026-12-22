//! Tests of the V/F curve's reading and write, through a fake of the V/F
//! table's calls. Nothing here calls a library: the real set function is
//! never called by any test.

use std::cell::RefCell;

use gt_core::vf::{offset_shape, VfOffset};

use super::*;
use crate::nvml::clock_offsets::{clock_offset_request, decode_clock_offsets};
use crate::nvapi::vf_write::tests::laptop_tables;

/// What the get call of the graphics clock offset fills, with the range
/// `min_mhz..=max_mhz` and `current_mhz` in force.
fn graphics(min_mhz: i32, max_mhz: i32, current_mhz: i32) -> ClockOffsets {
    let mut raw = clock_offset_request(NVML_CLOCK_GRAPHICS, NVML_PSTATE_0);
    raw[12..16].copy_from_slice(&current_mhz.to_le_bytes());
    raw[16..20].copy_from_slice(&min_mhz.to_le_bytes());
    raw[20..24].copy_from_slice(&max_mhz.to_le_bytes());
    decode_clock_offsets(&raw, NVML_CLOCK_GRAPHICS, NVML_PSTATE_0).unwrap()
}

/// What the development laptop answered on 2026-12-08: -1000 to +1000 MHz,
/// at 0.
fn laptop_range() -> Result<ClockOffsets, GpuError> {
    Ok(graphics(-1000, 1000, 0))
}

/// What a fake driver does with the set call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Driver {
    /// Takes every offset as it is sent.
    Takes,
    /// Refuses the call.
    Refuses,
    /// Takes the call, and rounds every offset to the nearest 15 MHz.
    RoundsTo15,
    /// Takes the call and changes nothing.
    Ignores,
    /// Takes every offset, and changes the offset of slot 128, of another
    /// domain, too.
    ChangesAnotherSlot,
}

/// The V/F table in memory: a set changes what the next get answers, as
/// the driver chosen does. The status table's frequencies move with the
/// offsets, so that the frequency without offset stays what it was.
struct FakeTables {
    tables: RefCell<NvapiResult<VfTables>>,
    can_set: bool,
    driver: Driver,
    /// Every buffer handed to the set call.
    sets: RefCell<Vec<Vec<u8>>>,
    /// How many times the tables were read.
    reads: RefCell<usize>,
}

impl FakeTables {
    fn new(driver: Driver) -> Self {
        let (mask, status, control) = laptop_tables();
        Self {
            tables: RefCell::new(Ok(VfTables { mask, status, control })),
            can_set: true,
            driver,
            sets: RefCell::new(Vec::new()),
            reads: RefCell::new(0),
        }
    }

    fn failing(error: NvapiError) -> Self {
        let fake = Self::new(Driver::Takes);
        *fake.tables.borrow_mut() = Err(error);
        fake
    }

    fn curve(&self) -> VfCurve {
        self.tables.borrow().as_ref().unwrap().curve().unwrap()
    }

    /// Puts `offset` in slot `index` of the control table as it is, and
    /// moves the status table's frequency as the laptop's driver did: by the
    /// offset brought down to its step of 15 MHz (+10 MHz moves nothing).
    fn hold(tables: &mut VfTables, index: u32, offset: i32) {
        let at = control_delta_offset(index).unwrap();
        let was = i32::from_le_bytes(tables.control[at..at + 4].try_into().unwrap());
        tables.control[at..at + 4].copy_from_slice(&offset.to_le_bytes());
        let effective = 0x40 + index as usize * 28 + 8;
        let now = i32::from_le_bytes(tables.status[effective..effective + 4].try_into().unwrap());
        let follows = |offset: i32| offset.div_euclid(15_000) * 15_000;
        let moved = now + (follows(offset) - follows(was));
        tables.status[effective..effective + 4].copy_from_slice(&moved.to_le_bytes());
    }

    /// Moves the GPU's own frequency of slot `index` by `khz` between two
    /// reads, the offset left as it is: the status table's frequency moves
    /// with it, as the laptop's did between two days.
    fn shift_own(&self, index: u32, khz: i32) {
        let mut held = self.tables.borrow_mut();
        let tables = held.as_mut().unwrap();
        let effective = 0x40 + index as usize * 28 + 8;
        let now = i32::from_le_bytes(tables.status[effective..effective + 4].try_into().unwrap());
        tables.status[effective..effective + 4].copy_from_slice(&(now + khz).to_le_bytes());
    }
}

impl TableCalls for FakeTables {
    fn read_tables(&self) -> NvapiResult<VfTables> {
        *self.reads.borrow_mut() += 1;
        self.tables.borrow().clone()
    }

    fn can_set_table(&self) -> bool {
        self.can_set
    }

    fn set_table(&self, send: &mut [u8]) -> NvapiResult<()> {
        self.sets.borrow_mut().push(send.to_vec());
        if self.driver == Driver::Refuses {
            return Err(NvapiError::Other(-5));
        }
        if self.driver == Driver::Ignores {
            return Ok(());
        }
        let mut held = self.tables.borrow_mut();
        let tables = held.as_mut().unwrap();
        for index in 1..133 {
            let at = control_delta_offset(index).unwrap();
            let sent = i32::from_le_bytes(send[at..at + 4].try_into().unwrap());
            let offset = match self.driver {
                Driver::RoundsTo15 => (f64::from(sent) / 15_000.0).round() as i32 * 15_000,
                _ => sent,
            };
            Self::hold(tables, index, offset);
        }
        if self.driver == Driver::ChangesAnotherSlot {
            Self::hold(tables, 128, 15_000);
        }
        Ok(())
    }
}

fn every_point(offset_khz: i32) -> VfOffsets {
    let points: Vec<VfOffset> = (1..127).map(|index| VfOffset { index, offset_khz }).collect();
    VfOffsets::new(&points).unwrap()
}

#[test]
fn the_reading_takes_its_range_from_the_graphics_clock_offset() {
    let fake = FakeTables::new(Driver::Takes);
    let read = read_vf_control(&fake, laptop_range());
    assert!(read.errors.is_empty(), "{:?}", read.errors);
    assert_eq!(
        read.value,
        vec![ControlReading {
            id: ControlId::VfCurve,
            min: Some(-1_000_000),
            default: Some(0),
            max: Some(1_000_000),
            // The library's graphics clock offset, shown beside the curve.
            current: Some(0),
            writable: true,
        }]
    );
    // Get calls only: nothing was set.
    assert!(fake.sets.borrow().is_empty());
}

#[test]
fn without_the_set_call_the_curve_is_read_and_not_writable() {
    let mut fake = FakeTables::new(Driver::Takes);
    fake.can_set = false;
    let read = read_vf_control(&fake, laptop_range());
    assert!(!read.value[0].writable);
    let refused = write_vf_curve(&fake, &every_point(15_000), &laptop_range()).unwrap_err();
    assert_eq!(refused, GpuError::not_supported(NO_SET_CALL));
    assert!(fake.sets.borrow().is_empty());
}

#[test]
fn without_the_get_calls_or_a_point_there_is_no_reading() {
    let fake = FakeTables::failing(NvapiError::FunctionUnavailable("GetClockBoostTableInfo"));
    let read = read_vf_control(&fake, laptop_range());
    assert!(read.value.is_empty());
    assert_eq!(read.error_for("vf_curve"), Some(&GpuError::not_supported(NO_TABLE_CALLS)));
    let empty = vf_reading(Ok(VfCurve::default()), laptop_range(), true);
    assert!(empty.value.is_empty());
    assert_eq!(empty.error_for("vf_curve"), Some(&GpuError::not_supported(NO_POINTS)));
}

#[test]
fn without_a_range_the_reading_has_none_and_says_why() {
    let fake = FakeTables::new(Driver::Takes);
    let range = Err(range_error(NvmlError::NotSupported));
    let read = read_vf_control(&fake, range.clone());
    assert_eq!((read.value[0].min, read.value[0].max), (None, None));
    let why = read.error_for("vf_curve").unwrap().to_string();
    assert!(
        why.contains(
            "the graphics driver reports that this GPU has no graphics clock offset, so the V/F \
             curve has no range, and this app does not write a clock without a range"
        ),
        "{why}"
    );
    // And nothing is written without one.
    let refused = write_vf_curve(&fake, &every_point(15_000), &range).unwrap_err();
    assert_eq!(refused, range.unwrap_err());
    assert!(fake.sets.borrow().is_empty());
}

#[test]
fn a_driver_that_takes_the_call_holds_every_offset() {
    let fake = FakeTables::new(Driver::Takes);
    let wanted = offset_shape(&fake.curve(), 15_000).unwrap();
    write_vf_curve(&fake, &wanted, &laptop_range()).unwrap();
    assert_eq!(fake.sets.borrow().len(), 1);
    let now = fake.curve();
    assert_eq!(VfOffsets::in_force(&now), Some(wanted));
    // The frequency without offset is what it was.
    let before = laptop_tables();
    let then = crate::vf_curve::decode_curve(&before.0, &before.1, &before.2).unwrap();
    let stock = |curve: &VfCurve| curve.points.iter().map(|p| p.stock_frequency_khz).collect::<Vec<_>>();
    assert_eq!(stock(&now), stock(&then));
    // Read once right before the set call, and once after it.
    assert_eq!(*fake.reads.borrow(), 2);
}

#[test]
fn the_buffer_sent_is_the_one_read_with_only_the_offsets_changed() {
    let fake = FakeTables::new(Driver::Takes);
    let read = fake.tables.borrow().as_ref().unwrap().control.clone();
    write_vf_curve(&fake, &every_point(-25_000), &laptop_range()).unwrap();
    let sent = fake.sets.borrow()[0].clone();
    let fields: Vec<usize> = (1..127)
        .flat_map(|index| {
            let at = control_delta_offset(index).unwrap();
            at..at + 4
        })
        .collect();
    for (at, (was, is)) in read.iter().zip(&sent).enumerate() {
        if was != is {
            assert!(fields.contains(&at), "byte {at} changed outside an offset");
        }
    }
}

#[test]
fn a_driver_that_refuses_is_said_to_have_refused() {
    let fake = FakeTables::new(Driver::Refuses);
    let error = write_vf_curve(&fake, &every_point(15_000), &laptop_range()).unwrap_err();
    assert_eq!(error, GpuError::vendor_call("NVAPI", -5));
    assert_eq!(VfOffsets::in_force(&fake.curve()), Some(every_point(0)));
}

#[test]
fn a_driver_that_rounds_or_ignores_is_left_to_the_read_back() {
    // The write cannot tell: the engine's read-back of every point does.
    let rounds = FakeTables::new(Driver::RoundsTo15);
    write_vf_curve(&rounds, &every_point(20_000), &laptop_range()).unwrap();
    assert_eq!(VfOffsets::in_force(&rounds.curve()), Some(every_point(15_000)));
    let ignores = FakeTables::new(Driver::Ignores);
    write_vf_curve(&ignores, &every_point(15_000), &laptop_range()).unwrap();
    assert_eq!(VfOffsets::in_force(&ignores.curve()), Some(every_point(0)));
    assert_eq!(ignores.sets.borrow().len(), 1);
}

#[test]
fn a_driver_that_changes_a_slot_it_was_not_asked_to_fails_the_write() {
    let fake = FakeTables::new(Driver::ChangesAnotherSlot);
    let error = write_vf_curve(&fake, &every_point(15_000), &laptop_range()).unwrap_err();
    assert_eq!(
        error.to_string(),
        GpuError::other(
            "after the V/F curve was set, slot 128 of the driver's V/F table, which was not asked \
             to change, reads +15 MHz where it read 0 MHz"
        )
        .to_string()
    );
}

#[test]
fn nothing_is_sent_for_points_or_offsets_the_check_refuses() {
    let fake = FakeTables::new(Driver::Takes);
    let fewer: Vec<VfOffset> = (1..126).map(|index| VfOffset { index, offset_khz: 0 }).collect();
    let refusals = [VfOffsets::new(&fewer).unwrap(), every_point(1_001_000)];
    for offsets in refusals {
        let error = plan_vf_write(&fake, &offsets, &laptop_range()).unwrap_err();
        assert!(matches!(error, GpuError::InvalidArgument { .. }), "{error}");
        assert_eq!(write_vf_curve(&fake, &offsets, &laptop_range()).unwrap_err(), error);
    }
    assert!(fake.sets.borrow().is_empty());
    assert_eq!(
        plan_vf_write(&fake, &every_point(1_001_000), &laptop_range()).unwrap_err().to_string(),
        GpuError::InvalidArgument {
            what: "the offset of point 1 of the V/F curve, +1001 MHz, is outside the -1000 MHz to \
                   +1000 MHz the graphics driver reports now, so nothing was written"
                .into()
        }
        .to_string()
    );
    assert_eq!(plan_vf_write(&fake, &every_point(15_000), &laptop_range()), Ok(()));
    assert!(fake.sets.borrow().is_empty());
}

#[test]
fn the_write_judges_no_step_so_a_put_back_to_offsets_off_the_steps_goes_through() {
    // Another program left +10 MHz at every point; a put-back writes it
    // back as it was read. The driver keeps it, and the frequency the
    // status table reports does not move.
    let fake = FakeTables::new(Driver::Takes);
    let before = fake.curve();
    assert_eq!(plan_vf_write(&fake, &every_point(10_000), &laptop_range()), Ok(()));
    write_vf_curve(&fake, &every_point(10_000), &laptop_range()).unwrap();
    let now = fake.curve();
    assert_eq!(VfOffsets::in_force(&now), Some(every_point(10_000)));
    let reported = |curve: &VfCurve| curve.points.iter().map(|p| p.effective_frequency_khz).collect::<Vec<_>>();
    assert_eq!(reported(&now), reported(&before));
    let own = |curve: &VfCurve| curve.points.iter().map(|p| p.stock_frequency_khz).collect::<Vec<_>>();
    assert_eq!(own(&now), own(&before), "the own frequency is not taken 10 MHz lower");
    // An offset between the range brought inward to the step (+990 MHz)
    // and the library's own (+1000 MHz) is within what the write checks.
    write_vf_curve(&fake, &every_point(995_000), &laptop_range()).unwrap();
    assert_eq!(VfOffsets::in_force(&fake.curve()), Some(every_point(995_000)));
    assert_eq!(fake.sets.borrow().len(), 2);
}

#[test]
fn the_own_curve_moving_between_reads_leaves_the_offsets_and_the_step_as_they_are() {
    let fake = FakeTables::new(Driver::Takes);
    write_vf_curve(&fake, &every_point(45_000), &laptop_range()).unwrap();
    let before = fake.curve();
    for index in 100..127 {
        fake.shift_own(index, 15_000);
    }
    let now = fake.curve();
    assert_eq!(VfOffsets::in_force(&now), Some(every_point(45_000)), "no offset moved");
    assert_eq!(gt_core::vf_step_khz(&now.points), 15_000);
    for (was, is) in before.points.iter().zip(&now.points) {
        let moved = if (100..127).contains(&is.index) { 15_000 } else { 0 };
        let own = |point: &gt_core::VfPoint| point.stock_frequency_khz.map(i64::from);
        assert_eq!(own(is), own(was).map(|khz| khz + moved), "point {}", is.index);
    }
}

#[test]
fn a_shape_is_never_written_unmade() {
    use gt_core::vf::VfShapeSetting;
    let shape = VfSetting::of_shape(VfShapeSetting { offset_khz: 45_000, limit_uv: None });
    let error = offsets_to_write(&shape).unwrap_err();
    assert_eq!(
        error.to_string(),
        GpuError::InvalidArgument {
            what: "the V/F curve is written as the offset of every point; a shape is made into \
                   offsets before it is written, so nothing was written"
                .into()
        }
        .to_string()
    );
    let made = VfSetting::made(every_point(45_000), VfShapeSetting { offset_khz: 45_000, limit_uv: None });
    assert_eq!(offsets_to_write(&made), Ok(every_point(45_000)));
    assert_eq!(offsets_to_write(&VfSetting::of_points(every_point(0))), Ok(every_point(0)));
}

/// Sets every offset of `fake` to 0, as the driver does with the set call of
/// the memory clock offset.
fn take_away(fake: &FakeTables) {
    let mut held = fake.tables.borrow_mut();
    let tables = held.as_mut().unwrap();
    (1..127).for_each(|index| FakeTables::hold(tables, index, 0));
}

/// Writes `offset_khz` to every point and forgets that it was asked.
fn holding(offset_khz: i32) -> FakeTables {
    let fake = FakeTables::new(Driver::Takes);
    write_vf_curve(&fake, &every_point(offset_khz), &laptop_range()).unwrap();
    fake.sets.borrow_mut().clear();
    fake
}

#[test]
fn the_curve_is_written_again_when_the_memory_clock_offset_took_it_away() {
    // At once, and a moment later: it is looked at until it is gone.
    for looks_before in [0, 3] {
        let fake = holding(-15_000);
        let mut pauses = 0;
        let pause = |_| {
            pauses += 1;
            if pauses == looks_before {
                take_away(&fake);
            }
        };
        let write = || {
            if looks_before == 0 {
                take_away(&fake);
            }
            Ok(())
        };
        keeping_the_curve(Some(&fake), laptop_range, pause, write).unwrap();
        assert_eq!(VfOffsets::in_force(&fake.curve()), Some(every_point(-15_000)));
        assert_eq!((fake.sets.borrow().len(), pauses), (1, looks_before));
    }
}

#[test]
fn a_curve_without_offsets_or_one_that_stays_is_not_written() {
    // The curve the GPU came with: nothing to keep, and nothing waited.
    let own = FakeTables::new(Driver::Takes);
    keeping_the_curve(Some(&own), laptop_range, |_| panic!("no wait"), || Ok(())).unwrap();
    // A driver that leaves the offsets: looked at for a second.
    let stays = holding(15_000);
    let mut waited = Duration::ZERO;
    keeping_the_curve(Some(&stays), laptop_range, |time| waited += time, || Ok(())).unwrap();
    assert_eq!(waited, Duration::from_secs(1));
    assert!(own.sets.borrow().is_empty() && stays.sets.borrow().is_empty());
    // No table to look at: only the write itself.
    let mut written = false;
    let write = || {
        written = true;
        Ok(())
    };
    keeping_the_curve(None::<&FakeTables>, laptop_range, |_| panic!("no wait"), write).unwrap();
    assert!(written);
}

#[test]
fn a_memory_clock_offset_that_fails_leaves_the_curve_and_a_curve_that_fails_is_said() {
    let fake = holding(15_000);
    let refused = keeping_the_curve(Some(&fake), laptop_range, |_| {}, || Err(GpuError::DeviceNotFound));
    assert_eq!(refused, Err(GpuError::DeviceNotFound));
    assert!(fake.sets.borrow().is_empty());

    let mut fake = holding(15_000);
    fake.driver = Driver::Refuses;
    let write = || {
        take_away(&fake);
        Ok(())
    };
    let error = keeping_the_curve(Some(&fake), laptop_range, |_| {}, write).unwrap_err().to_string();
    assert!(
        error.contains("the driver took the offsets of the V/F curve away, and they could not be"),
        "{error}"
    );
}
