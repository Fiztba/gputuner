//! The speeds the cores run at, in the system sample (`docs/ARCHITECTURE.md`,
//! "CPU limits, one for each group of cores", rule 20): read only while the
//! adapter power budget is on, from Windows' counter `Actual Frequency`, and
//! put in the sample as the highest of each efficiency class. Nothing is
//! opened while the budget is off: the reader is opened when it is first
//! wanted and closed as soon as it is no longer wanted. Where Windows has no
//! such counter there is no reading.

use gt_core::cpu_cap::{class_speeds, ClassSpeeds, CoreGroup, LogicalProcessor};

use super::SystemSource;

/// The reason for a system source that does not read the cores' speeds.
pub const NO_SPEED_METER: &str = "this system source does not read the cores' speeds";

/// An open reader of each logical processor's speed.
pub trait SpeedMeter: Send {
    /// One reading: each logical processor's speed in MHz; `None` when this
    /// reading could not be made.
    fn read(&mut self) -> Option<Vec<(LogicalProcessor, u32)>>;
}

impl SpeedMeter for gt_platform::core_speed::CoreSpeeds {
    fn read(&mut self) -> Option<Vec<(LogicalProcessor, u32)>> {
        gt_platform::core_speed::CoreSpeeds::read(self)
    }
}

/// Whether the speeds are wanted now: the engine says, pass by pass.
pub type Wanted = std::sync::Arc<dyn Fn() -> bool + Send + Sync>;

/// The reader while it is open, with the groups it maps to classes.
#[derive(Default)]
pub(super) struct Speeds {
    open: Option<(Box<dyn SpeedMeter>, Vec<CoreGroup>)>,
    /// Set when opening failed while wanted: not tried again until the
    /// speeds have stopped being wanted once.
    failed: bool,
}

impl Speeds {
    /// One pass: with `wanted`, the highest speed of each class (the reader
    /// opened first when it is not open); without, the reader closed and
    /// nothing read.
    pub(super) fn pass(&mut self, wanted: bool, system: &dyn SystemSource) -> Option<ClassSpeeds> {
        if !wanted {
            self.open = None;
            self.failed = false;
            return None;
        }
        if self.open.is_none() && !self.failed {
            match (system.core_groups(), system.open_speed_meter()) {
                (Ok(groups), Ok(meter)) => self.open = Some((meter, groups)),
                _ => self.failed = true,
            }
        }
        let (meter, groups) = self.open.as_mut()?;
        let read = meter.read()?;
        Some(class_speeds(groups, &read))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;

    use gt_core::SystemSample;

    use super::*;

    /// A source that counts how often its reader is opened and read.
    #[derive(Default)]
    struct Counting {
        opens: Arc<AtomicU32>,
        reads: Arc<AtomicU32>,
        refuse: bool,
    }

    struct Meter(Arc<AtomicU32>);

    impl SpeedMeter for Meter {
        fn read(&mut self) -> Option<Vec<(LogicalProcessor, u32)>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            let lp = |number| LogicalProcessor { group: 0, number };
            Some(vec![(lp(0), 4_100), (lp(1), 4_400), (lp(16), 2_900)])
        }
    }

    impl SystemSource for Counting {
        fn read(&self, timestamp_ms: u64) -> Result<SystemSample, String> {
            Ok(SystemSample::empty(timestamp_ms))
        }

        fn open_speed_meter(&self) -> Result<Box<dyn SpeedMeter>, String> {
            self.opens.fetch_add(1, Ordering::SeqCst);
            if self.refuse {
                return Err("no counter".to_owned());
            }
            Ok(Box::new(Meter(Arc::clone(&self.reads))))
        }

        fn core_groups(&self) -> Result<Vec<CoreGroup>, String> {
            Ok(crate::testing::laptop_groups())
        }
    }

    #[test]
    fn nothing_is_opened_or_read_while_the_budget_is_off() {
        let source = Counting::default();
        let mut speeds = Speeds::default();
        for _ in 0..5 {
            assert_eq!(speeds.pass(false, &source), None);
        }
        assert_eq!((source.opens.load(Ordering::SeqCst), source.reads.load(Ordering::SeqCst)), (0, 0));
        // On: opened once, read each pass, the highest of each class.
        for _ in 0..3 {
            assert_eq!(speeds.pass(true, &source), Some([Some(2_900), Some(4_400), None]));
        }
        assert_eq!((source.opens.load(Ordering::SeqCst), source.reads.load(Ordering::SeqCst)), (1, 3));
        // Off again: closed, and nothing more is read.
        assert_eq!(speeds.pass(false, &source), None);
        assert!(speeds.open.is_none());
        assert_eq!(source.reads.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn a_reader_that_cannot_be_opened_is_tried_again_only_after_the_budget_was_off() {
        let source = Counting { refuse: true, ..Counting::default() };
        let mut speeds = Speeds::default();
        for _ in 0..3 {
            assert_eq!(speeds.pass(true, &source), None);
        }
        assert_eq!(source.opens.load(Ordering::SeqCst), 1);
        speeds.pass(false, &source);
        speeds.pass(true, &source);
        assert_eq!(source.opens.load(Ordering::SeqCst), 2);
    }
}
