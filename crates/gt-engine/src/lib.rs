//! Ties backends together: discovery, sampling, baseline and reports.
//!
//! The service and the CLI (`--direct`) both run this engine.

pub use gt_core as core;

pub mod baseline_store;
pub mod discovery;
pub mod engine;
pub mod sampler;

pub use engine::Engine;
pub use sampler::{SampleEvent, Sampler, SamplerConfig};

#[cfg(test)]
pub(crate) mod testing;
