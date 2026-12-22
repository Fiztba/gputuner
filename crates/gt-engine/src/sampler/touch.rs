//! Whether a GPU's backend still reads it.
//!
//! After Windows has reset the graphics driver under a load (a "TDR"), NVML
//! answered every query of the running service with "unknown error", for an
//! hour and more, while a program started then read the GPU as always
//! (development laptop, 2026-12-21, after a failed stability test). No
//! display adapter goes away in that, so the watch over them sees nothing.
//! What tells is that readings which were always there are gone: then the
//! libraries have to be opened anew.

use gt_core::TelemetrySample;

/// How long a GPU's readings have to have been there for their absence to
/// mean anything, in milliseconds of sampling.
const SURE_AFTER_MS: u64 = 10_000;

/// How long all of them have to be gone.
const LOST_AFTER_MS: u64 = 10_000;

/// What the samples of one GPU said so far, those in which it was left alone
/// apart.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Touch {
    read_ms: u64,
    silent_ms: u64,
}

impl Touch {
    /// Takes a sample of an awake GPU, which stands for `counted_ms`.
    pub(super) fn saw(&mut self, sample: &TelemetrySample, counted_ms: u64) {
        let (power, used) = (sample.power_mw.is_some(), sample.gpu_util_percent.is_some());
        if power && used {
            self.read_ms = self.read_ms.saturating_add(counted_ms);
        }
        if power || used || sample.limiter.is_some() {
            self.silent_ms = 0;
        } else {
            self.silent_ms = self.silent_ms.saturating_add(counted_ms);
        }
    }

    /// Whether the GPU was read before and is no longer.
    pub(super) fn is_lost(self) -> bool {
        self.read_ms >= SURE_AFTER_MS && self.silent_ms >= LOST_AFTER_MS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(power: Option<u32>, used: Option<u32>) -> TelemetrySample {
        TelemetrySample { power_mw: power, gpu_util_percent: used, ..TelemetrySample::empty(0) }
    }

    #[test]
    fn it_is_lost_once_readings_that_were_there_are_all_gone_for_ten_seconds() {
        let (whole, none) = (sample(Some(20_000), Some(3)), sample(None, None));
        let mut touch = Touch::default();
        (0..10).for_each(|_| touch.saw(&whole, 1_000));
        (0..9).for_each(|_| touch.saw(&none, 1_000));
        assert!(!touch.is_lost());
        // One reading that comes back starts the time again.
        touch.saw(&sample(None, Some(3)), 1_000);
        (0..9).for_each(|_| touch.saw(&none, 1_000));
        assert!(!touch.is_lost());
        touch.saw(&none, 1_000);
        assert!(touch.is_lost());
        touch.saw(&whole, 1_000);
        assert!(!touch.is_lost());
    }

    #[test]
    fn a_gpu_that_never_gave_both_readings_is_never_lost() {
        let mut touch = Touch::default();
        (0..100).for_each(|_| touch.saw(&sample(None, Some(3)), 1_000));
        (0..100).for_each(|_| touch.saw(&sample(None, None), 1_000));
        assert!(!touch.is_lost());
    }
}
