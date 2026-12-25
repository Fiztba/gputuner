//! How an engine comes to be.
//!
//! - [`Engine::start`] is the service's way in: discovery, the old app's
//!   journal (looked up once), the stored baselines, a baseline for every
//!   GPU that has none, a look at every baseline that is untrusted, and the
//!   machine settings.
//! - [`Engine::start_read_only`] is the command line's direct mode: the same
//!   reads, and nothing is created, moved or written.
//! - [`Engine::from_parts`] takes everything as given, for tests.
//!
//! Baselines have one home, the folder a [`BaselineStore`] names. When that
//! folder cannot be located, created or trusted, nothing is read from it or
//! written to it and the baselines stay in memory; the reason is kept for
//! the log ([`Engine::store_failures`], [`Engine::discovery_lines`]). There
//! is no second place they may go.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gt_core::{Baseline, GpuBackend, ItemError, MachineSettings};

use super::baselines::{Lookout, Pass};
use super::close::Closing;
use super::{health, BootSessionSource, Engine, EngineGpu, Live, SettingsHome};
use crate::baseline_store::{self, BaselineStore, Book, JournalFinding, StoreError};
use crate::ceiling::Images;
use crate::discovery::{self, Discovery};
use crate::idle::{EngineWatch, Gate};
use crate::sampler::{GpuSource, PlatformSystemSource, Sampler, SamplerConfig, SystemSource};
use crate::settings_store::Trust;
use crate::tuning::Tuning;

/// Why an engine that was built from parts, or started with
/// [`BaselineStore::Memory`], stores nothing.
const NO_FOLDER: &str = "this engine was started without a folder to store in";
/// Why an engine in direct mode stores nothing.
const READ_ONLY: &str = "this engine only reads (direct mode) and stores nothing";
/// Why an engine whose data folder has no path stores nothing.
const UNRESOLVED: &str = "the data folder cannot be located";

/// What an engine is assembled from, besides what discovery found.
struct Plan {
    /// The folder baselines are read from and stored in, with its trust
    /// rule; `None` keeps everything in memory.
    store: Option<(PathBuf, Trust)>,
    /// False for an engine that reads `store` and never writes it.
    writes: bool,
    /// Why nothing is stored, when nothing is.
    memory_reason: &'static str,
    /// The baselines known before any is built.
    book: Book,
    journal: JournalFinding,
    /// Whether a baseline is built for every GPU that has none in `book`.
    build_missing: bool,
    /// Whether an untrusted baseline is taken again once the machine is
    /// shown to be back at factory: for the service's engine only.
    retakes: bool,
    /// What went wrong on the way here.
    store_failures: Vec<StoreError>,
}

impl Plan {
    /// Everything in memory, nothing built, for `reason`.
    fn memory(reason: &'static str) -> Self {
        Self {
            store: None,
            writes: false,
            memory_reason: reason,
            book: Book::default(),
            journal: JournalFinding::default(),
            build_missing: false,
            retakes: false,
            store_failures: Vec::new(),
        }
    }

    /// The plan for `store`: its folder, and the baselines stored there. A
    /// folder that cannot be located or read leaves the book empty and the
    /// reason in `store_failures`. Read-only: nothing is created. `writes`
    /// is true for the service's engine, which stores what it builds and
    /// takes an untrusted baseline again, and false for one that only reads.
    fn for_store(store: &BaselineStore, journal: JournalFinding, writes: bool) -> Self {
        let retakes = writes;
        let mut plan = Self { journal, build_missing: true, retakes, ..Self::memory(NO_FOLDER) };
        match store.location() {
            Ok(Some((dir, trust))) => {
                match baseline_store::load_file(&dir, &trust) {
                    Ok(stored) => plan.book = Book::from_stored(&stored),
                    Err(error) => plan.store_failures.push(error),
                }
                plan.store = Some((dir, trust));
                plan.writes = writes;
                if !writes {
                    plan.memory_reason = READ_ONLY;
                }
            }
            Ok(None) => {}
            Err(error) => {
                plan.memory_reason = UNRESOLVED;
                plan.store_failures.push(error);
            }
        }
        plan
    }
}

