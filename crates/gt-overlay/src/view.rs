//! What the overlay says: from the newest readings to the words of a
//! layout. Pure; `draw` puts them on a picture.
//!
//! The words are the window's. A reading the GPU does not give takes its
//! row with it: nothing is ever shown empty, or as zero.

use gt_core::{LimiterReason, TelemetrySample};
use serde::{Deserialize, Serialize};

/// The three ready-made layouts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    /// One line: frame rate, temperature, power.
    Minimal,
    /// What one looks at while playing.
    #[default]
    Standard,
    /// What one looks at while tuning.
    Tuning,
}

/// The newest readings.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Readings {
    /// The frame rate of the last second.
    pub fps: Option<f64>,
    /// The 1 % low.
    pub low_fps: Option<f64>,
    /// The mean frame time of the last second, in microseconds.
    pub mean_us: Option<f64>,
    /// The longest frame of each stretch of the last seconds.
    pub line: Vec<Option<u32>>,
    /// The newest sample of the GPU that does the work.
    pub gpu: Option<TelemetrySample>,
    /// How busy the processor is.
    pub cpu_percent: Option<u32>,
    /// What the processor draws.
    pub cpu_mw: Option<u32>,
    /// The profile that is applied, by name.
    pub profile: Option<String>,
    /// Something did not go as intended, in a few words.
    pub trouble: Option<String>,
}

/// A name, its value, and what stands beside it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Row {
    /// The name.
    pub name: &'static str,
    /// The value.
    pub value: String,
    /// The second value, at the right edge; empty for none.
    pub side: String,
    /// A little room above it.
    pub apart: bool,
}

/// The frame rate, at the top.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Head {
    /// The frame rate.
    pub fps: String,
    /// The 1 % low, when it is known.
    pub low: Option<String>,
    /// The frame time in words.
    pub frame_time: String,
    /// As in [`Readings::line`].
    pub line: Vec<Option<u32>>,
    /// The mean frame time, which the line is drawn around.
    pub mean_us: f64,
}

/// What is drawn.
#[derive(Debug, Clone, PartialEq)]
pub enum Panel {
    /// Values with their units, side by side.
    Line(Vec<(String, &'static str)>),
    /// The frame rate and rows below it.
    Card {
        /// Left out while no frame has been measured.
        head: Option<Head>,
        /// The rows.
        rows: Vec<Row>,
        /// One line at the foot, in the colour of attention.
        foot: Option<String>,
    },
}

impl Panel {
    /// Whether there is nothing to show.
    pub fn is_empty(&self) -> bool {
        match self {
            Panel::Line(values) => values.is_empty(),
            Panel::Card { head, rows, foot } => {
                head.is_none() && rows.is_empty() && foot.is_none()
            }
        }
    }
}

/// `value` with a comma between thousands.
fn grouped(value: u32) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// A thousandth of `value`, rounded.
fn whole(value: u32) -> u32 {
    value.saturating_add(500) / 1000
}

fn degrees(mc: i32) -> String {
    format!("{} °C", degrees_only(mc))
}

fn degrees_only(mc: i32) -> i32 {
    mc.saturating_add(if mc < 0 { -500 } else { 500 }) / 1000
}

fn watts(mw: u32) -> String {
    format!("{} W", whole(mw))
}

fn megahertz(khz: u32) -> String {
    format!("{} MHz", grouped(whole(khz)))
}

/// Gigabytes of 1024³ bytes, as Windows counts memory.
fn gigabytes(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1u32 << 30)
}

fn rounded(fps: f64) -> String {
    // No screen and no counter goes further.
    format!("{:.0}", fps.min(9_999.0))
}

/// What the GPU is held by, in one word or two; `None` when nothing holds
/// it that a user could do something about, or it is not known.
fn limited_by(sample: &TelemetrySample) -> Option<&'static str> {
    let reasons = sample.limiter.as_ref()?.reasons();
    // The first that applies, the ones that matter most first.
    let words = [
        (LimiterReason::ThermalHardware, "Temperature"),
        (LimiterReason::Thermal, "Temperature"),
        (LimiterReason::PowerBrake, "Power supply"),
        (LimiterReason::Power, "Power"),
        (LimiterReason::BoardLimit, "Board limit"),
        (LimiterReason::VoltageReliability, "Voltage"),
        (LimiterReason::LockedClocks, "Locked clocks"),
    ];
    words.into_iter().find(|(reason, _)| reasons.contains(reason)).map(|(_, word)| word)
}

