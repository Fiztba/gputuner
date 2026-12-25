//! The engine facade used by the service and by the CLI's direct mode.
//!
//! It owns the discovered GPUs, the baselines and the background sampler.
//! Everything here reads, except tuning: `apply`, `apply_profile`, `revert`,
//! recovery at start and start-up apply write to hardware, journal first
//! (see [`crate::tuning`]); and the override: `apply_override` and
//! `remove_override` write the registry, the override journal first. The
//! only files it writes are the app's own baseline, settings, journal,
//! confirmed-writes, profiles, start-apply, firmware image and override
//! journal files in the data folder, the cap's journal and the budget's
//! numbers, through the trust gate in `gt-platform`.
//!
//! - `start` builds an engine: for the service, for the command line's
//!   direct mode, and from parts for tests.
//! - `baselines` keeps identities and baselines current, and takes an
//!   untrusted baseline again once the machine is shown to be back at
//!   factory.
//! - `health` says whether discovery should be repeated and gives the lines
//!   for the service log.
//! - `idle` takes the seam through which the service says what Windows
//!   says of each GPU, and gives the newest state of each GPU and the log's
//!   lines about each change ([`crate::idle`]).
//! - `report` builds the compatibility report.
//! - `close` closes the hardware when Windows is about to stop a display
//!   adapter; a closed engine does nothing to hardware from then on.
//! - `settings` keeps the machine settings.
//! - `tuning` holds the controls, apply, revert and the watch on what is
//!   applied.
//! - `profiles` holds the stored profiles, keeping one, and start-up apply.
//! - `validation` holds the test of a tune under way (see
//!   [`crate::validation`]).
//! - `ceiling` holds the power-ceiling override's state, takes a firmware
//!   image and plans an override; `override_write` writes one (the
//!   registry, journal first) and `override_remove` removes it;
//!   `override_after` decides at the start of the service in the runs of
//!   Windows after the write, and `override_check` makes the check two
//!   minutes into the first of them; both delete the values when they go.
//!   `override_reload` begins a reload of the graphics driver (the checks,
//!   the put-back, the record), takes the record back, and deletes this
//!   app's values through the registry alone when the adapter does not come
//!   back; the service restarts the adapter, the engine never does.
//!   `override_keep` keeps an override on trial; `override_hold` holds the
//!   power limit at the factory maximum while a ceiling is in force, which
//!   writes the `power_limit` control; `override_foreign` deletes the
//!   values in a GPU's driver key that this app did not write, through the
//!   display class key, once they are saved to a file. Every change of an
//!   override's state is sent to the engine's listeners as
//!   [`crate::EngineEvent::Override`].
//! - `cpu_cap` holds the cap on the processor's frequency, which **writes
//!   the power plan** it was given, its own journal first (see
//!   [`crate::cpu_cap`]).
//! - `budget` holds the adapter power budget's numbers and their
//!   calibration, which **keeps every core busy** through the load it was
//!   given and sets the cap at its floor through `cpu_cap` (see
//!   [`crate::budget`]).

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gt_core::identity::{PowerSource, SystemInfo};
use gt_core::{
    BackendHealth, BatteryAssistStats, CapabilityId, CapabilityScope, CapabilitySet,
    CapabilityState, ExternalModification, GpuBackend, GpuError, GpuId, GpuIdentity, ItemError,
    MachineSettings, SettingsError, SystemSample, TelemetrySample,
};

use crate::baseline_store::{self, Book, Built, JournalFinding, StoreError};
use crate::ceiling::{state, Images, OfflineRegistry, OverrideJournal};
use crate::discovery::{DiscoveredGpu, Guarded};
use crate::events::Subscribers;
use crate::sampler::{PassPanics, SampleEvent, Sampler, SamplerConfig, SystemSource};
use crate::settings_store::{SettingsStoreError, Trust};
use crate::trends::Trends;
use crate::tuning::Tuning;