/// Stores what `book` holds and the baseline file of `dir` lacks (complete
/// baselines, a baseline taken in place of an untrusted one, and which run
/// of Windows first saw a key clean), and records in `book` what the file
/// then holds. Returns the file when it was written, `None` when there was
/// nothing to store. On failure nothing was written and `book` is
/// unchanged.
pub(super) fn store_unstored(
    book: &mut Book,
    dir: &Path,
    trust: &Trust,
) -> Result<Option<PathBuf>, StoreError> {
    if !book.has_unstored() {
        return Ok(None);
    }
    let persisted = baseline_store::sync(dir, trust, |file| book.merge_into(file))?;
    book.mark_stored(&persisted.stored);
    Ok(persisted.written_to)
}

/// The source an engine reads the run of Windows from unless it is given
/// another: the creation time of the Windows System process.
fn platform_boot_session() -> BootSessionSource {
    Arc::new(gt_platform::process::boot_session_marker)
}

/// Puts an engine together and starts its sampler. Builds the baselines the
/// plan asks for, looks at the untrusted ones where it allows, and stores
/// what is complete.
fn assemble(
    discovery: Discovery,
    system: Arc<dyn SystemSource>,
    config: SamplerConfig,
    plan: Plan,
    boot_session: BootSessionSource,
) -> std::io::Result<Engine> {
    let Plan {
        store,
        writes,
        memory_reason,
        book,
        journal,
        build_missing,
        retakes,
        store_failures,
    } = plan;
    let mut store_failures = store_failures;
    let gpus: Vec<EngineGpu> = discovery.gpus.into_iter().map(EngineGpu::adopt).collect();
    let degraded = health::degraded_reason(&gpus, &discovery.errors);
    let mut errors = discovery.errors.clone();
    let images = Images::default();
    let mut live = Live {
        identities: gpus.iter().map(|g| g.identity.clone()).collect(),
        book,
        build_errors: vec![Vec::new(); gpus.len()],
        look_notes: vec![None; gpus.len()],
        checked: None,
        rebuilt: None,
        look_now: false,
        refresh_failures: Vec::new(),
    };
    if build_missing {
        // A baseline that is already stored for this hardware, VBIOS and
        // driver is the record; none is built next to it. An untrusted one
        // is looked at, and taken again when the machine is shown to be
        // back at factory.
        let lookout = Lookout {
            gpus: &gpus,
            journal_note: journal.hint.as_ref(),
            store: store.as_ref(),
            images: &images,
            boot_session: &boot_session,
            retakes,
            // Discovery has just asked every GPU: so may the pass at start.
            may_ask: &|_| true,
        };
        lookout.pass(&mut live, Pass::Start);
        for (gpu, built) in gpus.iter().zip(&live.build_errors) {
            let id = &gpu.identity.id;
            let named = |error: &ItemError| {
                ItemError::new(format!("{id}/{}", error.item), error.error.clone())
            };
            errors.extend(built.iter().map(named));
        }
    }
    // A folder that could not be read a moment ago is not written now: the
    // same failure would only be met a second time. The store is tried
    // again later, with the folder judged afresh.
    if writes && store_failures.is_empty() {
        if let Some((dir, trust)) = &store {
            if let Err(error) = store_unstored(&mut live.book, dir, trust) {
                store_failures.push(error);
            }
        }
    }
    let sources = gpus
        .iter()
        .map(|gpu| {
            let backend: Arc<dyn GpuBackend> = gpu.backend.clone();
            GpuSource { id: gpu.identity.id.clone(), backend }
        })
        .collect();
    // What a previous run left in the journal is read now, through the
    // trust gate, and nothing is created: the engine knows what is applied
    // from its first moment. Sorting it out is the service's call
    // (`Engine::recover_tuning_at_start`). An engine that takes the place of
    // one still running shares that engine's tuning state.
    let tuning = Tuning::for_store(store.as_ref());
    // The gate knows the GPUs and what of this app's keeps one awake from
    // the first pass; what Windows says of them it learns only once the
    // service gives it the seam (`Engine::use_windows_facts`).
    let idle = Arc::new(Gate::default());
    idle.set_gpus(gpus.iter().map(|gpu| gpu.identity.clone()).collect());
    idle.use_watch(Arc::new(EngineWatch::new(Arc::clone(&tuning), store.clone())));
    let sampler = Sampler::start_with_gate(sources, system.clone(), config, Arc::clone(&idle))?;
    // The cores' speeds are read only while the adapter power budget is on.
    let budget_of = Arc::downgrade(&tuning);
    sampler.want_speeds_when(Arc::new(move || {
        budget_of.upgrade().is_some_and(|tuning| tuning.budget.enabled())
    }));
    let closing = Closing::new(
        sampler.closed_flag(),
        tuning.fan_loops.restarts(),
        gpus.iter().map(|gpu| {
            (gpu.identity.id.clone(), gpu.backend_name.clone(), Arc::clone(&gpu.backend))
        }),
    );
    Ok(Engine {
        system: discovery.system,
        gpus,
        live: Mutex::new(live),
        store,
        writes,
        memory_reason,
        retakes,
        images,
        journal,
        discovery_errors: discovery.errors,
        errors,
        store_failures,
        degraded,
        system_source: system,
        settings: Mutex::new(MachineSettings::default()),
        settings_home: SettingsHome::Memory,
        settings_failures: Vec::new(),
        events: sampler.subscribers(),
        tuning,
        boot_session,
        class_key: None,
        closing: Arc::new(closing),
        power_plan: None,
        safe_mode: false,
        replaces: None,
        calibration_load: None,
        calibration_clock: Arc::new(super::unix_now_ms),
        idle,
        sampler,
    })
}

