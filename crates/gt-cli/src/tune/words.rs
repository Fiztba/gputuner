//! Values as they are typed on the command line: a temperature in whole
//! degrees C, a power in watts, and the control words of `tune set` that
//! name them. Shared by `tune set` and `profile save`.
//!
//! Only the form of what was typed is checked here: no range is built in.
//! The range comes from the GPU, and the service judges every value by it.

use gt_core::{ControlId, TuningValues};

use crate::source::CliError;
use crate::usage;

/// The control words of `tune set`, with the control each names, in the
/// order the usage text lists them.
pub(crate) const CONTROL_WORDS: [(&str, ControlId); 3] = [
    ("temp-limit", ControlId::GpuTempLimit),
    ("power-limit", ControlId::PowerLimit),
    ("platform-budget", ControlId::PlatformEnvelope),
];

/// The control words with what each takes, for messages.
const CONTROLS: &str = "temp-limit <degrees C>, power-limit <watts>, platform-budget <watts>";

/// The example the messages of `tune set` give for a temperature.
const TEMP_EXAMPLE: &str = "for example: gputuner tune set temp-limit 80";

/// The example the messages of `tune set` give for watts.
const WATTS_EXAMPLE: &str = "for example: gputuner tune set power-limit 150 platform-budget 250";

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

/// Reads a power typed in watts ("150", "150.5", "150.125") as milliwatts.
/// Digits with at most three decimals, so the value is exact; no sign and
/// no unit. `None` for anything else, for zero, and for a number too large
/// to be written in the milliwatts of the wire.
pub(crate) fn parse_watts(text: &str) -> Option<u32> {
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
    let mw = whole.parse::<u32>().ok()?.checked_mul(1000)?.checked_add(thousandths)?;
    (mw > 0).then_some(mw)
}

/// The value typed for `id`, in the control's unit on the wire. `None`
/// when it is not a value of the form that control takes.
pub(crate) fn parse_value(id: ControlId, text: &str) -> Option<i64> {
    match id {
        ControlId::GpuTempLimit => parse_degrees(text).map(i64::from),
        ControlId::PowerLimit | ControlId::PlatformEnvelope => parse_watts(text).map(i64::from),
        ControlId::VfCurve | ControlId::MemClockOffset | ControlId::Fans => None,
    }
}

/// What a value of `id` is typed as, after "needs": `the limit in whole
/// degrees C`, `the power limit in watts`.
pub(crate) fn what(id: ControlId) -> &'static str {
    match id {
        ControlId::PowerLimit => "the power limit in watts",
        ControlId::PlatformEnvelope => "the platform power budget in watts",
        _ => "the limit in whole degrees C",
    }
}

/// The usage error for `text`, typed as a value of `id` and not of its
/// form. `example` ends the message, for a temperature.
pub(crate) fn not_a_value(id: ControlId, text: &str, example: &str) -> CliError {
    match id {
        ControlId::PowerLimit | ControlId::PlatformEnvelope => {
            let kind = if id == ControlId::PowerLimit {
                "a power limit"
            } else {
                "a platform power budget"
            };
            usage(format!(
                "'{text}' is not {kind} in watts: give a number above 0 with at most three \
                 decimals, such as 150 or 150.5 ({example})"
            ))
        }
        _ => usage(format!("'{text}' is not a temperature limit in whole degrees C ({example})")),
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
        let example = if id == ControlId::GpuTempLimit { TEMP_EXAMPLE } else { WATTS_EXAMPLE };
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