mod baselines;
mod budget;
mod ceiling;
mod close;
mod cpu_cap;
mod health;
mod idle;
mod override_after;
mod override_check;
mod override_foreign;
mod override_hold;
mod override_keep;
mod override_read;
mod override_reload;
mod override_remove;
mod override_write;
mod power;
mod profiles;
mod report;
mod safeguard;
mod search;
mod settings;
mod start;
mod tuning;
mod validation;

pub use close::{CloseReport, EngineCloser, ADAPTER_RESTARTING};
pub use override_after::{OverrideTick, OVERRIDE_CHECK_AFTER};
pub use override_foreign::{ForeignRemoval, NO_CLASS_KEY};
pub use override_keep::PROOF_NOT_KEPT;
pub use override_read::FirmwareRead;
pub use override_reload::{NotBack, ReloadBegun};
pub use profiles::BootSessionSource;

/// The reason both system capabilities carry on a machine with no battery.
pub const NO_BATTERY_REASON: &str = "no battery";
/// The reason they carry when Windows did not say whether one is fitted.
pub const BATTERY_UNKNOWN_REASON: &str = "battery presence unknown";

/// System samples from the ring buffer with their battery-assist count.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SystemHistory {
    /// The samples, oldest first.
    pub samples: Vec<SystemSample>,
    /// How many of exactly these samples had `battery_assist` known, and set.
    pub battery_assist: BatteryAssistStats,
}

/// Why [`Engine::set_adapter_rating`] changed nothing.
#[derive(Debug, thiserror::Error)]
pub enum SetAdapterRatingError {
    /// The rating is outside the accepted input range.
    #[error(transparent)]
    Refused(#[from] SettingsError),
    /// The settings file could not be written in the data folder. There is
    /// no other place it may go.
    #[error("the settings could not be saved: {0}")]
    NotSaved(SettingsStoreError),
}

struct EngineGpu {
    identity: GpuIdentity,
    backend: Arc<Guarded>,
    /// The backend's short name, read once at start.
    backend_name: String,
    /// Whether the backend came up whole, read once at start: a backend
    /// loads its libraries when it is opened and never again.
    health: BackendHealth,
    fallback_reason: Option<GpuError>,
    identity_errors: Vec<ItemError>,
}

impl EngineGpu {
    fn adopt(gpu: DiscoveredGpu) -> Self {
        let backend = Arc::new(gpu.backend);
        Self {
            identity: gpu.identity,
            backend_name: backend.describe().name,
            health: backend.health(),
            backend,
            fallback_reason: gpu.fallback_reason,
            identity_errors: gpu.identity_errors,
        }
    }

