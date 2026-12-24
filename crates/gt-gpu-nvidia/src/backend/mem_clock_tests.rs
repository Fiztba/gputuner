//! Tests of the memory clock offset's reading and write, through a fake of
//! the two NVML calls. Nothing here calls a library: the real set function
//! is never called by any test.

use std::cell::{Cell, RefCell};

use super::*;
use crate::nvml::clock_offsets::{clock_offset_request, decode_clock_offsets};
use crate::nvml::write::clock_offsets_to_send;

/// The structure the get call fills for the memory clock at state 0, with
/// the range `min_mhz..=max_mhz` and `current_mhz` in force.
fn filled(min_mhz: i32, max_mhz: i32, current_mhz: i32) -> ClockOffsets {
    let mut raw = clock_offset_request(NVML_CLOCK_MEM, NVML_PSTATE_0);
    raw[12..16].copy_from_slice(&current_mhz.to_le_bytes());
    raw[16..20].copy_from_slice(&min_mhz.to_le_bytes());
    raw[20..24].copy_from_slice(&max_mhz.to_le_bytes());
    decode_clock_offsets(&raw, NVML_CLOCK_MEM, NVML_PSTATE_0).unwrap()
}

/// What a laptop GPU answered: -2000 to +6000 MHz of the library's, at 0.
fn laptop() -> ClockOffsets {
    filled(-2000, 6000, 0)
}

/// The two calls in memory. A set changes the present offset the next get
/// answers, unless it is made to fail.
struct FakeCalls {
    held: RefCell<Result<ClockOffsets, NvmlError>>,
    can_set: bool,
    set_answer: Option<NvmlError>,
    reads: Cell<usize>,
    /// Every structure handed to the set call, with the offset asked for.
    sets: RefCell<Vec<([u8; 24], i32)>>,
}

impl FakeCalls {
    fn new(held: ClockOffsets) -> Self {
        Self {
            held: RefCell::new(Ok(held)),
            can_set: true,
            set_answer: None,
            reads: Cell::new(0),
            sets: RefCell::new(Vec::new()),
        }
    }

    fn failing(error: NvmlError) -> Self {
        let fake = Self::new(laptop());
        *fake.held.borrow_mut() = Err(error);
        fake
    }
}

impl OffsetCalls for FakeCalls {
    fn read_offsets(&self) -> NvmlResult<ClockOffsets> {
        self.reads.set(self.reads.get() + 1);
        self.held.borrow().clone()
    }

    fn can_set_offsets(&self) -> bool {
        self.can_set
    }

    fn set_offset(&self, read: &ClockOffsets, offset_mhz: i32) -> NvmlResult<()> {
        let send = clock_offsets_to_send(read, offset_mhz);
        self.sets.borrow_mut().push((send, offset_mhz));
        if let Some(error) = &self.set_answer {
            return Err(error.clone());
        }
        let now = decode_clock_offsets(&send, NVML_CLOCK_MEM, NVML_PSTATE_0);
        *self.held.borrow_mut() = now;
        Ok(())
    }
}

#[test]
fn the_reading_is_half_the_librarys_range_with_a_default_of_zero() {
    let read = read_mem_clock(&FakeCalls::new(laptop()));
    assert!(read.is_complete());
    let expected = ControlReading {
        id: ControlId::MemClockOffset,
        min: Some(-1_000_000),
        default: Some(0),
        max: Some(3_000_000),
        current: Some(0),
        writable: true,
    };
    assert_eq!(read.value, [expected]);
    // The present offset, signed; and not writable without the set call.
    let mut fake = FakeCalls::new(filled(-2000, 6000, -150));
    fake.can_set = false;
    let read = read_mem_clock(&fake);
    assert_eq!(read.value[0].current, Some(-75_000));
    assert!(!read.value[0].writable);
    // A range whose two ends are equal is read as it is: the engine shows
    // it as read-only.
    let read = read_mem_clock(&FakeCalls::new(filled(0, 0, 0)));
    assert_eq!((read.value[0].min, read.value[0].max), (Some(0), Some(0)));
}

#[test]
fn a_library_without_the_call_or_that_does_not_support_it_is_an_answer_with_its_reason() {
    let cases = [
        (NvmlError::FunctionUnavailable("nvmlDeviceGetClockOffsets"), NO_GET_CALL),
        (NvmlError::NotSupported, NOT_SUPPORTED),
        (NvmlError::VersionNotAccepted, GET_VERSION_REFUSED),
    ];
    for (error, sentence) in cases {
        let read = read_mem_clock(&FakeCalls::failing(error));
        assert!(read.value.is_empty());
        assert_eq!(read.error_for("mem_clock_offset"), Some(&GpuError::not_supported(sentence)));
    }
    // Any other failure is a read that failed, as for any NVML call.
    let read = read_mem_clock(&FakeCalls::failing(NvmlError::GpuLost));
    assert!(read.value.is_empty());
    assert_eq!(read.error_for("mem_clock_offset"), Some(&GpuError::DeviceNotFound));
    let read = read_mem_clock(&FakeCalls::failing(NvmlError::Other(999)));
    assert_eq!(read.error_for("mem_clock_offset"), Some(&GpuError::vendor_call("NVML", 999)));
}

