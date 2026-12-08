//! Values as they are typed on the command line: a temperature in whole
//! degrees C, a power in watts, a current in amperes, an offset in whole
//! MHz with its sign, and the control words of `tune set` that name them.
//! Shared by `tune set` and `profile save`.
//!
//! Only the form of what was typed is checked here: no range is built in.
//! The range comes from the GPU, and the service judges every value by it.

use gt_core::{ControlId, ControlUnit, TuningValues};

use crate::source::CliError;
use crate::usage;

/// The control word of the memory clock offset, the one value of `tune
/// set` that may begin with `-`.
pub(crate) const MEM_CLOCK_WORD: &str = "mem-clock-offset";

/// The control words of `tune set`, with the control each names, in the
/// order the usage text lists them.
pub(crate) const CONTROL_WORDS: [(&str, ControlId); 7] = [
    ("temp-limit", ControlId::GpuTempLimit),
    ("power-limit", ControlId::PowerLimit),
    ("core-current", ControlId::CoreRailCurrentLimit),
    ("input-current", ControlId::InputCurrentLimit),
    ("memory-current", ControlId::MemoryRailCurrentLimit),
    ("platform-budget", ControlId::PlatformEnvelope),
    (MEM_CLOCK_WORD, ControlId::MemClockOffset),
];

/// The control words with what each takes, for messages.
const CONTROLS: &str = "temp-limit <degrees C>, power-limit <watts>, core-current <amperes>, \
                        input-current <amperes>, memory-current <amperes>, platform-budget \
                        <watts>, mem-clock-offset <MHz>";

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
        // No control word or option names these.
        ControlId::VfCurve | ControlId::Fans => None,
    }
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
    match typed_unit(id) {
        Some(unit) => format!("{} in {unit}", id.label()),
        None => "the limit in whole degrees C".to_owned(),
    }
}

/// The example the messages of `tune set` give for a value of `id`.
fn example_for(id: ControlId) -> &'static str {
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
/// usage errors. The values are sent together, in one `apply`.
pub(crate) fn parse_set(words: &[&str]) -> Result<TuningValues, CliError> {
    if words.is_empty() {
        return Err(usage(format!(
            "tune set needs a control and its value (use: {CONTROLS}; {TEMP_EXAMPLE})"
        )));
    }
    let mut values = TuningValues::default();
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
        if values.value(id).is_some() {
            return Err(usage(format!(
                "{word} was named more than once: each control is given once in a 'tune set'"
            )));
        }
        let example = example_for(id);
        let [text, tail @ ..] = tail else {
            return Err(usage(format!("tune set {word} needs {} ({example})", what(id))));
        };
        let value = parse_value(id, text).ok_or_else(|| not_a_value(id, text, example))?;
        values = values.with(id, value).ok_or_else(|| not_a_value(id, text, example))?;
        previous = Some(word);
        rest = tail;
    }
    Ok(values)
}