    /// Builds this GPU's baseline for `identity` from what its backend
    /// reports now, with the old app's journal as a note when there is
    /// one, and the app's own override values taken out of what the backend
    /// found (`journal` is the GPU's override journal, `now` the run of
    /// Windows): see [`crate::ceiling::state::for_baseline`]. Read-only.
    fn build(
        &self,
        identity: &GpuIdentity,
        note: Option<&ExternalModification>,
        journal: Option<&OverrideJournal>,
        now: Option<u64>,
    ) -> Built {
        let backend: &dyn GpuBackend = self.backend.as_ref();
        let reason = self.fallback_reason.as_ref();
        let id = &identity.id;
        let filter = |found| {
            state::for_baseline(found, journal, now, || backend.read_override_values(id))
        };
        baseline_store::build_baseline_with(backend, identity, reason, note, unix_now(), &filter)
    }
}

/// Where the machine settings live.
enum SettingsHome {
    /// Nowhere: they are kept in memory (tests).
    Memory,
    /// In this folder, judged by this rule.
    Dir(PathBuf, Trust),
    /// There is no folder they may be written to, for the reason given: the
    /// data folder could not be located, or this engine only reads. A change
    /// is refused rather than kept where it would not survive a restart.
    Nowhere(String),
}

/// Discovery, baselines and sampling behind one object.
pub struct Engine {
    system: SystemInfo,
    gpus: Vec<EngineGpu>,
    live: Mutex<Live>,
    /// The folder baselines are read from and stored in, with its trust
    /// rule; `None` keeps them in memory.
    store: Option<(PathBuf, Trust)>,
    /// False for an engine that never writes `store` (direct mode).
    writes: bool,
    /// Why nothing is stored, when there is no folder or it is not written.
    memory_reason: &'static str,
    /// Whether this engine takes an untrusted baseline again once the
    /// machine is shown to be back at factory. False for an engine that
    /// only reads (direct mode) and for one built from parts: they hand out
    /// the baselines they were given.
    retakes: bool,
    /// The firmware images held in memory, for an engine with no folder it
    /// may write. Those in the data folder are read from there each time.
    images: Images,
    /// What looking for the old app's journal came to, once, at start.
    journal: JournalFinding,
    /// Problems that affected discovery as a whole.
    discovery_errors: Vec<ItemError>,
    /// Those, plus what could not be read while baselines were built at
    /// start.
    errors: Vec<ItemError>,
    /// Why baselines could not be loaded or stored at start.
    store_failures: Vec<StoreError>,
    /// Why discovery should be repeated; worked out once at start.
    degraded: Option<String>,
    system_source: Arc<dyn SystemSource>,
    settings: Mutex<MachineSettings>,
    settings_home: SettingsHome,
    settings_failures: Vec<SettingsStoreError>,
    /// Everyone who listens to this engine: the sampler's listeners, who
    /// are also told about tuning changes.
    events: Arc<Subscribers>,
    /// What is applied, with the journal and the confirmed writes behind
    /// it. Shared with every other engine of this process that uses the same
    /// data folder.
    tuning: Arc<Tuning>,
    /// Tells this run of Windows from the last one, for start-up apply and
    /// for taking an untrusted baseline again.
    boot_session: BootSessionSource,
    /// The display class key, through which `remove_foreign_override`
    /// deletes. `None` until the service gives the real one
    /// ([`Engine::use_class_key`]): no engine reaches the registry that way
    /// unless it is told to.
    class_key: Option<Arc<dyn OfflineRegistry + Send + Sync>>,
    /// Closing the hardware ([`Engine::close_hardware`]): the flag, shared
    /// with the sampler, and the backends to close.
    closing: Arc<close::Closing>,
    /// The power plan the cap on the processor's frequency is read and
    /// written through. `None` until it is given one
    /// ([`Engine::use_power_plan`]): no engine reaches the power plan
    /// unless it is told to.
    power_plan: Option<Arc<dyn crate::cpu_cap::PowerPlan>>,
    /// Whether Windows runs in Safe Mode ([`Engine::set_safe_mode`]).
    safe_mode: bool,
    /// The process of the service this one has replaced, after an update
    /// ([`Engine::set_replaces`]).
    replaces: Option<u32>,
    /// The load a calibration makes. `None` until it is given one
    /// ([`Engine::use_calibration_load`]): no engine keeps the cores busy
    /// unless it is told to.
    calibration_load: Option<Arc<dyn crate::budget::CalibrationLoad>>,
    /// The clock a calibration counts its seconds by, in milliseconds since
    /// 1970: the machine's, unless a test gives its own.
    calibration_clock: CalibrationClock,
    /// Which GPUs the engine's own periodic work may ask now ("The idle
    /// GPU"): shared with the sampler, which works it out in every pass.
    idle: Arc<crate::idle::Gate>,
    sampler: Sampler,
}

/// How often driver and VBIOS versions are re-read at most.
const IDENTITY_RECHECK: Duration = Duration::from_secs(2);
/// How often a baseline that was held back is built again, a key whose
/// baseline is untrusted is looked at again, and a store that failed is
/// tried again, at most.
const HELD_BACK_RETRY: Duration = Duration::from_secs(30);

/// A clock in milliseconds since 1970.
pub(crate) type CalibrationClock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// What can change while the engine runs.
struct Live {
    /// Current identities, in the order of `Engine::gpus`.
    identities: Vec<GpuIdentity>,
    book: Book,
    /// What could not be read in the newest baseline build of each GPU, in
    /// the order of `Engine::gpus`.
    build_errors: Vec<Vec<ItemError>>,
    /// What the newest look at each GPU's untrusted baseline came to, as a
    /// sentence for the log, in the order of `Engine::gpus`: taken again
    /// and why, or seen clean and waiting. `None` when there is nothing to
    /// say.
    look_notes: Vec<Option<String>>,
    checked: Option<Instant>,
    /// When held-back baselines were last built again, and untrusted ones
    /// looked at again.
    rebuilt: Option<Instant>,
    /// Set when something changed that may let an untrusted baseline be
    /// taken again (a firmware image was kept): the next refresh looks at
    /// once instead of at its usual pace.
    look_now: bool,
    /// Why the newest attempt to store a baseline after start failed.
    refresh_failures: Vec<String>,
}

/// What the machine runs on according to the newest system sample. `start`
/// is what was read once at discovery and is used only until a first sample
/// exists; after that the sample decides, and a sample that does not know
/// gives `Unknown` rather than the stale start value. Pure.
pub fn power_source_from(start: PowerSource, latest: Option<&SystemSample>) -> PowerSource {
    let Some(sample) = latest else { return start };
    match sample.on_ac {
        Some(true) => match start {
            // Keeps an adapter rating the machine itself reported at start.
            PowerSource::Ac { .. } => start,
            _ => PowerSource::Ac { adapter_power_mw: None },
        },
        Some(false) => PowerSource::Battery {
            charge_percent: sample.battery_percent.and_then(|p| u8::try_from(p).ok()),
        },
        None => PowerSource::Unknown,
    }
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn unix_now_ms() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
}

impl Engine {
    /// Machine facts and the GPU list read at start.
    pub fn system(&self) -> &SystemInfo {
        &self.system
    }