fn row(name: &'static str, value: Option<String>, side: Option<String>) -> Option<Row> {
    let row = |value, side| Row { name, value, side, apart: false };
    match (value, side) {
        (Some(value), side) => Some(row(value, side.unwrap_or_default())),
        // What is left of a row moves to its place.
        (None, Some(side)) => Some(row(side, String::new())),
        (None, None) => None,
    }
}

/// The rows of the GPU.
fn gpu_rows(sample: &TelemetrySample, tuning: bool) -> Vec<Row> {
    let load = sample.gpu_util_percent.map(|percent| format!("{percent} %"));
    let limit = sample.power_limit_mw.map(|mw| format!("of {}", watts(mw)));
    let power = sample.power_mw.map(watts);
    let voltage = sample.core_voltage_uv.map(|uv| format!("{:.3} V", f64::from(uv) / 1e6));
    let mut rows = vec![
        row("GPU", load, sample.core_temp_mc.map(degrees)),
        row("Hotspot", sample.hotspot_temp_mc.map(degrees).filter(|_| tuning), None),
        // A limit alone says nothing.
        power.and_then(|power| row("Power", Some(power), limit)),
        row("Core", sample.core_clock_khz.map(megahertz), voltage.filter(|_| tuning)),
    ];
    if tuning {
        let temperature = sample.memory_temp_mc.map(degrees);
        rows.push(row("Memory", sample.memory_clock_khz.map(megahertz), temperature));
        // The fastest speaks for all.
        let duty = sample.fans.iter().filter_map(|fan| fan.duty_percent).max();
        let rpm = sample.fans.iter().filter_map(|fan| fan.speed_rpm).max();
        let (duty, rpm) =
            (duty.map(|d| format!("{d} %")), rpm.map(|rpm| format!("{} RPM", grouped(rpm))));
        rows.push(row("Fans", duty, rpm));
    } else if let (Some(used), Some(total)) = (sample.memory_used_bytes, sample.memory_total_bytes) {
        let total = format!("of {:.0} GB", gigabytes(total));
        rows.push(row("VRAM", Some(format!("{:.1} GB", gigabytes(used))), Some(total)));
    }
    rows.into_iter().flatten().collect()
}

