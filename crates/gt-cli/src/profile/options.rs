//! The value options of `profile save`: `--temp-limit <degrees C>`,
//! `--power-limit <watts>`, `--core-current <amperes>`, `--input-current
//! <amperes>`, `--memory-current <amperes>`, `--platform-budget <watts>`,
//! `--mem-clock-offset <MHz>`, `--vf-curve <form>` and `--fans <setting>`,
//! as typed. Only their form is checked here, by the parsers `tune set`
//! uses; the service judges every value.

use gt_core::{ControlId, TuningValues, VfShapeSetting};

use crate::source::CliError;
use crate::tune::words::{add_typed, is_negative_form, is_negative_number, not_a_value, parse_vf, what};
use crate::usage;

/// The example the messages of `profile save` give.
pub(super) const EXAMPLE: &str = "for example: gputuner profile save Quiet --temp-limit 80";

/// The value options, with the control each sets, in the order the usage
/// text lists them.
const OPTIONS: [(&str, ControlId); 9] = [
    ("--temp-limit", ControlId::GpuTempLimit),
    ("--power-limit", ControlId::PowerLimit),
    ("--core-current", ControlId::CoreRailCurrentLimit),
    ("--input-current", ControlId::InputCurrentLimit),
    ("--memory-current", ControlId::MemoryRailCurrentLimit),
    ("--platform-budget", ControlId::PlatformEnvelope),
    ("--mem-clock-offset", ControlId::MemClockOffset),
    ("--vf-curve", ControlId::VfCurve),
    ("--fans", ControlId::Fans),
];

/// The value options as they were typed, before they are read.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ValueOptions<'a> {
    /// The text given for each of [`OPTIONS`], in its order.
    typed: [Option<&'a str>; OPTIONS.len()],
}

impl<'a> ValueOptions<'a> {
    /// Which value option `arg` is, by its index, with the value written
    /// after `=` when it was written so (`--power-limit=150`). `None` when
    /// `arg` is not a value option.
    pub fn option_of(arg: &'a str) -> Option<(usize, Option<&'a str>)> {
        OPTIONS.iter().enumerate().find_map(|(index, (name, _))| {
            if arg == *name {
                return Some((index, None));
            }
            arg.strip_prefix(name)?.strip_prefix('=').map(|value| (index, Some(value)))
        })
    }

    /// Takes `value` as the value of the option at `index`. The option needs
    /// a value, which is never another option (a negative memory clock
    /// offset such as `-200`, or a negative form of the V/F curve such as
    /// `-25`, is a value), and may be given once.
    pub fn take(&mut self, index: usize, value: Option<&'a str>) -> Result<(), CliError> {
        let Some(((name, id), slot)) = OPTIONS.iter().zip(self.typed.iter_mut()).nth(index)
        else {
            return Err(usage("unknown value option"));
        };
        let value = value
            .filter(|value| {
                let negative = match id {
                    ControlId::MemClockOffset => is_negative_number(value),
                    ControlId::VfCurve => is_negative_form(value),
                    _ => false,
                };
                !value.is_empty() && (!value.starts_with('-') || negative)
            })
            .ok_or_else(|| usage(format!("{name} needs {} ({EXAMPLE})", what(*id))))?;
        if slot.replace(value).is_some() {
            return Err(usage(format!("{name} was given more than once")));
        }
        Ok(())
    }

    /// The first value option that was given, for the message that says it
    /// belongs to `profile save` alone.
    pub fn first_given(&self) -> Option<&'static str> {
        OPTIONS.iter().zip(self.typed).find_map(|((name, _), typed)| typed.map(|_| *name))
    }

    /// The values given, read in their controls' units, but for the V/F
    /// curve (see [`ValueOptions::vf_form`]). Empty when none was given; a
    /// value not of its control's form is a usage error.
    pub(super) fn values(&self) -> Result<TuningValues, CliError> {
        let mut values = TuningValues::default();
        for ((_, id), typed) in OPTIONS.iter().zip(self.typed) {
            let Some(text) = typed.filter(|_| *id != ControlId::VfCurve) else { continue };
            values = add_typed(values, *id, text, EXAMPLE)?;
        }
        Ok(values)
    }

    /// The form of the V/F curve given with `--vf-curve`, as the shape it
    /// names: the profile holds the shape, which the service makes into the
    /// offset of every point at each apply. `None` when it was not given; a
    /// text not of the form is a usage error.
    pub(super) fn vf_form(&self) -> Result<Option<VfShapeSetting>, CliError> {
        let at = OPTIONS.iter().position(|(_, id)| *id == ControlId::VfCurve);
        let Some(text) = at.and_then(|at| self.typed[at]) else { return Ok(None) };
        let form = parse_vf(text).ok_or_else(|| not_a_value(ControlId::VfCurve, text, EXAMPLE))?;
        Ok(Some(form))
    }
}