    /// What the machine is running on now, from the newest system sample
    /// (see [`power_source_from`]). [`Engine::system`] holds the value read
    /// once at start, which goes stale when the adapter is unplugged.
    pub fn power_source_now(&self) -> PowerSource {
        power_source_from(self.system.power_source, self.latest_system().as_ref())
    }

    /// Problems met at start that are not tied to one report section:
    /// what affected discovery as a whole, and what could not be read while
    /// the baselines were built.
    pub fn errors(&self) -> &[ItemError] {
        &self.errors
    }

    /// Why baselines could not be loaded or stored at start, if that
    /// happened. They are then held in memory.
    pub fn store_failures(&self) -> &[StoreError] {
        &self.store_failures
    }

    /// The folder baselines are read from and, unless the engine only
    /// reads, stored in; `None` when they are kept in memory only.
    pub fn store_dir(&self) -> Option<&Path> {
        self.store.as_ref().map(|(dir, _)| dir.as_path())
    }

    /// What looking for the old app's journal came to at start.
    pub fn legacy_journal(&self) -> &JournalFinding {
        &self.journal
    }

    fn live(&self) -> MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The newest sample for a GPU.
    pub fn latest(&self, gpu: &GpuId) -> Option<TelemetrySample> {
        self.sampler.latest(gpu)
    }

    /// Samples newer than `since_ms`, oldest first, at most the newest `max`.
    pub fn history(&self, gpu: &GpuId, since_ms: Option<u64>, max: usize) -> Vec<TelemetrySample> {
        self.sampler.history(gpu, since_ms, max)
    }

    /// The points made of each GPU's samples, for a longer look back.
    pub fn trends(&self) -> Arc<Trends> {
        self.sampler.trends()
    }

    /// Gives the engine a record to go on in. The service hands every engine
    /// the same one, so that what was seen before a discovery is not lost
    /// with the engine it was seen by.
    pub fn use_trends(&mut self, trends: Arc<Trends>) {
        self.sampler.use_trends(trends);
    }

    /// The newest system sample (mains and battery), if one has been taken.
    pub fn latest_system(&self) -> Option<SystemSample> {
        self.sampler.latest_system()
    }