/// The words of `layout` for `now`.
pub fn panel(layout: Layout, now: &Readings) -> Panel {
    let gpu = now.gpu.as_ref();
    if layout == Layout::Minimal {
        let fps = now.fps.map(|fps| (rounded(fps), "FPS"));
        let degrees = gpu.and_then(|gpu| gpu.core_temp_mc);
        let degrees = degrees.map(|mc| (degrees_only(mc).to_string(), "°C"));
        let watts = gpu.and_then(|gpu| gpu.power_mw).map(|mw| (whole(mw).to_string(), "W"));
        return Panel::Line([fps, degrees, watts].into_iter().flatten().collect());
    }
    let tuning = layout == Layout::Tuning;
    let head = now.fps.zip(now.mean_us).map(|(fps, mean_us)| Head {
        fps: rounded(fps),
        low: now.low_fps.map(rounded),
        frame_time: format!("{:.1} ms", mean_us / 1000.0),
        line: now.line.clone(),
        mean_us,
    });
    let mut rows = gpu.map(|gpu| gpu_rows(gpu, tuning)).unwrap_or_default();
    if tuning {
        let begins = rows.len();
        let word = gpu.and_then(limited_by).map(str::to_owned);
        rows.extend(row("Limited by", word, None));
        rows.extend(row("Profile", now.profile.clone(), None));
        if let Some(first) = rows.get_mut(begins).filter(|_| begins > 0) {
            first.apart = true;
        }
    } else {
        let load = now.cpu_percent.map(|percent| format!("{percent} %"));
        rows.extend(row("CPU", load, now.cpu_mw.map(watts)));
    }
    Panel::Card { head, rows, foot: now.trouble.clone() }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use gt_core::{FanReading, LimiterReasons};

    /// A graphics card at work, as in the drawings of the design.
    pub fn at_work() -> Readings {
        let mut line = vec![Some(7_000); 100];
        (line[31], line[73]) = (Some(11_200), Some(9_600));
        Readings {
            fps: Some(142.2),
            low_fps: Some(107.9),
            mean_us: Some(7_032.0),
            line,
            gpu: Some(TelemetrySample {
                power_mw: Some(218_400),
                power_limit_mw: Some(220_000),
                core_temp_mc: Some(71_000),
                hotspot_temp_mc: Some(83_000),
                memory_temp_mc: Some(78_000),
                core_clock_khz: Some(2_640_000),
                memory_clock_khz: Some(1_313_000),
                core_voltage_uv: Some(985_000),
                gpu_util_percent: Some(97),
                memory_used_bytes: Some(7_945_689_498),
                memory_total_bytes: Some(12 << 30),
                fans: vec![
                    FanReading { index: 0, speed_rpm: Some(1_480), duty_percent: Some(54) },
                    FanReading { index: 1, speed_rpm: Some(1_450), duty_percent: Some(53) },
                ],
                limiter: Some(LimiterReasons::new(vec![LimiterReason::Power], 4)),
                ..TelemetrySample::empty(0)
            }),
            cpu_percent: Some(38),
            cpu_mw: Some(64_000),
            profile: Some("Quiet 220".into()),
            trouble: None,
        }
    }

    fn said(panel: &Panel) -> Vec<String> {
        let Panel::Card { rows, .. } = panel else { panic!("a card") };
        rows.iter().map(|r| format!("{}|{}|{}", r.name, r.value, r.side)).collect()
    }

    #[test]
    fn the_three_layouts_say_what_the_design_shows() {
        let now = at_work();
        assert_eq!(
            panel(Layout::Minimal, &now),
            Panel::Line(vec![("142".into(), "FPS"), ("71".into(), "°C"), ("218".into(), "W")])
        );
        let standard = panel(Layout::Standard, &now);
        assert_eq!(
            said(&standard),
            [
                "GPU|97 %|71 °C",
                "Power|218 W|of 220 W",
                "Core|2,640 MHz|",
                "VRAM|7.4 GB|of 12 GB",
                "CPU|38 %|64 W",
            ]
        );
        let Panel::Card { head: Some(head), foot: None, .. } = standard else { panic!("a head") };
        assert_eq!((head.fps.as_str(), head.frame_time.as_str()), ("142", "7.0 ms"));
        assert_eq!(head.low.as_deref(), Some("108"));
        assert_eq!(
            said(&panel(Layout::Tuning, &now)),
            [
                "GPU|97 %|71 °C",
                "Hotspot|83 °C|",
                "Power|218 W|of 220 W",
                "Core|2,640 MHz|0.985 V",
                "Memory|1,313 MHz|78 °C",
                "Fans|54 %|1,480 RPM",
                "Limited by|Power|",
                "Profile|Quiet 220|",
            ]
        );
    }

    #[test]
    fn a_reading_that_is_missing_takes_its_row_with_it() {
        let mut now = at_work();
        now.gpu = Some(TelemetrySample {
            core_temp_mc: Some(64_600),
            power_limit_mw: Some(220_000),
            fans: vec![FanReading { index: 0, speed_rpm: Some(900), duty_percent: None }],
            ..TelemetrySample::empty(0)
        });
        (now.profile, now.cpu_mw) = (None, None);
        assert_eq!(said(&panel(Layout::Tuning, &now)), ["GPU|65 °C|", "Fans|900 RPM|"]);
        assert_eq!(said(&panel(Layout::Standard, &now)), ["GPU|65 °C|", "CPU|38 %|"]);
        let nothing = Readings::default();
        for layout in [Layout::Minimal, Layout::Standard, Layout::Tuning] {
            assert!(panel(layout, &nothing).is_empty(), "{layout:?}");
        }
    }

    #[test]
    fn what_holds_the_gpu_is_said_in_order_of_weight() {
        let held = |reasons: Vec<LimiterReason>| {
            let limiter = Some(LimiterReasons::new(reasons, 0));
            limited_by(&TelemetrySample { limiter, ..TelemetrySample::empty(0) })
        };
        assert_eq!(held(vec![LimiterReason::Power, LimiterReason::Thermal]), Some("Temperature"));
        assert_eq!(held(vec![LimiterReason::VoltageReliability]), Some("Voltage"));
        assert_eq!(held(vec![LimiterReason::Idle]), None);
        assert_eq!(held(vec![]), None);
        assert_eq!(limited_by(&TelemetrySample::empty(0)), None);
    }

    #[test]
    fn numbers_are_rounded_for_people() {
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1_000), "1,000");
        assert_eq!(grouped(12_345_678), "12,345,678");
        assert_eq!((degrees_only(-1_600), degrees_only(499)), (-2, 0));
        assert_eq!(rounded(1e9), "9999");
    }

    #[test]
    fn trouble_is_one_line_at_the_foot() {
        let mut now = at_work();
        now.trouble = Some("Profile no longer applied".into());
        let Panel::Card { foot, .. } = panel(Layout::Standard, &now) else { panic!("a card") };
        assert_eq!(foot.as_deref(), Some("Profile no longer applied"));
    }
}
