//! The reads of Windows' own bookkeeping that tell what Windows says of a
//! GPU without asking the device ([`WindowsReads`]), and the real ones
//! ([`PlatformReads`]). The service matches its engine's GPUs to what
//! these return; tests put their own in their place.
//!
//! None of them calls a vendor library. The display adapters and the
//! monitors come from SetupAPI and the configuration manager, the power
//! state from the configuration manager's record, the engines' use from
//! Windows' performance counters, the adapters' LUIDs and outputs from
//! DXGI's enumeration.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use gt_gpu_generic::EngineUse;
pub use gt_gpu_generic::{AdapterInfo, Luid};
use gt_platform::devices::DisplayAdapter;

/// How long after the counters could not be opened they are tried again.
pub const COUNTERS_RETRY: Duration = Duration::from_secs(60);

/// The longest one read of the engines' counters may take before it is
/// treated as failed: a quarter of the sampler's second. This app's choice.
pub const USE_READ_LIMIT: Duration = Duration::from_millis(250);

/// What the service reads of Windows for the idle GPU. Every call is a
/// read; none asks a device or a vendor library.
pub trait WindowsReads: Send + Sync {
    /// The display adapters present now (SetupAPI).
    fn display_adapters(&self) -> Result<Vec<DisplayAdapter>, String>;

    /// The hardware adapters DXGI enumerates, each with its count of
    /// outputs for those `count_outputs` names (`None` for the rest, and
    /// where DXGI cannot tell, as in session 0).
    fn dxgi_adapters(
        &self,
        count_outputs: &dyn Fn(&AdapterInfo) -> bool,
    ) -> Result<Vec<(AdapterInfo, Option<u32>)>, String>;

    /// The device instance id of the adapter of every monitor present, one
    /// entry per monitor (the configuration manager's device tree).
    fn monitor_parents(&self) -> Result<Vec<String>, String>;

    /// Whether the device instance `instance_id` is on (D0), by the
    /// configuration manager's record; `None` where it cannot be read.
    fn device_on(&self, instance_id: &str) -> Option<bool>;

    /// The busiest engine type's utilisation of each adapter of `luids`
    /// since the call before, in percent (`None` for an adapter the
    /// counters do not hold); `None` as a whole while nothing is known (the
    /// first call after the counters were opened, or they cannot be read).
    fn engine_use(&self, luids: &[Luid]) -> Option<Vec<Option<f64>>>;
}

/// The counters, open or not.
enum Counters {
    Closed,
    Open(EngineUse),
    /// Opening failed at this moment: not tried again before
    /// [`COUNTERS_RETRY`] has passed.
    Failed(Instant),
}

/// The real reads, for the installed service.
pub struct PlatformReads {
    counters: Mutex<Counters>,
}

impl Default for PlatformReads {
    fn default() -> Self {
        Self { counters: Mutex::new(Counters::Closed) }
    }
}

impl PlatformReads {
    fn counters(&self) -> MutexGuard<'_, Counters> {
        self.counters.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl WindowsReads for PlatformReads {
    fn display_adapters(&self) -> Result<Vec<DisplayAdapter>, String> {
        gt_platform::devices::enumerate_display_adapters().map_err(|error| error.to_string())
    }

    fn dxgi_adapters(
        &self,
        count_outputs: &dyn Fn(&AdapterInfo) -> bool,
    ) -> Result<Vec<(AdapterInfo, Option<u32>)>, String> {
        gt_gpu_generic::enumerate_adapters_with_outputs(count_outputs)
            .map_err(|error| error.to_string())
    }

    fn monitor_parents(&self) -> Result<Vec<String>, String> {
        gt_platform::devices::monitor_parents().map_err(|error| error.to_string())
    }

    fn device_on(&self, instance_id: &str) -> Option<bool> {
        gt_platform::device_power::device_is_on(instance_id)
    }

    fn engine_use(&self, luids: &[Luid]) -> Option<Vec<Option<f64>>> {
        let mut counters = self.counters();
        if let Counters::Failed(at) = &*counters {
            if at.elapsed() < COUNTERS_RETRY {
                return None;
            }
            *counters = Counters::Closed;
        }
        if matches!(&*counters, Counters::Closed) {
            *counters = match EngineUse::open() {
                Ok(open) => Counters::Open(open),
                Err(_) => Counters::Failed(Instant::now()),
            };
        }
        let Counters::Open(open) = &mut *counters else { return None };
        let began = Instant::now();
        let read = open.busiest(luids);
        // The list of instances has no bound (one for every process that
        // uses a GPU), and this runs in every pass of the sampler. A read
        // that took too long is treated as one that failed: nothing is
        // known of the engines, which keeps the GPUs awake, and the
        // counters are left alone for a while.
        if began.elapsed() > USE_READ_LIMIT {
            *counters = Counters::Failed(Instant::now());
            return None;
        }
        match read {
            Ok(read) => read,
            // Opened afresh at the next call, which then knows nothing.
            Err(_) => {
                *counters = Counters::Closed;
                None
            }
        }
    }
}
