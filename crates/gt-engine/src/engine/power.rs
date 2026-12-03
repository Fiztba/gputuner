//! The engine's power reading: what decides a GPU's power limit.
//!
//! Thin, and read-only: it asks the GPU's backend now. Nothing is cached,
//! so a client always sees what the driver and the platform controller hold
//! at the moment it asks.

use gt_core::{GpuBackend, GpuId, Partial, PowerReading};

use super::close::restarting_read;
use super::Engine;

impl Engine {
    /// What decides the power limit of a GPU, from a fresh read of the
    /// hardware: the driver's power policies with their roles, the platform
    /// controller's values on a machine that has one, the limit in force
    /// with its source, and the limit the driver reports as enforced.
    /// Read-only.
    ///
    /// A piece that could not be read stays empty and is explained in the
    /// errors. `None` for a GPU the engine does not know. On an engine that
    /// has been asked to close its hardware ([`Engine::close_hardware`]) no
    /// backend is asked: the reading is empty, and its one error says that
    /// the graphics adapter is restarting.
    pub fn power(&self, gpu: &GpuId) -> Option<Partial<PowerReading>> {
        let found = self.gpus.iter().find(|candidate| &candidate.identity.id == gpu)?;
        if self.is_closed() {
            return Some(Partial::failed("power", restarting_read()));
        }
        Some(found.backend.read_power(gpu))
    }
}
