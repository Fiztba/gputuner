//! Voltage/frequency curve model.

use serde::{Deserialize, Serialize};

/// One point of a voltage/frequency curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VfPoint {
    /// Zero-based position of the point as the driver numbers it.
    pub index: u32,
    /// Voltage of the point, microvolts.
    pub voltage_uv: Option<u32>,
    /// Frequency with no offset applied, kHz.
    pub stock_frequency_khz: Option<u32>,
    /// Frequency with the current offset applied, kHz.
    pub effective_frequency_khz: Option<u32>,
    /// Offset applied to the point, kHz.
    pub delta_khz: Option<i32>,
    /// Whether the driver lets this point be changed.
    pub editable: bool,
}

impl VfPoint {
    /// Offset derived from the two frequencies, when both are known.
    ///
    /// Useful as a cross-check against the driver-reported `delta_khz`.
    pub fn derived_delta_khz(&self) -> Option<i64> {
        let stock = i64::from(self.stock_frequency_khz?);
        let effective = i64::from(self.effective_frequency_khz?);
        Some(effective - stock)
    }
}

/// A voltage/frequency curve, points in driver order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VfCurve {
    /// The points, in the order the driver reported them.
    pub points: Vec<VfPoint>,
}

impl VfCurve {
    /// Builds a curve from points.
    pub fn new(points: Vec<VfPoint>) -> Self {
        Self { points }
    }

    /// Number of points.
    pub fn len(&self) -> usize {
        self.points.len()
    }

    /// True when the curve has no points.
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// Number of points the driver allows to be changed.
    pub fn editable_count(&self) -> usize {
        self.points.iter().filter(|p| p.editable).count()
    }

    /// Looks a point up by its driver index.
    pub fn point(&self, index: u32) -> Option<&VfPoint> {
        self.points.iter().find(|p| p.index == index)
    }

    /// Highest known effective frequency on the curve, kHz.
    pub fn max_effective_frequency_khz(&self) -> Option<u32> {
        self.points.iter().filter_map(|p| p.effective_frequency_khz).max()
    }

    /// True when any point carries a non-zero offset.
    pub fn has_offset(&self) -> bool {
        self.points.iter().any(|p| p.delta_khz.is_some_and(|d| d != 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(index: u32, stock: Option<u32>, delta: Option<i32>, editable: bool) -> VfPoint {
        let effective = match (stock, delta) {
            (Some(s), Some(d)) => Some((i64::from(s) + i64::from(d)) as u32),
            _ => stock,
        };
        VfPoint {
            index,
            voltage_uv: Some(700_000 + index * 6_250),
            stock_frequency_khz: stock,
            effective_frequency_khz: effective,
            delta_khz: delta,
            editable,
        }
    }

    #[test]
    fn derived_delta_needs_both_frequencies() {
        assert_eq!(point(0, Some(1_500_000), Some(-25_000), true).derived_delta_khz(), Some(-25_000));
        assert_eq!(point(0, None, Some(10), true).derived_delta_khz(), None);
    }

    #[test]
    fn curve_helpers() {
        let curve = VfCurve::new(vec![
            point(0, Some(1_000_000), Some(0), false),
            point(1, Some(2_000_000), Some(50_000), true),
            point(2, None, None, true),
        ]);
        assert_eq!(curve.len(), 3);
        assert!(!curve.is_empty());
        assert_eq!(curve.editable_count(), 2);
        assert_eq!(curve.max_effective_frequency_khz(), Some(2_050_000));
        assert!(curve.has_offset());
        assert_eq!(curve.point(1).unwrap().delta_khz, Some(50_000));
        assert!(curve.point(9).is_none());
        assert!(!VfCurve::default().has_offset());
        assert_eq!(VfCurve::default().max_effective_frequency_khz(), None);
    }

    #[test]
    fn json_round_trip_keeps_nulls() {
        let curve = VfCurve::new(vec![point(2, None, None, true)]);
        let json = serde_json::to_value(&curve).unwrap();
        assert!(json["points"][0]["stock_frequency_khz"].is_null());
        assert_eq!(json["points"][0]["editable"], true);
        assert_eq!(serde_json::from_value::<VfCurve>(json).unwrap(), curve);
    }
}
