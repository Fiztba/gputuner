//! Ties backends together: discovery, sampling, baseline, reports, tuning
//! (the controls of a GPU, and applying values to them crash-safe),
//! profiles (named sets of values, on trial and kept, and the one applied
//! when the service starts) and the power-ceiling override (keeping a
//! firmware image, the override's state, the plan of a request, which reads
//! only, writing and removing the override, which writes the GPU's driver
//! key, the override journal first, and what the service decides in the
//! runs of Windows after the write: the decisions at start, the check after
//! the driver loaded, the record of proofs, keeping an override on trial,
//! and the hold of the power limit at the factory maximum while a ceiling
//! is in force), and the cap on the processor's frequency (the mains value
//! of the active power plan's "Maximum processor frequency", set by hand,
//! which writes the power plan, its own journal first), and the adapter
//! power budget's numbers and their calibration (which keeps every core
//! busy for a while and sets the cap at its floor through the cap's own
//! control), the tests of a tune, and the auto-tuner's search, which puts
//! one value after the other in force and has each tested.
//!
//! The service and the CLI (`--direct`) both run this engine.

pub use awake::AwakeMoment;
pub use gt_core as core;

mod awake;
pub mod baseline_store;
pub mod budget;
pub mod ceiling;
pub mod cpu_cap;
pub mod discovery;
pub mod engine;
pub mod events;
pub mod idle;
pub mod profiles;
pub mod sampler;
pub mod search;
pub mod settings_store;
pub mod trends;
mod trusted;
pub mod tuning;
pub mod validation;

pub use baseline_store::{BaselineStore, JournalFinding, StoreError};
pub use ceiling::{
    remove_overrides_in_safe_mode, remove_overrides_offline, remove_overrides_offline_with,
    CeilingError, CeilingFault, OfflineMode, OfflineRegistry, OfflineReport, OfflineValue,
    OverrideError, PlanError, PlatformRegistry,
};
pub use engine::{
    power_source_from, BootSessionSource, CloseReport, Engine, EngineCloser, FirmwareRead,
    ForeignRemoval, NotBack, OverrideTick, ReloadBegun, ADAPTER_RESTARTING,
    SetAdapterRatingError, SystemHistory, NO_CLASS_KEY, OVERRIDE_CHECK_AFTER, PROOF_NOT_KEPT,
};
pub use budget::{
    BudgetChange, BudgetError, BusyMeter, CalibrationLoad, ThreadLoad, BUDGET_FILE, HOLD_ACCOUNT,
};
pub use cpu_cap::{CpuCapChange, CpuCapError, PlatformPowerPlan, PowerPlan};
pub use events::EngineEvent;
pub use idle::platform::{PlatformReads, WindowsReads};
pub use idle::{WindowsGpuFacts, WindowsSays};
pub use profiles::{ProfileError, ProfilesUnreadable, Settle};
pub use sampler::{
    CpuMeter, PassPanics, PlatformSystemSource, SampleEvent, Sampler, SamplerConfig,
    SystemSource, VoltageMeter, NO_BUSY_METER, NO_CPU_METER, NO_VOLTAGE_METER,
};
pub use trends::Trends;
pub use tuning::{ApplyLevel, FanStep, TuningError, TuningStoreError};
pub use search::{SearchChange, SearchError};
pub use validation::{LoadNext, LoadSaid, TestBegun, TestChange, TestError};
#[cfg(any(test, feature = "testing"))]
pub use validation::Moment;

/// Fake backends for tests: this crate's own, and (with the `testing`
/// feature) those of the crates that run this engine. They touch no
/// hardware.
#[cfg(any(test, feature = "testing"))]
pub mod testing;
