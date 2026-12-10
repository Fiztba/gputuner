//! Values above a control's factory maximum: which they are, and the
//! refusal of one for a client without the `override` level. Pure.
//!
//! Only the limits whose factory maximum the power-ceiling override raises
//! (the power limit, the core rail and the input current limit) have a
//! value above it to speak of; see `view::limits`.

use gt_core::{ControlId, TuningValues};

use super::view::{self, Seen};
use super::write::{named, show};
use super::TuningError;

/// A value above its control's factory maximum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AboveMax {
    /// The control.
    pub id: ControlId,
    /// The value.
    pub value: i64,
    /// The control's factory maximum: the top of its range with `tune`.
    /// `None` when it is not known.
    pub max: Option<i64>,
}

impl AboveMax {
    /// The value and the factory maximum as words: `the power limit of
    /// 180.0 W, above its factory maximum of 175.0 W`.
    pub(crate) fn words(&self) -> String {
        let (id, value) = (self.id, show(self.id, self.value));
        match self.max {
            Some(max) => {
                format!("{} of {value}, above its factory maximum of {}", id.label(), show(id, max))
            }
            None => format!("{} of {value}, whose factory maximum is not known", id.label()),
        }
    }
}

/// The refusal of a value above the factory maximum for a client without
/// the `override` level.
pub(super) fn needs_override(above: &AboveMax) -> TuningError {
    let up_to = above.max.map(|max| format!(" Up to {}, the `tune` level is enough.", show(above.id, max)));
    TuningError::NeedsOverride(format!(
        "nothing was applied: {}, is asked for, and a limit above the factory maximum needs an \
         elevated administrator (the `override` access level, held by a terminal opened with \
         \"Run as administrator\").{}",
        above.words(),
        up_to.unwrap_or_default()
    ))
}

/// The values of `values` that lie above their control's factory maximum
/// as `seen` shows it, whether or not they could be applied: of the limits
/// whose factory maximum an override raises (the power limit, the core rail
/// and the input current limit); no other control has a value above its
/// factory maximum to speak of. A control that `seen` does not list, or
/// whose factory maximum is not known, counts as above it (`max` is then
/// `None`): whoever asks decides whether to fail closed. The fans and the
/// V/F curve are not raisable and hold no number: they are never above
/// anything. Pure.
pub(crate) fn above_factory_max(seen: &[Seen], values: &TuningValues) -> Vec<AboveMax> {
    let mut above = Vec::new();
    let numbers = named(values).into_iter().filter_map(|(id, value)| Some((id, value.number()?)));
    for (id, value) in numbers.filter(|(id, _)| view::raisable(*id)) {
        let max = seen.iter().find(|one| one.info.id == id).and_then(|one| one.info.max);
        if max.is_none_or(|max| value > max) {
            above.push(AboveMax { id, value, max });
        }
    }
    above
}

