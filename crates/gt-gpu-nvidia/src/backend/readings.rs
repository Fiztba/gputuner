//! The telemetry sample and the limits of an NVIDIA GPU. Get and query
//! calls only.

use gt_core::backend::Partial;
use gt_core::capability::CapabilityId;
use gt_core::limits::{FanRange, GpuLimits, PowerLimits, ThermalLimits};
use gt_core::telemetry::{FanReading, TelemetrySample};

use super::power::{power_inputs, power_limits, sample_power};
use super::{decode_limiter_mask, keep, plausible, via, NvidiaBackend};

impl NvidiaBackend {
    /// Reads one telemetry sample. The power limit in force and the
    /// platform power budget come from cheap sources only: the power policy
    /// buffers are never read here.
    pub(super) fn read_sample(&self, timestamp_ms: u64) -> Partial<TelemetrySample> {
        use CapabilityId as C;
        let libs = self.lock();
        let dev = self.nvml_device(&libs);
        let gpu = self.nvapi_gpu(&libs);
        let mut s = TelemetrySample::empty(timestamp_ms);
        let mut errors = Vec::new();
        let e = &mut errors;

        let power = via(&dev, |d| d.power_usage_mw()).map(super::plausible_board_power_mw);
        s.power_mw = keep(e, C::PowerDraw, plausible(power, "board power"));
        sample_power(&libs, &dev, &mut s, e);
        if s.power_mw.is_some_and(|mw| super::far_above_the_limit(mw, s.power_limit_mw)) {
            s.power_mw = keep(e, C::PowerDraw, plausible(Ok(None), "board power"));
        }
        s.temp_limit_mc = keep(e, C::ThermalLimit, via(&gpu, |g| g.thermal_policy_limit_mc()));
        let core = via(&gpu, |g| g.core_temperature_mc()).or_else(|_| {
            via(&dev, |d| d.temperature_c()).map(|c| c.min(1000) as i32 * 1000)
        });
        s.core_temp_mc = keep(e, C::TempCore, core);
        let hotspot = plausible(via(&gpu, |g| g.hotspot_mc()), "hotspot temperature");
        s.hotspot_temp_mc = keep(e, C::TempHotspot, hotspot);
        if let Some(clocks) = keep(e, C::Clocks, via(&gpu, |g| g.clock_frequencies())) {
            s.core_clock_khz = clocks.graphics_khz;
            s.memory_clock_khz = clocks.memory_khz;
        }
        let voltage = plausible(via(&gpu, |g| g.core_voltage_uv()), "core voltage");
        s.core_voltage_uv = keep(e, C::Voltage, voltage);
        if let Some(u) = keep(e, C::Utilisation, via(&dev, |d| d.utilization())) {
            s.gpu_util_percent = Some(u.gpu_percent);
            s.memory_util_percent = Some(u.memory_percent);
        }
        if let Some(m) = keep(e, C::MemoryUse, via(&dev, |d| d.memory_info())) {
            s.memory_used_bytes = Some(m.used_bytes);
            s.memory_total_bytes = Some(m.total_bytes);
        }
        // Zero fans is a valid answer (the GPU reports no fans of its own),
        // not an error. A failed RPM call is no error of the sample: the
        // field stays empty.
        let count = keep(e, C::Fans, via(&dev, |d| d.fan_count())).unwrap_or(0);
        for index in 0..count.min(16) {
            let duty = keep(e, C::Fans, via(&dev, |d| d.fan_speed_percent(index)));
            let speed_rpm = via(&dev, |d| d.fan_speed_rpm(index)).ok();
            s.fans.push(FanReading { index, speed_rpm, duty_percent: duty });
        }
        let mask = keep(e, C::LimiterReasons, via(&dev, |d| d.clocks_event_reasons()));
        s.limiter = mask.map(decode_limiter_mask);
        Partial::with_errors(s, errors)
    }

    /// Reads the limits and ranges the hardware reports. The power limit's
    /// range is NVML's, and the `total_board_power` policy's where NVML
    /// reports none; the limit in force is chosen as in the power reading
    /// (see [`power_limits`]).
    pub(super) fn read_all_limits(&self) -> Partial<GpuLimits> {
        use CapabilityId as C;
        let libs = self.lock();
        let dev = self.nvml_device(&libs);
        let gpu = self.nvapi_gpu(&libs);
        let mut errors = Vec::new();

        let range = via(&dev, |d| d.power_limit_constraints_mw());
        let default = via(&dev, |d| d.power_limit_default_mw());
        let power = power_limits(range, default, &power_inputs(&libs, &dev, &gpu));
        errors.extend(power.errors);
        let power = power.value;
        let e = &mut errors;
        let info = keep(e, C::ThermalLimit, via(&gpu, |g| g.thermal_policy_info()));
        let current = keep(e, C::ThermalLimit, via(&gpu, |g| g.thermal_policy_limit_mc()));
        let thermal = ThermalLimits {
            min_temp_mc: info.map(|i| i.min_mc),
            default_temp_mc: info.map(|i| i.default_mc),
            max_temp_mc: info.map(|i| i.max_mc),
            current_temp_mc: current,
        };
        let mut limits = GpuLimits {
            power: (power != PowerLimits::default()).then_some(power),
            thermal: (thermal != ThermalLimits::default()).then_some(thermal),
            ..GpuLimits::default()
        };
        // Only Ok(0) means "no fans". A failed count is recorded under Fans,
        // so an empty list with a Fans error reads as unknown, not as none.
        let fan_count: Option<u32> = keep(e, C::Fans, via(&dev, |d| d.fan_count()));
        if let Some(fan_count) = fan_count.filter(|n| *n > 0) {
            let range = keep(e, C::Fans, via(&dev, |d| d.fan_speed_range_percent()));
            limits.fans.extend((0..fan_count.min(16)).map(|index| FanRange {
                index,
                min_percent: range.map(|r| r.0),
                max_percent: range.map(|r| r.1),
                min_rpm: None,
                max_rpm: None,
            }));
        }
        Partial::with_errors(limits, errors)
    }
}
