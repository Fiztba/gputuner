//! The engine facade used by the service and by the CLI's direct mode.
//!
//! It owns the discovered GPUs, the baselines and the background sampler.
//! Everything here reads, except tuning: `apply`, `revert` and recovery at
//! start write to hardware, journal first (see [`crate::tuning`]). The only
//! files it writes are the app's own baseline, settings, journal and
//! confirmed-writes files in the data folder, through the trust gate in
//! `gt-platform`.
//!
//! - `start` builds an engine: for the service, for the command line's
//!   direct mode, and from parts for tests.
//! - `health` says whether discovery should be repeated and gives the lines
//!   for the service log.
//! - `settings` keeps the machine settings.
//! - `tuning` holds the controls, apply, revert and the watch on what is
//!   applied.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gt_core::identity::{PowerSource, SystemInfo};
use gt_core::{
    BackendDescription, BackendHealth, Baseline, BaselineKey, BatteryAssistStats, CapabilityId,
    CapabilityScope, CapabilitySet, CapabilityState, CompatibilityReport, ExternalModification,
    GpuBackend, GpuError, GpuId, GpuIdentity, GpuReport, ItemError, MachineSettings,
    SettingsError, SystemSample, TelemetrySample,
};

use crate::baseline_store::{self, Book, Built, JournalFinding, Kept, StoreError};
use crate::discovery::{DiscoveredGpu, Guarded};
use crate::events::Subscribers;
use crate::sampler::{PassPanics, SampleEvent, Sampler, SamplerConfig, SystemSource};
use crate::settings_store::{SettingsStoreError, Trust};
use crate::tuning::Tuning;

mod health;
mod settings;
mod start;
mod tuning;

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
    /// reports now. Read-only.
    fn build(&self, identity: &GpuIdentity, hint: Option<&ExternalModification>) -> Built {
        let backend: &dyn GpuBackend = self.backend.as_ref();
        let reason = self.fallback_reason.as_ref();
        baseline_store::build_baseline(backend, identity, reason, hint, unix_now())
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
    sampler: Sampler,
}

/// How often driver and VBIOS versions are re-read at most.
const IDENTITY_RECHECK: Duration = Duration::from_secs(2);
/// How often a baseline that was held back is built again, and a store that
/// failed is tried again, at most.
const HELD_BACK_RETRY: Duration = Duration::from_secs(30);

/// What can change while the engine runs.
struct Live {
    /// Current identities, in the order of `Engine::gpus`.
    identities: Vec<GpuIdentity>,
    book: Book,
    /// What could not be read in the newest baseline build of each GPU, in
    /// the order of `Engine::gpus`.
    build_errors: Vec<Vec<ItemError>>,
    checked: Option<Instant>,
    /// When held-back baselines were last built again.
    rebuilt: Option<Instant>,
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

    /// Stores the complete baselines that are not in the baseline file yet.
    /// Without a folder, or in an engine that only reads, they stay in
    /// memory.
    fn store_pending(&self, live: &mut Live) {
        if !self.writes {
            return;
        }
        let Some((dir, trust)) = &self.store else { return };
        match start::store_unstored(&mut live.book, dir, trust) {
            Ok(_) => live.refresh_failures.clear(),
            Err(error) => live.refresh_failures = vec![error.to_string()],
        }
    }

    /// Keeps identities and baselines current, at most once per
    /// [`IDENTITY_RECHECK`].
    ///
    /// Driver and VBIOS versions are re-read. When a GPU's baseline key has
    /// changed (a driver update while running), the cached identity is
    /// updated and a baseline for the new key is built. A field the re-read
    /// could not provide keeps its old value, so a transient failure
    /// changes nothing.
    ///
    /// A baseline that was held back because something could not be read is
    /// built again, at most once per [`HELD_BACK_RETRY`], and replaces the
    /// one in memory. Whatever is complete and not yet stored is then
    /// stored; a store that failed earlier is tried again at the same pace,
    /// with the folder judged afresh each time. A stored baseline is never
    /// built again or replaced.
    fn refresh(&self, live: &mut Live) {
        if live.checked.is_some_and(|t| t.elapsed() < IDENTITY_RECHECK) {
            return;
        }
        live.checked = Some(Instant::now());
        let retry = live.rebuilt.is_none_or(|t| t.elapsed() >= HELD_BACK_RETRY);
        if retry {
            live.rebuilt = Some(Instant::now());
        }
        let mut offered = false;
        for (index, gpu) in self.gpus.iter().enumerate() {
            let identity = &mut live.identities[index];
            let old_key = BaselineKey::from_identity(identity);
            if let Some(now) = gpu.backend.current_identity(&identity.id) {
                if now.vbios_version.is_some() {
                    identity.vbios_version = now.vbios_version;
                }
                if now.driver.version.is_some() {
                    identity.driver = now.driver;
                }
            }
            let key = BaselineKey::from_identity(identity);
            let wanted = match live.book.kept(&key) {
                None => key != old_key,
                Some(Kept::HeldBack(_)) => retry,
                Some(Kept::Stored | Kept::Memory) => false,
            };
            if wanted {
                let built = gpu.build(identity, self.journal.hint.as_ref());
                live.build_errors[index] = built.errors.clone();
                live.book.offer(built);
                offered = true;
            }
        }
        if offered || retry {
            self.store_pending(live);
        }
    }

