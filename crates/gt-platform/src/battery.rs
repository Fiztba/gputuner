//! Aggregate battery state for the system sample, from
//! `CallNtPowerInformation(SystemBatteryState)`. Read-only.
//!
//! References (Microsoft Learn):
//! - `CallNtPowerInformation` (powerbase.h): for `SystemBatteryState` the
//!   input buffer must be null, the output buffer receives a
//!   `SYSTEM_BATTERY_STATE`, and success is `STATUS_SUCCESS`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/powerbase/nf-powerbase-callntpowerinformation>
//! - `SYSTEM_BATTERY_STATE` (winnt.h): the structure layout, and the sign of
//!   `Rate`: "in mW. A nonzero, positive rate indicates charging; a negative
//!   rate indicates discharging. Some batteries report only discharging
//!   rates", to be "treated as a LONG".
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-system_battery_state>
//! - `BATTERY_STATUS` (Poclass.h): the same rate and capacity figures per
//!   battery, with the `BATTERY_UNKNOWN_RATE` and `BATTERY_UNKNOWN_CAPACITY`
//!   sentinels for "unavailable".
//!   <https://learn.microsoft.com/en-us/windows/win32/power/battery-status-str>
//!
//! The documented sign already matches `SystemSample::battery_rate_mw`
//! (negative while discharging), so the rate is never negated here.

use std::mem::offset_of;

use gt_core::SystemSample;
use windows::Win32::Foundation::STATUS_SUCCESS;
use windows::Win32::System::Power::{
    CallNtPowerInformation, SystemBatteryState, BATTERY_UNKNOWN_CAPACITY, BATTERY_UNKNOWN_RATE,
    SYSTEM_BATTERY_STATE,
};

/// Largest rate magnitude accepted as a real reading, in milliwatts. An
/// input sanity bound like the adapter-rating bound in the contract, not a
/// hardware value: no laptop battery charges or discharges at a kilowatt, so
/// anything beyond it is a broken reading and becomes `None`.
pub const RATE_SANITY_LIMIT_MW: u32 = 1_000_000;

/// Highest computed charge level still shown as 100 percent. A battery can
/// sit slightly above the full-charge figure its firmware last learned;
/// anything further out is treated as an impossible reading.
pub const FULL_OVERSHOOT_PERCENT: u64 = 105;

/// The fields of `SYSTEM_BATTERY_STATE` the system sample is built from, as
/// plain values so the decoding can be tested without a battery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryStateRaw {
    /// `AcOnLine`: the charger is running on external power.
    pub ac_online: bool,
    /// `BatteryPresent`: at least one battery is fitted.
    pub battery_present: bool,
    /// `Charging`: a battery is charging.
    pub charging: bool,
    /// `Discharging`: a battery is discharging.
    pub discharging: bool,
    /// `MaxCapacity`. The page gives no unit; only its ratio to
    /// `remaining_capacity` is used.
    pub max_capacity: u32,
    /// `RemainingCapacity`, in the same unit as `max_capacity`.
    pub remaining_capacity: u32,
    /// `Rate` exactly as the DWORD Windows returned, before it is read as a
    /// signed value.
    pub rate: u32,
}

/// Charge level in percent, rounded to the nearest whole percent. `None`
/// when either capacity is the "unknown" sentinel, the full capacity is zero,
/// or the level is further above full than [`FULL_OVERSHOOT_PERCENT`].
pub fn charge_percent(remaining_capacity: u32, max_capacity: u32) -> Option<u32> {
    if max_capacity == 0
        || max_capacity == BATTERY_UNKNOWN_CAPACITY
        || remaining_capacity == BATTERY_UNKNOWN_CAPACITY
    {
        return None;
    }
    let max = u64::from(max_capacity);
    let percent = (u64::from(remaining_capacity) * 100 + max / 2) / max;
    match percent {
        0..=100 => u32::try_from(percent).ok(),
        p if p <= FULL_OVERSHOOT_PERCENT => Some(100),
        _ => None,
    }
}