impl Engine {
    /// Discovers the GPUs, records a baseline for each one that has none
    /// and starts sampling. What the service calls.
    ///
    /// `store` says where baselines and the machine settings live; the
    /// service passes [`BaselineStore::Machine`]. Every read and write there
    /// goes through the trust gate. When the folder cannot be located,
    /// created or trusted, the engine still starts: baselines are held in
    /// memory, settings are empty, and the reasons are in
    /// [`Engine::store_failures`], [`Engine::settings_failures`] and
    /// [`Engine::discovery_lines`]. The old app's journal is looked up
    /// once; it is a note on the baselines built from then on.
    ///
    /// A baseline that is stored as untrusted is looked at: when everything
    /// can be read and no modification is found, a new baseline is taken in
    /// its place once an earlier run of Windows has found none either, or
    /// the firmware image held for the GPU proves that the driver reports
    /// factory values. The untrusted one is kept behind it. A trusted
    /// baseline is never replaced. Fails only when the sampler thread cannot
    /// be started.
    pub fn start(config: SamplerConfig, store: BaselineStore) -> std::io::Result<Self> {
        let discovery = discovery::discover();
        let journal = baseline_store::find_legacy_journal();
        Self::start_with(discovery, store, journal, config, Arc::new(PlatformSystemSource))
    }

    /// As [`Engine::start`], with the discovery, the journal finding and
    /// the system source given by the caller instead of read from the
    /// machine. For tests of everything that follows discovery.
    pub fn start_with(
        discovery: Discovery,
        store: BaselineStore,
        journal: JournalFinding,
        config: SamplerConfig,
        system: Arc<dyn SystemSource>,
    ) -> std::io::Result<Self> {
        let session = platform_boot_session();
        Self::start_in_boot_session(discovery, store, journal, config, system, session)
    }