    /// System samples newer than `since_ms`, oldest first, at most the newest
    /// `max`, with the battery-assist count over exactly those samples.
    pub fn system_history(&self, since_ms: Option<u64>, max: usize) -> SystemHistory {
        let samples = self.sampler.system_history(since_ms, max);
        let battery_assist = BatteryAssistStats::from_samples(&samples);
        SystemHistory { samples, battery_assist }
    }

    /// What the machine as a whole can do, from a fresh read-only battery
    /// query. Both ids are always present.
    ///
    /// `battery_telemetry` is `read_only` when a battery is fitted and its
    /// state can be read. `adapter_budget` is then `read_only` too, which
    /// here means detect and report only: battery assist is detected and the
    /// stored adapter rating is reported, and no limit is changed. Otherwise
    /// both are `unavailable`, with the reason "no battery" only when
    /// Windows said there is none, "battery presence unknown" when it did
    /// not say (unknown is not absent), or the read error. The set holds
    /// system-scoped ids only.
    ///
    /// `cpu_power` does not depend on the battery: it is `read_only` while
    /// the meter of the CPU package's draw is open, and otherwise
    /// `unavailable` with the meter's reason. Asking does not read the meter.
    pub fn system_capabilities(&self) -> CapabilitySet {
        let mut set = CapabilitySet::new();
        set.set(
            CapabilityId::CpuPower,
            match self.sampler.cpu_power() {
                Ok(()) => CapabilityState::ReadOnly,
                Err(reason) => CapabilityState::unavailable(reason),
            },
        );
        match self.system_source.read(unix_now_ms()).map(|sample| sample.battery_present) {
            Ok(Some(true)) => {
                set.set(CapabilityId::BatteryTelemetry, CapabilityState::ReadOnly);
                set.set(CapabilityId::AdapterBudget, CapabilityState::ReadOnly);
            }
            Ok(Some(false)) => set.fill_missing_system(NO_BATTERY_REASON),
            Ok(None) => set.fill_missing_system(BATTERY_UNKNOWN_REASON),
            Err(reason) => set.fill_missing_system(&reason),
        }
        set.retain_scope(CapabilityScope::System);
        set
    }

    /// Whether the CPU package's draw could be read when this engine
    /// started: `Err` with the reason, in a sentence, when its meter could
    /// not be opened. Fixed for the engine's life, for the discovery log;
    /// [`Engine::system_capabilities`] says how it stands now.
    pub fn cpu_power_at_start(&self) -> Result<(), String> {
        self.sampler.cpu_power_at_start()
    }

    /// Receives every sample taken from now on. Tuning changes are not
    /// among them; see [`Engine::subscribe_events`] for both.
    pub fn subscribe(&self) -> Receiver<SampleEvent> {
        self.sampler.subscribe()
    }

    /// The sampler settings in use.
    pub fn sampler_config(&self) -> SamplerConfig {
        self.sampler.config()
    }

    /// How long ago a sampling pass last completed, counting only the time
    /// the machine was awake; before the first pass has completed, the time
    /// since the engine started. `None` once sampling was told to stop. A
    /// supervisor compares it with its limit to notice a sampler that is
    /// stuck in a vendor call or keeps panicking. See
    /// [`Sampler::last_pass_age`].
    pub fn last_pass_age(&self) -> Option<Duration> {
        self.sampler.last_pass_age()
    }

    /// The sampling passes that ended in a panic: how many in a row up to
    /// now (zero after a pass that completed), how many in all, and the
    /// message of the newest. Such a pass is caught and the next one runs
    /// at its usual time.
    pub fn sampler_panics(&self) -> PassPanics {
        self.sampler.pass_panics()
    }

    /// Stops sampling and waits for the sampler thread, however long that
    /// takes. Dropping the engine does the same. Writes nothing, also on a
    /// closed engine: putting back what was applied is the service's
    /// call, and a closed engine refuses it.
    pub fn shutdown(&mut self) {
        self.sampler.shutdown();
    }

