//! Values as they are typed on the command line: a temperature in whole
//! degrees C, a power in watts, a current in amperes, an offset in whole
//! MHz with its sign, a fan setting, a form of the V/F curve, and the
//! control words of `tune set` that name them. Shared by `tune set` and
//! `profile save`.
//!
//! Only the form of what was typed is checked here: no range is built in.
//! The range comes from the GPU, and the service judges every value by it.
//! A form of the V/F curve is sent as the shape it names
//! ([`VfShapeSetting`]); the service makes it into the offset of every
//! point against the GPU's curve at each apply, and judges them by the
//! curve's step and range.

use gt_core::{
    ControlId, ControlUnit, ControlValue, FanCurve, FanPoint, FanSetting, TuningValues,
    VfShapeSetting,
};

use crate::source::CliError;
use crate::usage;

/// The control word of the memory clock offset, a value of `tune set` that
/// may begin with `-`.
pub(crate) const MEM_CLOCK_WORD: &str = "mem-clock-offset";

/// The control word of the V/F curve, the other value of `tune set` that
/// may begin with `-`.
pub(crate) const VF_WORD: &str = "vf-curve";

/// The control words of `tune set`, with the control each names, in the
/// order the usage text lists them.
pub(crate) const CONTROL_WORDS: [(&str, ControlId); 9] = [
    ("temp-limit", ControlId::GpuTempLimit),
    ("power-limit", ControlId::PowerLimit),
    ("core-current", ControlId::CoreRailCurrentLimit),
    ("input-current", ControlId::InputCurrentLimit),
    ("memory-current", ControlId::MemoryRailCurrentLimit),
    ("platform-budget", ControlId::PlatformEnvelope),
    (MEM_CLOCK_WORD, ControlId::MemClockOffset),
    (VF_WORD, ControlId::VfCurve),
    ("fans", ControlId::Fans),
];

/// The control words with what each takes, for messages.
const CONTROLS: &str = "temp-limit <degrees C>, power-limit <watts>, core-current <amperes>, \
                        input-current <amperes>, memory-current <amperes>, platform-budget \
                        <watts>, mem-clock-offset <MHz>, vf-curve <MHz>, fans <setting>";

/// The forms of the V/F curve, for messages.
const VF_FORMS: &str = "an offset in whole MHz for every point, on the GPU's step ('gputuner \
                        tune' shows it), such as +45, -30 or 0, or an offset with a voltage \
                        limit in mV, such as +45,limit=900, which holds the curve flat from \
                        that voltage up";

/// The example the messages of `tune set` give for the V/F curve.
const VF_EXAMPLE: &str = "for example: gputuner tune set vf-curve +45";

/// Reads a form of the V/F curve as it is typed, by `tune set vf-curve` and
/// `profile save --vf-curve`, as the shape it names: an offset in whole MHz
/// with or without its sign (`+45`, `-30`, `0`), with `,limit=900` for a
/// voltage limit in whole mV above 0. `None` for anything else. Whether the
/// offset is on the GPU's step is the service's to judge.
pub(crate) fn parse_vf(text: &str) -> Option<VfShapeSetting> {
    let (offset, limit) = match text.split_once(',') {
        Some((offset, limit)) => (offset, Some(limit.strip_prefix("limit=")?)),
        None => (text, None),
    };
    let offset_khz = parse_mhz(offset)?;
    let limit_uv = match limit {
        None => None,
        Some(mv) if !mv.is_empty() && mv.bytes().all(|b| b.is_ascii_digit()) => {
            let uv = mv.parse::<u32>().ok()?.checked_mul(1000)?;
            Some(Some(uv).filter(|uv| *uv > 0)?)
        }
        Some(_) => return None,
    };
    Some(VfShapeSetting { offset_khz, limit_uv })
}

/// Whether `arg` is a negative form of the V/F curve such as `-25` or
/// `-25,limit=900` rather than an option: a `-` and a digit after it.
pub(crate) fn is_negative_form(arg: &str) -> bool {
    arg.strip_prefix('-').is_some_and(|rest| rest.bytes().next().is_some_and(|b| b.is_ascii_digit()))
}

