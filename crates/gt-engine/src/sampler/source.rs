//! Where the sampler's system samples come from: the seam tests fill with
//! their own readings, and the real source on Windows.

use gt_core::identity::PowerSource;
use gt_core::SystemSample;

use super::{CpuMeter, VoltageMeter, NO_CPU_METER, NO_VOLTAGE_METER};
use crate::budget::BusyMeter;

/// Where system samples (mains and battery) come from. A trait so tests can
/// supply readings; the real one is [`PlatformSystemSource`].
pub trait SystemSource: Send + Sync {
    /// Reads the machine's power state for a sample stamped `timestamp_ms`.
    /// `Err` carries a short human-readable reason when the machine would
    /// not answer at all; a reading that is merely missing is `None` inside
    /// an `Ok` sample.
    fn read(&self, timestamp_ms: u64) -> Result<SystemSample, String>;

    /// Whether the machine runs on mains, and nothing else: asked several
    /// times a second. `None` when it cannot be told. The default is
    /// [`SystemSource::read`]'s word. Only reads.
    fn on_mains(&self) -> Option<bool> {
        self.read(0).ok().and_then(|sample| sample.on_ac)
    }

    /// Opens the meter of the CPU package's draw: once when the sampler
    /// starts, and again when it keeps failing. `Err` is the reason, in a
    /// sentence, why there is none. The default is a source with no such
    /// meter ([`NO_CPU_METER`]). Only reads.
    fn open_cpu_meter(&self) -> Result<Box<dyn CpuMeter>, String> {
        Err(NO_CPU_METER.to_owned())
    }

    /// Opens the reader of the battery's voltage: once when the sampler
    /// starts, and again when it keeps failing. `Err` is the reason, in a
    /// sentence, why there is none. The default is a source with no such
    /// reader ([`NO_VOLTAGE_METER`]). Only reads.
    fn open_voltage_meter(&self) -> Result<Box<dyn VoltageMeter>, String> {
        Err(NO_VOLTAGE_METER.to_owned())
    }

    /// Opens the meter of how busy the logical processors are, which a
    /// calibration reads while its load runs. `Err` is the reason, in a
    /// sentence, why there is none; the default is a source with none
    /// ([`NO_BUSY_METER`]). Only reads.
    fn open_busy_meter(&self) -> Result<Box<dyn BusyMeter>, String> {
        Err(NO_BUSY_METER.to_owned())
    }

    /// Opens the reader of each logical processor's speed: only while the
    /// adapter power budget is on. `Err` is the reason, in a sentence, why
    /// there is none; the default is a source with none
    /// ([`super::NO_SPEED_METER`]). Only reads.
    fn open_speed_meter(&self) -> Result<Box<dyn super::SpeedMeter>, String> {
        Err(super::NO_SPEED_METER.to_owned())
    }

    /// The machine's groups of cores, which the speeds are mapped to. The
    /// default is a source that cannot tell. Only reads.
    fn core_groups(&self) -> Result<Vec<gt_core::cpu_cap::CoreGroup>, String> {
        Err(super::NO_SPEED_METER.to_owned())
    }
}

/// The reason for a system source that does not read how busy the
/// processors are.
pub const NO_BUSY_METER: &str = "this system source does not read how busy the processors are";

/// Reads the battery state from Windows, the CPU package's draw from
/// Windows' energy meter, and the battery's voltage from Windows' battery
/// interface, through `gt-platform`. Read-only.
#[derive(Debug, Clone, Copy, Default)]
pub struct PlatformSystemSource;

impl SystemSource for PlatformSystemSource {
    fn read(&self, timestamp_ms: u64) -> Result<SystemSample, String> {
        gt_platform::battery::read_battery_state()
            .map(|raw| gt_platform::battery::decode_battery_state(timestamp_ms, &raw))
            .ok_or_else(|| "Windows did not return the battery state".to_string())
    }

    fn on_mains(&self) -> Option<bool> {
        match gt_platform::power::power_source() {
            PowerSource::Ac { .. } => Some(true),
            PowerSource::Battery { .. } => Some(false),
            PowerSource::Unknown => None,
        }
    }

    fn open_cpu_meter(&self) -> Result<Box<dyn CpuMeter>, String> {
        let meter = gt_platform::energy_meter::EnergyMeter::open()?;
        Ok(Box::new(meter))
    }

    fn open_busy_meter(&self) -> Result<Box<dyn BusyMeter>, String> {
        let meter = gt_platform::processor_busy::ProcessorBusy::open()?;
        Ok(Box::new(meter))
    }

    fn open_voltage_meter(&self) -> Result<Box<dyn VoltageMeter>, String> {
        let meter = gt_platform::battery_voltage::BatteryVoltage::open()?;
        Ok(Box::new(meter))
    }

    fn open_speed_meter(&self) -> Result<Box<dyn super::SpeedMeter>, String> {
        let meter = gt_platform::core_speed::CoreSpeeds::open()?;
        Ok(Box::new(meter))
    }

    fn core_groups(&self) -> Result<Vec<gt_core::cpu_cap::CoreGroup>, String> {
        gt_platform::core_groups::core_groups()
    }
}
