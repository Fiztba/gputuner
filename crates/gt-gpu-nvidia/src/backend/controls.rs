//! The controls of an NVIDIA GPU: reading them, and the one write.
//!
//! The only control so far is the GPU temperature limit. Its range and
//! default come from the thermal policy info and its current value from the
//! thermal policy limit, both read through NVAPI. The write goes through
//! [`crate::nvapi::tuning`], the only place in this crate that changes
//! driver state.

use gt_core::backend::{ItemError, Partial};
use gt_core::control::{ControlId, ControlReading, TuningValues};
use gt_core::error::GpuError;

use super::{via, NvidiaBackend};
use crate::nvapi::sensors::ThermalPolicyInfo;

/// Builds the reading of the GPU temperature limit from what the two reads
/// came to. A read that failed leaves its values `None` and is explained
/// under the control's wire name. Pure.
pub(super) fn temp_limit_reading(
    info: Result<ThermalPolicyInfo, GpuError>,
    current: Result<i32, GpuError>,
    writable: bool,
) -> Partial<Vec<ControlReading>> {
    let item = ControlId::GpuTempLimit.as_str();
    let mut errors = Vec::new();
    let mut keep = |error: GpuError| errors.push(ItemError::new(item, error));
    let info = info.map_err(&mut keep).ok();
    let current = current.map_err(&mut keep).ok();
    let reading = ControlReading {
        id: ControlId::GpuTempLimit,
        min: info.map(|i| i64::from(i.min_mc)),
        default: info.map(|i| i64::from(i.default_mc)),
        max: info.map(|i| i64::from(i.max_mc)),
        current: current.map(i64::from),
        writable,
    };
    Partial::with_errors(vec![reading], errors)
}

impl NvidiaBackend {
    /// Reads the controls as they are now. Get calls only, and one lookup
    /// of whether the driver offers the set call.
    pub(super) fn read_control_readings(&self) -> Partial<Vec<ControlReading>> {
        let libs = self.lock();
        let gpu = self.nvapi_gpu(&libs);
        let info = via(&gpu, |g| g.thermal_policy_info());
        let current = via(&gpu, |g| g.thermal_policy_limit_mc());
        let writable = gpu.as_ref().is_ok_and(|g| g.can_set_thermal_policy_limit());
        temp_limit_reading(info, current, writable)
    }

    /// Writes the controls `values` names. **Writes to the driver.** The
    /// library lock is held from the read of the limit buffer to the set
    /// call, so no other call of this process comes between the two.
    pub(super) fn write_controls(&self, values: &TuningValues) -> Result<(), GpuError> {
        let Some(limit_mc) = values.gpu_temp_limit_mc else { return Ok(()) };
        let libs = self.lock();
        let gpu = self.nvapi_gpu(&libs)?;
        gpu.set_thermal_policy_limit_mc(limit_mc)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gt_core::backend::GpuBackend;
    use gt_core::identity::GpuId;

    const INFO: ThermalPolicyInfo =
        ThermalPolicyInfo { min_mc: 75_000, default_mc: 87_000, max_mc: 90_000 };

    #[test]
    fn the_reading_carries_range_default_and_current() {
        let read = temp_limit_reading(Ok(INFO), Ok(84_000), true);
        assert!(read.is_complete());
        let expected = ControlReading {
            id: ControlId::GpuTempLimit,
            min: Some(75_000),
            default: Some(87_000),
            max: Some(90_000),
            current: Some(84_000),
            writable: true,
        };
        assert_eq!(read.value, [expected]);
    }

    #[test]
    fn a_read_that_failed_leaves_none_and_says_why() {
        let lost = GpuError::DeviceNotFound;
        let no_range = temp_limit_reading(Err(lost.clone()), Ok(87_000), true);
        let [reading] = &no_range.value[..] else { panic!("one reading") };
        assert_eq!((reading.min, reading.default, reading.max), (None, None, None));
        assert_eq!(reading.current, Some(87_000));
        assert_eq!(no_range.error_for("gpu_temp_limit"), Some(&lost));

        let no_current = temp_limit_reading(Ok(INFO), Err(lost.clone()), false);
        let [reading] = &no_current.value[..] else { panic!("one reading") };
        assert_eq!((reading.min, reading.current), (Some(75_000), None));
        assert!(!reading.writable);

        // Nothing is ever replaced by zero, and both failures are kept.
        let nothing = temp_limit_reading(Err(lost.clone()), Err(lost), false);
        let [reading] = &nothing.value[..] else { panic!("one reading") };
        assert_eq!((reading.min, reading.max, reading.current), (None, None, None));
        assert_eq!(nothing.errors.len(), 2);
    }

    #[test]
    fn reading_the_controls_of_this_machine_is_consistent() {
        // Machine independent: whatever is fitted here, a reading is either
        // complete and ordered, or explained. Read-only.
        for b in NvidiaBackend::open_all() {
            let read = b.read_controls(b.id());
            let [reading] = &read.value[..] else { panic!("one control: {:?}", read.value) };
            assert_eq!(reading.id, ControlId::GpuTempLimit);
            if read.is_complete() {
                assert!(reading.min <= reading.default && reading.default <= reading.max);
                assert!(reading.current.is_some());
            } else {
                assert!(read.error_for("gpu_temp_limit").is_some());
            }
            // The capability list still says read-only: controls carry the
            // write state.
            let caps = b.capabilities(b.id()).value;
            assert!(!caps.is_writable(gt_core::CapabilityId::ThermalLimit));
        }
    }

    #[test]
    fn the_controls_of_a_foreign_gpu_id_are_not_read() {
        for b in NvidiaBackend::open_all() {
            let read = b.read_controls(&GpuId::new("someone-else"));
            assert!(read.value.is_empty());
            assert_eq!(read.error_for("controls"), Some(&GpuError::DeviceNotFound));
        }
    }
}
