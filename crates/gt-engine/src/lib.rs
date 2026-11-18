//! Ties backends together: discovery, sampling, baseline, reports, tuning
//! (the controls of a GPU, and applying values to them crash-safe),
//! profiles (named sets of values, on trial and kept, and the one applied
//! when the service starts) and the power-ceiling override as far as it is
//! read (keeping a firmware image, the override's state, and the plan of a
//! request, which reads only).
//!
//! The service and the CLI (`--direct`) both run this engine.

pub use gt_core as core;

mod awake;
pub mod baseline_store;
pub mod ceiling;
pub mod discovery;
pub mod engine;
pub mod events;
pub mod profiles;
pub mod sampler;
pub mod settings_store;
mod trusted;
pub mod tuning;

pub use baseline_store::{BaselineStore, JournalFinding, StoreError};
pub use ceiling::{CeilingError, CeilingFault, PlanError};
pub use engine::{
    power_source_from, BootSessionSource, Engine, SetAdapterRatingError, SystemHistory,
};
pub use events::EngineEvent;
pub use profiles::{ProfileError, ProfilesUnreadable, Settle};
pub use sampler::{
    PassPanics, PlatformSystemSource, SampleEvent, Sampler, SamplerConfig, SystemSource,
};
pub use tuning::{TuningError, TuningStoreError};

/// Fake backends for tests: this crate's own, and (with the `testing`
/// feature) those of the crates that run this engine. They touch no
/// hardware.
#[cfg(any(test, feature = "testing"))]
pub mod testing;