/// The signed rate in milliwatts, negative while discharging. `None` for the
/// "unknown" sentinel, for a magnitude beyond [`RATE_SANITY_LIMIT_MW`], and
/// whenever the sign does not agree with the charging state it is read with:
///
/// - charging needs a positive rate (a zero here is a battery that reports
///   only discharging rates, which is "not reported", not 0 mW);
/// - discharging needs a negative rate;
/// - neither needs exactly zero, the one case where 0 is a real reading;
/// - an unknown charging state confirms no direction at all.
pub fn rate_mw(rate: u32, charging: Option<bool>, discharging: Option<bool>) -> Option<i32> {
    if rate == BATTERY_UNKNOWN_RATE {
        return None;
    }
    // The DWORD is documented as a LONG: reinterpret the bits, do not convert.
    let signed = i32::from_ne_bytes(rate.to_ne_bytes());
    if signed.unsigned_abs() > RATE_SANITY_LIMIT_MW {
        return None;
    }
    let consistent = match (charging?, discharging?) {
        (true, false) => signed > 0,
        (false, true) => signed < 0,
        (false, false) => signed == 0,
        (true, true) => false,
    };
    consistent.then_some(signed)
}

/// Builds the system sample for `timestamp_ms` from one battery state.
///
/// `on_ac` and `battery_present` are always known once Windows has answered.
/// With no battery fitted every other reading is `None`. A battery reported
/// as charging and discharging at once is impossible, so both become `None`
/// (and with them the rate and `battery_assist`).
pub fn decode_battery_state(timestamp_ms: u64, raw: &BatteryStateRaw) -> SystemSample {
    let mut sample = SystemSample::empty(timestamp_ms);
    sample.on_ac = Some(raw.ac_online);
    sample.battery_present = Some(raw.battery_present);
    if raw.battery_present {
        if !(raw.charging && raw.discharging) {
            sample.charging = Some(raw.charging);
            sample.discharging = Some(raw.discharging);
        }
        sample.battery_rate_mw = rate_mw(raw.rate, sample.charging, sample.discharging);
        sample.battery_percent = charge_percent(raw.remaining_capacity, raw.max_capacity);
    }
    sample.with_derived_battery_assist()
}

/// `SYSTEM_BATTERY_STATE` laid out as Microsoft Learn documents it, with the
/// `BOOLEAN` members as bytes. The `windows` crate types them as Rust `bool`,
/// which must not hold anything but 0 or 1; reading bytes and comparing with
/// zero stays defined whatever a battery driver puts there.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct BatteryStateBuffer {
    ac_on_line: u8,
    battery_present: u8,
    charging: u8,
    discharging: u8,
    _spare1: [u8; 3],
    _tag: u8,
    max_capacity: u32,
    remaining_capacity: u32,
    rate: u32,
    _estimated_time: u32,
    _default_alert1: u32,
    _default_alert2: u32,
}

// The local layout must be the one the `windows` crate binds.
const _: () = {
    assert!(size_of::<BatteryStateBuffer>() == size_of::<SYSTEM_BATTERY_STATE>());
    assert!(align_of::<BatteryStateBuffer>() == align_of::<SYSTEM_BATTERY_STATE>());
    assert!(
        offset_of!(BatteryStateBuffer, battery_present)
            == offset_of!(SYSTEM_BATTERY_STATE, BatteryPresent)
    );
    assert!(offset_of!(BatteryStateBuffer, charging) == offset_of!(SYSTEM_BATTERY_STATE, Charging));
    assert!(
        offset_of!(BatteryStateBuffer, discharging) == offset_of!(SYSTEM_BATTERY_STATE, Discharging)
    );
    assert!(
        offset_of!(BatteryStateBuffer, max_capacity)
            == offset_of!(SYSTEM_BATTERY_STATE, MaxCapacity)
    );
    assert!(
        offset_of!(BatteryStateBuffer, remaining_capacity)
            == offset_of!(SYSTEM_BATTERY_STATE, RemainingCapacity)
    );
    assert!(offset_of!(BatteryStateBuffer, rate) == offset_of!(SYSTEM_BATTERY_STATE, Rate));
};

/// Reads the aggregate battery state. `None` when Windows would not answer.
pub fn read_battery_state() -> Option<BatteryStateRaw> {
    let mut buffer = BatteryStateBuffer::default();
    // SAFETY: the input buffer is null with length 0, as this information
    // level requires; `buffer` is writable, has the layout and size of
    // SYSTEM_BATTERY_STATE (checked at compile time above) and that exact
    // size is passed. Every bit pattern is valid for its integer fields.
    let status = unsafe {
        CallNtPowerInformation(
            SystemBatteryState,
            None,
            0,
            Some(std::ptr::from_mut(&mut buffer).cast()),
            size_of::<BatteryStateBuffer>() as u32,
        )
    };
    if status != STATUS_SUCCESS {
        return None;
    }
    Some(BatteryStateRaw {
        ac_online: buffer.ac_on_line != 0,
        battery_present: buffer.battery_present != 0,
        charging: buffer.charging != 0,
        discharging: buffer.discharging != 0,
        max_capacity: buffer.max_capacity,
        remaining_capacity: buffer.remaining_capacity,
        rate: buffer.rate,
    })
}

