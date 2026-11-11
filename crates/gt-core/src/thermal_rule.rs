//! The reduce-only rule for maximum-temperature limits.
//!
//! A temperature limit may only be lowered from the machine's own factory
//! value, never raised. When the factory value is unknown the control is
//! unavailable: there is nothing safe to compare against.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// The temperature limit that may actually be applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReduceOnlyDecision {
    /// Limit to apply, in milli-degrees C. Never above the factory value.
    pub allowed_mc: i32,
    /// True when the request was changed to fit the allowed range.
    pub clamped: bool,
}

/// The reduce-only rule could not be evaluated, so nothing may be written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReduceOnlyUnavailable {
    /// The machine's factory temperature limit is not known.
    #[error("factory temperature limit is unknown")]
    FactoryUnknown,
}

/// Applies the reduce-only rule to a requested temperature limit.
///
/// The result is `requested_mc` clamped into `hardware_min_mc..=factory_mc`.
/// The factory ceiling always wins: if the reported hardware minimum is above
/// the factory value (bad data), the factory value is returned.
///
/// Returns [`ReduceOnlyUnavailable::FactoryUnknown`] when `factory_mc` is
/// `None`.
pub fn reduce_only_temp_limit(
    requested_mc: i32,
    factory_mc: Option<i32>,
    hardware_min_mc: Option<i32>,
) -> Result<ReduceOnlyDecision, ReduceOnlyUnavailable> {
    let factory = factory_mc.ok_or(ReduceOnlyUnavailable::FactoryUnknown)?;
    let mut allowed = requested_mc;
    if let Some(min) = hardware_min_mc {
        allowed = allowed.max(min);
    }
    // Applied last so that no input can push the result above factory.
    allowed = allowed.min(factory);
    Ok(ReduceOnlyDecision {
        allowed_mc: allowed,
        clamped: allowed != requested_mc,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lower_request_passes_unchanged() {
        let d = reduce_only_temp_limit(80_000, Some(87_000), Some(65_000)).unwrap();
        assert_eq!(d, ReduceOnlyDecision { allowed_mc: 80_000, clamped: false });
        let d = reduce_only_temp_limit(87_000, Some(87_000), None).unwrap();
        assert!(!d.clamped);
    }

    #[test]
    fn request_above_factory_is_clamped_down() {
        let d = reduce_only_temp_limit(95_000, Some(87_000), None).unwrap();
        assert_eq!(d, ReduceOnlyDecision { allowed_mc: 87_000, clamped: true });
    }

    #[test]
    fn request_below_hardware_min_is_raised_to_min() {
        let d = reduce_only_temp_limit(10_000, Some(87_000), Some(65_000)).unwrap();
        assert_eq!(d, ReduceOnlyDecision { allowed_mc: 65_000, clamped: true });
    }

    #[test]
    fn unknown_factory_is_unavailable() {
        let e = reduce_only_temp_limit(80_000, None, Some(65_000)).unwrap_err();
        assert_eq!(e, ReduceOnlyUnavailable::FactoryUnknown);
        let json = serde_json::to_value(e).unwrap();
        assert_eq!(json, serde_json::json!({"kind": "factory_unknown"}));
    }

    #[test]
    fn never_exceeds_factory_even_with_bad_minimum() {
        for req in [i32::MIN, -1, 0, 70_000, 90_000, i32::MAX] {
            for min in [None, Some(i32::MIN), Some(60_000), Some(99_000), Some(i32::MAX)] {
                let d = reduce_only_temp_limit(req, Some(87_000), min).unwrap();
                assert!(d.allowed_mc <= 87_000);
                assert_eq!(d.clamped, d.allowed_mc != req);
            }
        }
    }
}