    /// Stops sampling and waits for the sampler thread at most `limit`.
    /// Returns false when the thread did not finish in time: it is stuck in
    /// a call that cannot be cancelled and is left behind, dropping the
    /// engine no longer waits for it, and the caller ends the process.
    pub fn shutdown_within(&self, limit: Duration) -> bool {
        self.sampler.shutdown_within(limit)
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_behind;
#[cfg(test)]
mod tests_budget;
#[cfg(test)]
mod tests_budget_unwatched;
#[cfg(test)]
mod tests_budget_ends;
#[cfg(test)]
mod tests_budget_guard;
#[cfg(test)]
mod tests_budget_load;
#[cfg(test)]
mod tests_budget_lock;
#[cfg(test)]
mod tests_budget_resting;
#[cfg(test)]
mod tests_budget_reserve;
#[cfg(test)]
mod tests_budget_switch;
#[cfg(test)]
mod tests_ceiling;
#[cfg(test)]
mod tests_close;
#[cfg(test)]
mod tests_close_shutdown;
#[cfg(test)]
mod tests_cpu_cap;
#[cfg(test)]
mod tests_cpu_cap_watch;
#[cfg(test)]
mod tests_cpu_cap_classes;
#[cfg(test)]
mod tests_cpu_cap_second;
#[cfg(test)]
mod tests_cpu_cap_groups;
#[cfg(test)]
mod tests_budget_leftovers;
#[cfg(test)]
mod tests_cpu_power;
#[cfg(test)]
mod tests_ceiling_path;
#[cfg(test)]
mod tests_ceiling_store;
#[cfg(test)]
mod tests_compare;
#[cfg(test)]
mod tests_hold;
#[cfg(test)]
mod tests_current;
#[cfg(test)]
mod tests_current_watch;
#[cfg(test)]
mod tests_health;
#[cfg(test)]
mod tests_idle;
#[cfg(test)]
mod tests_image_read;
#[cfg(test)]
mod tests_override;
#[cfg(test)]
mod tests_override_after;
#[cfg(test)]
mod tests_override_event;
#[cfg(test)]
mod tests_override_foreign;
#[cfg(test)]
mod tests_override_leftovers;
#[cfg(test)]
mod tests_override_remove;
#[cfg(test)]
mod tests_reload;
#[cfg(test)]
mod tests_reload_after;
#[cfg(test)]
mod tests_plan;
#[cfg(test)]
mod tests_safe_mode;
#[cfg(test)]
mod tests_mem_clock;
#[cfg(test)]
mod tests_validation;
#[cfg(test)]
mod tests_fans;
#[cfg(test)]
mod tests_vf_curve;
#[cfg(test)]
mod tests_fan_loop;
#[cfg(test)]
mod tests_power;
#[cfg(test)]
mod tests_power_faults;
#[cfg(test)]
mod tests_power_profiles;
#[cfg(test)]
mod tests_power_values;
#[cfg(test)]
mod tests_power_watch;
#[cfg(test)]
mod tests_profiles;
#[cfg(test)]
mod tests_profiles_apply;
#[cfg(test)]
mod tests_profiles_recovery;
#[cfg(test)]
mod tests_raised;
#[cfg(test)]
mod tests_raised_start;
#[cfg(test)]
mod tests_raised_start_aside;
#[cfg(test)]
mod tests_raised_start_draft;
#[cfg(test)]
mod tests_safeguard;
#[cfg(test)]
mod tests_search;
#[cfg(test)]
mod tests_retake;
#[cfg(test)]
mod tests_retake_rules;
#[cfg(test)]
mod tests_sharing;
#[cfg(test)]
mod tests_startup;
#[cfg(test)]
mod tests_switching;
#[cfg(test)]
mod tests_after_update;
#[cfg(test)]
mod tests_startup_same_run;
#[cfg(test)]
mod tests_startup_gate;
#[cfg(test)]
mod tests_store;
#[cfg(test)]
mod tests_target;
#[cfg(test)]
mod tests_tuning;
#[cfg(test)]
mod tests_tuning_faults;
#[cfg(test)]
mod tests_tuning_recovery;
#[cfg(test)]
mod tests_tuning_unknown;