    /// Keeps identities and baselines current: re-reads driver and VBIOS
    /// versions, builds a baseline for a new driver, builds a held-back
    /// baseline again and stores what is complete. Reading an identity, a
    /// baseline or the report does this by itself; whoever runs the engine
    /// may call it from a timer as well, so that a baseline that was held
    /// back at start is completed and stored even when no client ever asks.
    /// Cheap to call often: it does nothing more than once in two seconds,
    /// and builds again at most every thirty. Read-only toward hardware.
    ///
    /// It asks the backends, so it can take as long as a vendor call does.
    /// Do not call it from the thread that watches the sampler.
    pub fn refresh_baselines(&self) {
        let mut live = self.live();
        self.refresh(&mut live);
    }

    /// The identity of a GPU as last re-read.
    pub fn identity(&self, gpu: &GpuId) -> Option<GpuIdentity> {
        let mut live = self.live();
        self.refresh(&mut live);
        live.identities.iter().find(|i| &i.id == gpu).cloned()
    }

    /// The baseline recorded for a GPU's hardware, VBIOS and current driver.
    /// It may be one that is held in memory only; see
    /// [`Engine::discovery_lines`] for where each baseline stands.
    pub fn baseline(&self, gpu: &GpuId) -> Option<Baseline> {
        let mut live = self.live();
        self.refresh(&mut live);
        let identity = live.identities.iter().find(|i| &i.id == gpu)?;
        live.book.get(&BaselineKey::from_identity(identity)).cloned()
    }

    /// Why the newest attempt to store a baseline after start failed; empty
    /// when it worked or none was made. Plain sentences for the log.
    pub fn refresh_failures(&self) -> Vec<String> {
        self.live().refresh_failures.clone()
    }

    /// The newest sample for a GPU.
    pub fn latest(&self, gpu: &GpuId) -> Option<TelemetrySample> {
        self.sampler.latest(gpu)
    }

    /// Samples newer than `since_ms`, oldest first, at most the newest `max`.
    pub fn history(&self, gpu: &GpuId, since_ms: Option<u64>, max: usize) -> Vec<TelemetrySample> {
        self.sampler.history(gpu, since_ms, max)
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
    pub fn system_capabilities(&self) -> CapabilitySet {
        let mut set = CapabilitySet::new();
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
    /// takes. Dropping the engine does the same.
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

    /// Builds the compatibility report from fresh read-only queries.
    pub fn report(&self, app_version: &str) -> CompatibilityReport {
        let mut report = CompatibilityReport::new(
            app_version,
            unix_now(),
            self.system.machine.clone(),
            self.system.cpu.clone(),
        );
        report.system_capabilities = self.system_capabilities();
        for gpu in &self.gpus {
            let description = gpu.backend.describe();
            report.gpus.push(self.gpu_report(gpu, &description));
            if !report.backends.contains(&description) {
                report.backends.push(description);
            }
        }
        report
    }

    fn gpu_report(&self, gpu: &EngineGpu, description: &BackendDescription) -> GpuReport {
        let id = &gpu.identity.id;
        let current = self.identity(id).unwrap_or_else(|| gpu.identity.clone());
        let mut out = GpuReport::new(current);
        out.backend = Some(description.name.clone());
        out.errors.extend(gpu.identity_errors.iter().cloned());
        if let Some(reason) = &gpu.fallback_reason {
            out.errors.push(ItemError::new("vendor_backend", reason.clone()));
        }
        let capabilities = gpu.backend.capabilities(id);
        out.capabilities = capabilities.value;
        // System-scoped ids never appear under a GPU, whatever a backend says.
        out.capabilities.retain_scope(CapabilityScope::Gpu);
        out.errors.extend(capabilities.errors);
        let limits = gpu.backend.read_limits(id);
        out.limits = limits.value;
        out.errors.extend(limits.errors);
        if let Some(baseline) = self.baseline(id) {
            out.apply_baseline(&baseline);
        }
        let found = gpu.backend.detect_modifications(id);
        out.errors.extend(found.errors);
        for modification in found.value {
            out.add_modification(modification);
        }
        out
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_health;
#[cfg(test)]
mod tests_store;
#[cfg(test)]
mod tests_tuning;
#[cfg(test)]
mod tests_tuning_faults;
#[cfg(test)]
mod tests_tuning_recovery;