    /// As [`Engine::start_with`], and the engine asks `boot_session` which
    /// run of Windows this is from its first moment: the look at untrusted
    /// baselines that is made at start already goes by it. For tests of
    /// what depends on the run of Windows; the service never calls it.
    /// [`Engine::set_boot_session_source`] changes the source of an engine
    /// that is already there.
    pub fn start_in_boot_session(
        discovery: Discovery,
        store: BaselineStore,
        journal: JournalFinding,
        config: SamplerConfig,
        system: Arc<dyn SystemSource>,
        boot_session: BootSessionSource,
    ) -> std::io::Result<Self> {
        let plan = Plan::for_store(&store, journal, true);
        let settings_dir = plan.store.clone();
        let unresolved = match (&settings_dir, plan.store_failures.first()) {
            (None, Some(error)) => Some(error.to_string()),
            _ => None,
        };
        let mut engine = assemble(discovery, system, config, plan, boot_session)?;
        match (settings_dir, unresolved) {
            (Some((dir, trust)), _) => engine.use_settings_dir(dir, trust),
            (None, Some(reason)) => engine.settings_nowhere(reason, true),
            // Nothing to store in by the caller's choice: settings stay in
            // memory, as the baselines do.
            (None, None) => {}
        }
        Ok(engine)
    }

    /// Discovers the GPUs and starts sampling without creating, moving or
    /// writing anything: the command line's direct mode. The baselines the
    /// service stored are used when they can be read through the trust gate
    /// (see [`baseline_store::load_file`]); a GPU that has none gets one
    /// built in memory. An untrusted baseline is handed out as it is stored:
    /// taking one again is the service's to do. The machine settings are read the same way and
    /// cannot be changed. What could not be read is in
    /// [`Engine::store_failures`] and [`Engine::settings_failures`]: without
    /// administrator rights the files in the data folder cannot be opened,
    /// which is expected and not a sign of an untrusted folder.
    pub fn start_read_only(config: SamplerConfig) -> std::io::Result<Self> {
        let discovery = discovery::discover();
        let journal = baseline_store::find_legacy_journal();
        let system = Arc::new(PlatformSystemSource);
        let mut engine =
            Self::read_only_with(discovery, BaselineStore::Machine, journal, config, system)?;
        // The machine's power plan, for reading the cap: this engine stores
        // nothing, so it sets no cap, and the plan it is given refuses every
        // write besides.
        engine.use_power_plan(Arc::new(crate::cpu_cap::PlatformPowerPlan::reading_only()));
        Ok(engine)
    }

    /// As [`Engine::start_read_only`], with the discovery, the folder, the
    /// journal finding and the system source given by the caller.
    pub fn read_only_with(
        discovery: Discovery,
        store: BaselineStore,
        journal: JournalFinding,
        config: SamplerConfig,
        system: Arc<dyn SystemSource>,
    ) -> std::io::Result<Self> {
        let plan = Plan::for_store(&store, journal, false);
        let settings_dir = plan.store.clone();
        let mut engine = assemble(discovery, system, config, plan, platform_boot_session())?;
        if let Some((dir, trust)) = settings_dir {
            engine.read_settings_from(&dir, &trust);
        }
        engine.settings_nowhere(READ_ONLY.to_string(), false);
        Ok(engine)
    }

    /// Builds an engine from an existing discovery and set of baselines,
    /// reading the system sample from Windows. The baselines are taken as
    /// they are and kept in memory; none is built and nothing is stored.
    /// Settings start empty and stay in memory until
    /// [`Engine::use_settings_dir`] is called.
    pub fn from_parts(
        discovery: Discovery,
        baselines: Vec<Baseline>,
        config: SamplerConfig,
    ) -> std::io::Result<Self> {
        Self::from_parts_with_system(discovery, baselines, config, Arc::new(PlatformSystemSource))
    }

    /// As [`Engine::from_parts`], with the system sample read from `system`.
    pub fn from_parts_with_system(
        discovery: Discovery,
        baselines: Vec<Baseline>,
        config: SamplerConfig,
        system: Arc<dyn SystemSource>,
    ) -> std::io::Result<Self> {
        let plan = Plan { book: Book::from_memory(baselines), ..Plan::memory(NO_FOLDER) };
        assemble(discovery, system, config, plan, platform_boot_session())
    }
}