/// The forms of a fan setting, for messages.
const FAN_FORMS: &str = "automatic, max, a speed in percent such as 60, \
                         curve:40=30,60=55,80=100 (degrees C = percent) or target:70 \
                         (target:70,floor=30 with a lowest speed)";

/// The example the messages of `tune set` give for a fan setting.
const FANS_EXAMPLE: &str = "for example: gputuner tune set fans 60";

/// The example the messages of `tune set` give for an offset in MHz.
const MHZ_EXAMPLE: &str = "for example: gputuner tune set mem-clock-offset +150";

/// The example the messages of `tune set` give for a temperature.
const TEMP_EXAMPLE: &str = "for example: gputuner tune set temp-limit 80";

/// The example the messages of `tune set` give for watts.
const WATTS_EXAMPLE: &str = "for example: gputuner tune set power-limit 150 platform-budget 250";

/// The example the messages of `tune set` give for amperes.
const AMPERES_EXAMPLE: &str = "for example: gputuner tune set core-current 180 input-current 12.4";

/// Reads a temperature typed in whole degrees C ("80") as milli-degrees.
/// Digits only: no sign, no decimal point and no unit, so the value is
/// exactly what was typed. `None` for anything else, and for a number too
/// large to be written in milli-degrees at all.
pub(crate) fn parse_degrees(text: &str) -> Option<i32> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<i32>().ok()?.checked_mul(1000)
}

/// Reads a number typed with at most three decimals ("150", "150.5",
/// "12.434") as thousandths. Digits only, so the value is exact; no sign and
/// no unit. `None` for anything else, for zero, and for a number too large
/// for the `u32` of the wire.
fn parse_thousandths(text: &str) -> Option<u32> {
    let (whole, fraction) = match text.split_once('.') {
        Some((_, "")) => return None,
        Some(parts) => parts,
        None => (text, ""),
    };
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty() || !digits(whole) || !digits(fraction) || fraction.len() > 3 {
        return None;
    }
    let thousandths: u32 = format!("{fraction:0<3}").parse().ok()?;
    let value = whole.parse::<u32>().ok()?.checked_mul(1000)?.checked_add(thousandths)?;
    (value > 0).then_some(value)
}

/// Reads a power typed in watts ("150", "150.5", "150.125") as milliwatts.
/// Digits with at most three decimals, so the value is exact; no sign and
/// no unit. `None` for anything else, for zero, and for a number too large
/// to be written in the milliwatts of the wire.
pub(crate) fn parse_watts(text: &str) -> Option<u32> {
    parse_thousandths(text)
}

/// Reads a current typed in amperes ("12", "12.4", "12.434") as
/// milliamperes, by the same rule as [`parse_watts`]: digits with at most
/// three decimals, above zero, no sign and no unit.
pub(crate) fn parse_amperes(text: &str) -> Option<u32> {
    parse_thousandths(text)
}

/// Reads an offset typed in whole MHz, with or without its sign ("+150",
/// "-200", "150", "0"), as kHz. An optional `+` or `-` and digits only: no
/// decimal point and no unit, so the value is exactly what was typed.
/// `None` for anything else, and for an offset too large for the `i32` of
/// the wire.
pub(crate) fn parse_mhz(text: &str) -> Option<i32> {
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'+') => (false, &text[1..]),
        Some(b'-') => (true, &text[1..]),
        _ => (false, text),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mhz: i64 = digits.parse().ok()?;
    let khz = mhz.checked_mul(1000)?;
    i32::try_from(if negative { -khz } else { khz }).ok()
}

