//! The points of every GPU's samples ("The history page" in
//! `docs/ARCHITECTURE.md`), which the sampler writes and the clients read.
//! It stands apart from an engine: the service makes one and gives it to
//! each engine it starts, so a discovery does not cost what was seen before.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use gt_core::{GpuId, TelemetrySample, Trend, TrendPoint, TrendSpan};

/// The records of the GPUs, by their ids. In memory only.
#[derive(Debug, Default)]
pub struct Trends(Mutex<HashMap<GpuId, Trend>>);

impl Trends {
    /// Takes the next sample of `gpu`.
    pub fn saw(&self, gpu: &GpuId, sample: &TelemetrySample) {
        let mut trends = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(trend) = trends.get_mut(gpu) {
            trend.saw(sample);
        } else {
            trends.entry(gpu.clone()).or_default().saw(sample);
        }
    }

    /// The finished points of `gpu` that begin after `since_ms` (all when
    /// `None`), oldest first, and the stamp of its newest sample.
    pub fn points(
        &self,
        gpu: &GpuId,
        span: TrendSpan,
        since_ms: Option<u64>,
    ) -> (Vec<TrendPoint>, Option<u64>) {
        let trends = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        trends
            .get(gpu)
            .map_or_else(Default::default, |trend| (trend.points(span, since_ms), trend.seen_ms()))
    }
}