/// The system sample for `timestamp_ms` (the sampler's monotonic clock).
/// When Windows would not answer, every reading is `None`.
pub fn system_sample(timestamp_ms: u64) -> SystemSample {
    read_battery_state().map_or_else(
        || SystemSample::empty(timestamp_ms),
        |raw| decode_battery_state(timestamp_ms, &raw),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fitted, idle battery at 80 percent on mains power.
    fn idle() -> BatteryStateRaw {
        BatteryStateRaw {
            ac_online: true,
            battery_present: true,
            charging: false,
            discharging: false,
            max_capacity: 90_000,
            remaining_capacity: 72_000,
            rate: 0,
        }
    }

    /// The DWORD Windows would return for a signed rate.
    fn dword(rate_mw: i32) -> u32 {
        u32::from_ne_bytes(rate_mw.to_ne_bytes())
    }

    #[test]
    fn discharging_on_battery_has_a_negative_rate() {
        let raw = BatteryStateRaw {
            ac_online: false,
            discharging: true,
            rate: dword(-18_250),
            ..idle()
        };
        let s = decode_battery_state(1000, &raw);
        assert_eq!(
            s,
            SystemSample {
                timestamp_ms: 1000,
                on_ac: Some(false),
                battery_present: Some(true),
                charging: Some(false),
                discharging: Some(true),
                battery_rate_mw: Some(-18_250),
                battery_percent: Some(80),
                battery_assist: Some(false),
                cpu_package_power_mw: None,
                battery_voltage_mv: None,
                cpu_class_mhz: None,
            }
        );
    }

    #[test]
    fn charging_has_a_positive_rate_and_no_assist() {
        let raw = BatteryStateRaw { charging: true, rate: 45_000, ..idle() };
        let s = decode_battery_state(0, &raw);
        assert_eq!(s.charging, Some(true));
        assert_eq!(s.discharging, Some(false));
        assert_eq!(s.battery_rate_mw, Some(45_000));
        assert_eq!(s.battery_assist, Some(false));
    }

    #[test]
    fn on_ac_and_discharging_is_battery_assist() {
        let raw = BatteryStateRaw { discharging: true, rate: dword(-30_000), ..idle() };
        let s = decode_battery_state(0, &raw);
        assert_eq!(s.on_ac, Some(true));
        assert_eq!(s.battery_rate_mw, Some(-30_000));
        assert_eq!(s.battery_assist, Some(true));
    }

    #[test]
    fn idle_battery_reads_a_real_zero() {
        let s = decode_battery_state(0, &idle());
        assert_eq!(s.battery_rate_mw, Some(0));
        assert_eq!(s.battery_percent, Some(80));
        assert_eq!(s.battery_assist, Some(false));
    }

    #[test]
    fn unknown_rate_sentinel_is_none_not_zero() {
        assert_eq!(BATTERY_UNKNOWN_RATE, 0x8000_0000);
        for (charging, discharging) in [(false, false), (true, false), (false, true)] {
            let raw =
                BatteryStateRaw { charging, discharging, rate: BATTERY_UNKNOWN_RATE, ..idle() };
            let s = decode_battery_state(0, &raw);
            assert_eq!(s.battery_rate_mw, None);
            // The flags are still known, so battery assist still is.
            assert_eq!(s.battery_assist, Some(discharging));
        }
    }

    #[test]
    fn no_battery_leaves_every_battery_reading_absent() {
        // A desktop: garbage in the other fields must not leak through.
        let raw = BatteryStateRaw {
            ac_online: true,
            battery_present: false,
            charging: true,
            discharging: true,
            max_capacity: 0,
            remaining_capacity: 0,
            rate: 0,
        };
        let s = decode_battery_state(9, &raw);
        assert_eq!(
            s,
            SystemSample {
                timestamp_ms: 9,
                on_ac: Some(true),
                battery_present: Some(false),
                ..SystemSample::empty(9)
            }
        );
        assert_eq!(s.battery_assist, None);
    }

    #[test]
    fn a_rate_whose_sign_contradicts_the_state_is_none() {
        let yes = Some(true);
        let no = Some(false);
        // Charging: only a positive rate. Zero means "not reported".
        assert_eq!(rate_mw(5_000, yes, no), Some(5_000));
        assert_eq!(rate_mw(0, yes, no), None);
        assert_eq!(rate_mw(dword(-5_000), yes, no), None);
        // Discharging: only a negative rate.
        assert_eq!(rate_mw(dword(-5_000), no, yes), Some(-5_000));
        assert_eq!(rate_mw(0, no, yes), None);
        assert_eq!(rate_mw(5_000, no, yes), None);
        // Neither: only zero.
        assert_eq!(rate_mw(0, no, no), Some(0));
        assert_eq!(rate_mw(5_000, no, no), None);
        assert_eq!(rate_mw(dword(-5_000), no, no), None);
        // Both at once, or an unknown state: no direction is confirmed.
        assert_eq!(rate_mw(5_000, yes, yes), None);
        assert_eq!(rate_mw(0, None, no), None);
        assert_eq!(rate_mw(dword(-5_000), no, None), None);
    }

    #[test]
    fn a_rate_beyond_the_sanity_bound_is_none() {
        let yes = Some(true);
        let no = Some(false);
        let limit = i32::try_from(RATE_SANITY_LIMIT_MW).unwrap();
        assert_eq!(rate_mw(dword(limit), yes, no), Some(limit));
        assert_eq!(rate_mw(dword(limit + 1), yes, no), None);
        assert_eq!(rate_mw(dword(-limit), no, yes), Some(-limit));
        assert_eq!(rate_mw(dword(-limit - 1), no, yes), None);
        assert_eq!(rate_mw(dword(i32::MAX), yes, no), None);
        assert_eq!(rate_mw(u32::MAX - 1, no, yes), Some(-2));
    }

    #[test]
    fn charging_and_discharging_at_once_is_unknown() {
        let raw = BatteryStateRaw { charging: true, discharging: true, rate: 20_000, ..idle() };
        let s = decode_battery_state(0, &raw);
        assert_eq!(s.charging, None);
        assert_eq!(s.discharging, None);
        assert_eq!(s.battery_rate_mw, None);
        assert_eq!(s.battery_assist, None);
        // The charge level does not depend on the direction.
        assert_eq!(s.battery_percent, Some(80));
    }

    #[test]
    fn percent_rounds_and_rejects_impossible_capacities() {
        assert_eq!(charge_percent(0, 90_000), Some(0));
        assert_eq!(charge_percent(45_000, 90_000), Some(50));
        assert_eq!(charge_percent(90_000, 90_000), Some(100));
        // Rounded to nearest: 74.4 and 74.6 percent.
        assert_eq!(charge_percent(744, 1000), Some(74));
        assert_eq!(charge_percent(746, 1000), Some(75));
        // Slightly over the learned full capacity still reads 100.
        assert_eq!(charge_percent(91_500, 90_000), Some(100));
        assert_eq!(charge_percent(1054, 1000), Some(100));
        // Further out is not a charge level.
        assert_eq!(charge_percent(1055, 1000), None);
        assert_eq!(charge_percent(180_000, 90_000), None);
        // Unknown or unusable capacities.
        assert_eq!(charge_percent(100, 0), None);
        assert_eq!(charge_percent(0, 0), None);
        assert_eq!(charge_percent(BATTERY_UNKNOWN_CAPACITY, 90_000), None);
        assert_eq!(charge_percent(72_000, BATTERY_UNKNOWN_CAPACITY), None);
        // No overflow at the top of the range.
        assert_eq!(charge_percent(u32::MAX - 1, u32::MAX - 1), Some(100));
    }

    #[test]
    fn unknown_capacity_gives_no_percent_but_keeps_the_rest() {
        let raw = BatteryStateRaw {
            ac_online: false,
            discharging: true,
            rate: dword(-12_000),
            remaining_capacity: BATTERY_UNKNOWN_CAPACITY,
            ..idle()
        };
        let s = decode_battery_state(0, &raw);
        assert_eq!(s.battery_percent, None);
        assert_eq!(s.battery_rate_mw, Some(-12_000));
        assert_eq!(s.discharging, Some(true));
    }

    #[test]
    fn live_read_is_self_consistent() {
        let s = system_sample(77);
        assert_eq!(s.timestamp_ms, 77);
        assert_eq!(s.battery_assist, gt_core::battery_assist(s.on_ac, s.discharging));
        assert!(s.battery_percent.is_none_or(|p| p <= 100));
        if s.battery_present != Some(true) {
            assert_eq!(s.battery_rate_mw, None);
            assert_eq!(s.battery_percent, None);
        }
        if let (Some(rate), Some(discharging)) = (s.battery_rate_mw, s.discharging) {
            assert_eq!(rate < 0, discharging);
        }
    }
}