/// Whether `arg` is a negative offset such as `-200` rather than an option:
/// a `-` and digits only.
pub(crate) fn is_negative_number(arg: &str) -> bool {
    arg.strip_prefix('-')
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// Reads a speed in whole percent, with or without its `%` ("60", "60%").
/// Digits only otherwise. `None` for anything else.
fn parse_percent(text: &str) -> Option<u32> {
    let digits = text.strip_suffix('%').unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Reads a fan setting as it is typed, by `tune set fans` and by `profile
/// save --fans`: `automatic`; `max`; a speed in whole percent (`60`,
/// `60%`); `curve:40=30,60=55,80=100`, points of whole degrees C and a
/// speed in percent; `target:70`, a temperature in whole degrees C, with
/// `,floor=30` for a lowest speed. `None` for anything else, and for a
/// curve of more points than a curve holds. Only the form is checked: the
/// service judges the numbers against the GPU's range and its temperature
/// limit.
pub(crate) fn parse_fans(text: &str) -> Option<FanSetting> {
    if text == "automatic" {
        return Some(FanSetting::Automatic);
    }
    if text == "max" {
        return Some(FanSetting::Max);
    }
    if let Some(points) = text.strip_prefix("curve:") {
        let points = points
            .split(',')
            .map(|point| {
                let (temp, percent) = point.split_once('=')?;
                Some(FanPoint { temp_mc: parse_degrees(temp)?, percent: parse_percent(percent)? })
            })
            .collect::<Option<Vec<FanPoint>>>()?;
        return FanCurve::new(&points).map(|points| FanSetting::Curve { points });
    }
    if let Some(target) = text.strip_prefix("target:") {
        let (temp, floor) = match target.split_once(',') {
            Some((temp, floor)) => (temp, Some(parse_percent(floor.strip_prefix("floor=")?)?)),
            None => (target, None),
        };
        return Some(FanSetting::Target { temp_mc: parse_degrees(temp)?, floor_percent: floor });
    }
    parse_percent(text).map(|percent| FanSetting::Fixed { percent })
}

/// The value typed for `id`, in the control's unit on the wire. `None`
/// when it is not a value of the form that control takes.
pub(crate) fn parse_value(id: ControlId, text: &str) -> Option<i64> {
    match id {
        ControlId::GpuTempLimit => parse_degrees(text).map(i64::from),
        ControlId::PowerLimit | ControlId::PlatformEnvelope => parse_watts(text).map(i64::from),
        ControlId::CoreRailCurrentLimit
        | ControlId::InputCurrentLimit
        | ControlId::MemoryRailCurrentLimit => parse_amperes(text).map(i64::from),
        ControlId::MemClockOffset => parse_mhz(text).map(i64::from),
        // The fans hold a setting, not a number: see `parse_setting`. The
        // V/F curve is typed as a form: see `parse_vf`.
        ControlId::VfCurve | ControlId::Fans => None,
    }
}

/// What was typed for `id`, as the value the wire carries: a number in the
/// control's unit, or the fans' setting. `None` when it is not of the form
/// that control takes.
pub(crate) fn parse_setting(id: ControlId, text: &str) -> Option<ControlValue> {
    match id {
        ControlId::Fans => parse_fans(text).map(ControlValue::Fans),
        _ => parse_value(id, text).map(ControlValue::Number),
    }
}

/// `values` with what was typed for `id` added, or the usage error for
/// `text`; `example` ends the message. Shared by `tune set` and `profile
/// save`.
pub(crate) fn add_typed(
    values: TuningValues,
    id: ControlId,
    text: &str,
    example: &str,
) -> Result<TuningValues, CliError> {
    parse_setting(id, text)
        .and_then(|value| values.with_setting(id, value))
        .ok_or_else(|| not_a_value(id, text, example))
}

/// The unit a value of `id` is typed in, in words: `watts`, `amperes`,
/// `whole MHz`. `None` for the temperature limit, which is typed in whole
/// degrees C, and for a control that takes no value on the command line.
fn typed_unit(id: ControlId) -> Option<&'static str> {
    match id.unit() {
        ControlUnit::Milliwatts => Some("watts"),
        ControlUnit::Milliamperes => Some("amperes"),
        ControlUnit::Kilohertz => Some("whole MHz"),
        ControlUnit::MillidegreesC | ControlUnit::Percent => None,
    }
}

/// What a value of `id` is typed as, after "needs": `the limit in whole
/// degrees C`, `the power limit in watts`, `the input current limit in
/// amperes`, `the memory clock offset in whole MHz`.
pub(crate) fn what(id: ControlId) -> String {
    if id == ControlId::Fans {
        return format!("a fan setting: {FAN_FORMS}");
    }
    if id == ControlId::VfCurve {
        return format!("a form of the V/F curve: {VF_FORMS}");
    }
    match typed_unit(id) {
        Some(unit) => format!("{} in {unit}", id.label()),
        None => "the limit in whole degrees C".to_owned(),
    }
}

/// The example the messages of `tune set` give for a value of `id`.
fn example_for(id: ControlId) -> &'static str {
    if id == ControlId::Fans {
        return FANS_EXAMPLE;
    }
    if id == ControlId::VfCurve {
        return VF_EXAMPLE;
    }
    match id.unit() {
        ControlUnit::Milliwatts => WATTS_EXAMPLE,
        ControlUnit::Milliamperes => AMPERES_EXAMPLE,
        ControlUnit::Kilohertz => MHZ_EXAMPLE,
        ControlUnit::MillidegreesC | ControlUnit::Percent => TEMP_EXAMPLE,
    }
}

/// The usage error for `text`, typed as a value of `id` and not of its
/// form. `example` ends the message.
pub(crate) fn not_a_value(id: ControlId, text: &str, example: &str) -> CliError {
    if id == ControlId::Fans {
        return usage(format!("'{text}' is not a fan setting: give {FAN_FORMS} ({example})"));
    }
    if id == ControlId::VfCurve {
        return usage(format!("'{text}' is not a form of the V/F curve: give {VF_FORMS} ({example})"));
    }
    let label = id.label();
    let kind = label.strip_prefix("the ").unwrap_or(label);
    let article = if kind.starts_with(['a', 'e', 'i', 'o', 'u']) { "an" } else { "a" };
    match typed_unit(id) {
        Some(unit) if id.unit() == ControlUnit::Kilohertz => usage(format!(
            "'{text}' is not {article} {kind} in {unit}: give a whole number, with + or - before \
             it if you like, such as +150, -200 or 0 ({example})"
        )),
        Some(unit) => {
            let such = if unit == "amperes" { "180 or 12.4" } else { "150 or 150.5" };
            usage(format!(
                "'{text}' is not {article} {kind} in {unit}: give a number above 0 with at most \
                 three decimals, such as {such} ({example})"
            ))
        }
        None => usage(format!("'{text}' is not a temperature limit in whole degrees C ({example})")),
    }
}

/// The control a word of `tune set` names.
fn control_of(word: &str) -> Option<ControlId> {
    CONTROL_WORDS.iter().find(|(typed, _)| *typed == word).map(|(_, id)| *id)
}

/// Whether a word reads like a number: a second value after a control's
/// value, rather than a control word.
fn looks_like_number(word: &str) -> bool {
    word.bytes().next().is_some_and(|b| b.is_ascii_digit() || b == b'.' || b == b'+')
}

/// Parses what follows `tune set`: one or more control words, each with its
/// value, in any order. A control named twice, an unknown control word, a
/// control without its value and a value not of its control's form are
/// usage errors. The values are sent together, in one `apply`; the shape
/// of the V/F curve comes apart, since the command reads the GPU's control
/// before it sends it.
pub(crate) fn parse_set(
    words: &[&str],
) -> Result<(TuningValues, Option<VfShapeSetting>), CliError> {
    if words.is_empty() {
        return Err(usage(format!(
            "tune set needs a control and its value (use: {CONTROLS}; {TEMP_EXAMPLE})"
        )));
    }
    let mut values = TuningValues::default();
    let mut form: Option<VfShapeSetting> = None;
    let mut previous: Option<&str> = None;
    let mut rest = words;
    while let [word, tail @ ..] = rest {
        let Some(id) = control_of(word) else {
            if let Some(control) = previous.filter(|_| looks_like_number(word)) {
                return Err(usage(format!(
                    "too many arguments for 'tune set {control}': each control takes one value"
                )));
            }
            return Err(usage(format!("unknown control '{word}' (use: {CONTROLS})")));
        };
        let named = match id {
            ControlId::VfCurve => form.is_some(),
            _ => values.setting(id).is_some(),
        };
        if named {
            return Err(usage(format!(
                "{word} was named more than once: each control is given once in a 'tune set'"
            )));
        }
        let example = example_for(id);
        let [text, tail @ ..] = tail else {
            return Err(usage(format!("tune set {word} needs {} ({example})", what(id))));
        };
        if id == ControlId::VfCurve {
            form = Some(parse_vf(text).ok_or_else(|| not_a_value(id, text, example))?);
        } else {
            values = add_typed(values, id, text, example)?;
        }
        previous = Some(word);
        rest = tail;
    }
    Ok((values, form))
}
