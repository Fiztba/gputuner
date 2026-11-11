//! Power source: mains or battery, and battery charge, from
//! `GetSystemPowerStatus`. Read-only.

use gt_core::identity::PowerSource;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

/// `ACLineStatus` value meaning the machine is on battery.
const AC_OFFLINE: u8 = 0;
/// `ACLineStatus` value meaning the machine is on mains.
const AC_ONLINE: u8 = 1;
/// `BatteryLifePercent` value meaning "unknown".
const PERCENT_UNKNOWN: u8 = 255;

/// Turns the raw status bytes into a [`PowerSource`]. Pure, so it is testable.
pub fn decode_power_status(ac_line_status: u8, battery_life_percent: u8) -> PowerSource {
    match ac_line_status {
        AC_ONLINE => PowerSource::Ac { adapter_power_mw: None },
        AC_OFFLINE => PowerSource::Battery {
            charge_percent: decode_percent(battery_life_percent),
        },
        _ => PowerSource::Unknown,
    }
}

/// Battery charge in percent, or `None` when not reported or out of range.
pub fn decode_percent(battery_life_percent: u8) -> Option<u8> {
    (battery_life_percent != PERCENT_UNKNOWN && battery_life_percent <= 100)
        .then_some(battery_life_percent)
}

fn raw_status() -> Option<SYSTEM_POWER_STATUS> {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: `status` is a valid, writable SYSTEM_POWER_STATUS for the call.
    unsafe { GetSystemPowerStatus(&mut status) }.ok()?;
    Some(status)
}

/// What the machine is running on right now.
pub fn power_source() -> PowerSource {
    raw_status().map_or(PowerSource::Unknown, |s| {
        decode_power_status(s.ACLineStatus, s.BatteryLifePercent)
    })
}

/// Battery charge in percent regardless of power source; `None` when there
/// is no battery or the machine does not say.
pub fn battery_percent() -> Option<u8> {
    raw_status().and_then(|s| decode_percent(s.BatteryLifePercent))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_ac_battery_and_unknown() {
        assert_eq!(decode_power_status(1, 80), PowerSource::Ac { adapter_power_mw: None });
        assert_eq!(decode_power_status(0, 42), PowerSource::Battery { charge_percent: Some(42) });
        assert_eq!(decode_power_status(0, 255), PowerSource::Battery { charge_percent: None });
        assert_eq!(decode_power_status(255, 50), PowerSource::Unknown);
    }

    #[test]
    fn live_read_does_not_panic() {
        let _ = power_source();
        assert!(battery_percent().is_none_or(|p| p <= 100));
    }
}
