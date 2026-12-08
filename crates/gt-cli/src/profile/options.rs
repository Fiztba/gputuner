//! The value options of `profile save`: `--temp-limit <degrees C>`,
//! `--power-limit <watts>`, `--core-current <amperes>`, `--input-current
//! <amperes>`, `--memory-current <amperes>`, `--platform-budget <watts>`
//! and `--mem-clock-offset <MHz>`, as typed. Only their form is checked
//! here; the service judges every value.

use gt_core::{ControlId, TuningValues};

use crate::source::CliError;
use crate::tune::words::{is_negative_number, not_a_value, parse_value, what};
use crate::usage;

/// The example the messages of `profile save` give.
pub(super) const EXAMPLE: &str = "for example: gputuner profile save Quiet --temp-limit 80";

/// The value options, with the control each sets, in the order the usage
/// text lists them.
const OPTIONS: [(&str, ControlId); 7] = [
    ("--temp-limit", ControlId::GpuTempLimit),
    ("--power-limit", ControlId::PowerLimit),
    ("--core-current", ControlId::CoreRailCurrentLimit),
    ("--input-current", ControlId::InputCurrentLimit),
    ("--memory-current", ControlId::MemoryRailCurrentLimit),
    ("--platform-budget", ControlId::PlatformEnvelope),
    ("--mem-clock-offset", ControlId::MemClockOffset),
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
    /// offset such as `-200` is a value), and may be given once.
    pub fn take(&mut self, index: usize, value: Option<&'a str>) -> Result<(), CliError> {
        let Some(((name, id), slot)) = OPTIONS.iter().zip(self.typed.iter_mut()).nth(index)
        else {
            return Err(usage("unknown value option"));
        };
        let value = value
            .filter(|value| {
                let offset = *id == ControlId::MemClockOffset && is_negative_number(value);
                !value.is_empty() && (!value.starts_with('-') || offset)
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

    /// The values given, read in their controls' units. Empty when none was
    /// given; a value not of its control's form is a usage error.
    pub(super) fn values(&self) -> Result<TuningValues, CliError> {
        let mut values = TuningValues::default();
        for ((_, id), typed) in OPTIONS.iter().zip(self.typed) {
            let Some(text) = typed else { continue };
            let value = parse_value(*id, text).ok_or_else(|| not_a_value(*id, text, EXAMPLE))?;
            values = values.with(*id, value).ok_or_else(|| not_a_value(*id, text, EXAMPLE))?;
        }
        Ok(values)
    }
}
