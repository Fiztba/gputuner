//! Ties backends together: discovery, sampling, baseline and reports.
//!
//! The service and the CLI (`--direct`) both run this engine.

pub use gt_core as core;

mod awake;
pub mod baseline_store;
pub mod discovery;
pub mod engine;
pub mod sampler;
pub mod settings_store;
mod trusted;

pub use baseline_store::{BaselineStore, JournalFinding, StoreError};
pub use engine::{power_source_from, Engine, SetAdapterRatingError, SystemHistory};
pub use sampler::{
    PassPanics, PlatformSystemSource, SampleEvent, Sampler, SamplerConfig, SystemSource,
};

#[cfg(test)]
pub(crate) mod testing;