#[test]
fn a_write_reads_checks_the_range_and_hands_back_what_was_read_with_one_field_changed() {
    let fake = FakeCalls::new(laptop());
    assert_eq!(write_mem_clock_offset(&fake, 150_000), Ok(()));
    // Read once, immediately before the set.
    assert_eq!(fake.reads.get(), 1);
    let sets = fake.sets.borrow().clone();
    // The library's number is twice the clock's.
    let [(send, offset_mhz)] = sets[..] else { panic!("one set: {sets:?}") };
    assert_eq!(offset_mhz, 300);
    let was = laptop();
    let was = was.as_bytes();
    assert_eq!(send[..12], was[..12]);
    assert_eq!(&send[12..16], &300_i32.to_le_bytes());
    assert_eq!(send[16..], was[16..]);
    // Nothing is read back here; what the fake holds now is the new value.
    assert_eq!(read_mem_clock(&fake).value[0].current, Some(150_000));

    // Below zero, and the ends of the range, are values like any other.
    // So is half a MHz, which another program may have left.
    for value_khz in [-200_000, -1_000_000, 3_000_000, 600_500, 0] {
        let fake = FakeCalls::new(laptop());
        assert_eq!(write_mem_clock_offset(&fake, value_khz), Ok(()), "{value_khz}");
        assert_eq!(fake.sets.borrow()[0].1, value_khz / 500);
    }
}

#[test]
fn a_write_outside_the_range_read_now_or_off_the_librarys_steps_sets_nothing() {
    let fake = FakeCalls::new(laptop());
    let refused = write_mem_clock_offset(&fake, 3_001_000).unwrap_err();
    let text = "invalid argument: +3001 MHz is outside the -1000 MHz to +3000 MHz the graphics \
                driver reports for the memory clock offset now, so it was not written";
    assert_eq!(refused.to_string(), text);
    assert!(write_mem_clock_offset(&fake, -1_001_000).is_err());
    assert!(fake.sets.borrow().is_empty());

    // No number of the library's: refused before anything is asked of the library.
    let fake = FakeCalls::new(laptop());
    let refused = write_mem_clock_offset(&fake, 150_250).unwrap_err();
    let text = "invalid argument: +150.25 MHz is not a whole number of half MHz, and the memory \
                clock offset is set in those";
    assert_eq!(refused.to_string(), text);
    assert_eq!(fake.reads.get(), 0);
    assert!(fake.sets.borrow().is_empty());

    // The range is the one read now, not one read earlier.
    let fake = FakeCalls::new(filled(-500, 500, 0));
    assert!(write_mem_clock_offset(&fake, 600_000).is_err());
    assert!(fake.sets.borrow().is_empty());
}

#[test]
fn a_write_without_the_set_call_or_the_get_call_sets_nothing_and_says_why() {
    let mut fake = FakeCalls::new(laptop());
    fake.can_set = false;
    let refused = write_mem_clock_offset(&fake, 150_000);
    assert_eq!(refused, Err(GpuError::not_supported(NO_SET_CALL)));
    assert_eq!(fake.reads.get(), 0);
    assert!(fake.sets.borrow().is_empty());

    let fake = FakeCalls::failing(NvmlError::NotSupported);
    assert_eq!(write_mem_clock_offset(&fake, 150_000), Err(GpuError::not_supported(NOT_SUPPORTED)));
    assert!(fake.sets.borrow().is_empty());
    let fake = FakeCalls::failing(NvmlError::GpuLost);
    assert_eq!(write_mem_clock_offset(&fake, 150_000), Err(GpuError::DeviceNotFound));
    assert!(fake.sets.borrow().is_empty());
}

#[test]
fn a_set_the_driver_refuses_is_said_in_plain_words() {
    let label_cases = [
        (
            NvmlError::NoPermission,
            "access denied: the graphics driver answered \"no permission\" to setting the memory \
             clock offset, as it does to a process without administrator rights",
        ),
        (
            NvmlError::VersionNotAccepted,
            "not supported on this hardware: the graphics driver does not accept this app's \
             version of the call that sets the memory clock offset",
        ),
        (
            NvmlError::NotSupported,
            "not supported on this hardware: the graphics driver answered that setting the memory \
             clock offset is not supported on this GPU",
        ),
        (
            NvmlError::InvalidArgument,
            "invalid argument: the graphics driver refused the value given for the memory clock \
             offset",
        ),
        (NvmlError::GpuLost, "GPU not found"),
    ];
    for (error, text) in label_cases {
        let mut fake = FakeCalls::new(laptop());
        fake.set_answer = Some(error);
        let refused = write_mem_clock_offset(&fake, 150_000).unwrap_err();
        assert_eq!(refused.to_string(), text);
        // The set was asked for once, and the value in force is unchanged.
        assert_eq!(fake.sets.borrow().len(), 1);
        assert_eq!(read_mem_clock(&fake).value[0].current, Some(0));
    }
}

#[test]
fn code_25_and_code_2_have_errors_of_their_own() {
    assert_eq!(crate::nvml::map_return_code(25), Err(NvmlError::VersionNotAccepted));
    assert_eq!(crate::nvml::map_return_code(2), Err(NvmlError::InvalidArgument));
    let text = NvmlError::VersionNotAccepted.to_string();
    assert_eq!(text, "the driver does not accept this app's version of the call");
    assert!(matches!(GpuError::from(NvmlError::VersionNotAccepted), GpuError::NotSupported { .. }));
}
