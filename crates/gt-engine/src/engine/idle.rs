//! The engine's calls for the idle GPU ("The idle GPU" in the contract):
//! the seam the service gives it, the newest state of each GPU, and the
//! log's lines about each change. See [`crate::idle`].

use std::sync::Arc;

use gt_core::{GpuId, GpuState};

use super::Engine;
use crate::idle::WindowsGpuFacts;

impl Engine {
    /// Gives the engine what Windows says of its GPUs without asking the
    /// devices (their power state, their engines' use, whether a display is
    /// attached). From the next sampling pass on, a GPU that Windows has
    /// switched off, or that has been unused for ten seconds with no
    /// display and nothing of this app's on it, is not asked anything by
    /// the engine's own periodic work: not sampled, not looked at for its
    /// identity or baseline, not decided on. A client's own request is
    /// answered as before. Until this is called, every GPU stays awake: the
    /// command line's direct mode never calls it.
    pub fn use_windows_facts(&mut self, facts: Arc<dyn WindowsGpuFacts>) {
        self.idle.use_facts(facts);
    }

    /// How the newest sampling pass treated `gpu`: `awake` for a GPU no
    /// pass has judged, and for every GPU of an engine with no seam. From
    /// memory.
    pub fn gpu_state(&self, gpu: &GpuId) -> GpuState {
        self.idle.state_of(gpu)
    }

    /// The GPUs that the newest sampling pass left alone (resting or
    /// powered down), which nothing of the engine's own asks until they are
    /// awake again. From memory.
    pub fn gpus_left_alone(&self) -> Vec<GpuId> {
        self.idle.left_alone()
    }

    /// Whether a GPU that was left alone came to be awake again since the
    /// last call. What is applied to it was not looked at meanwhile, so the
    /// watch looks at once and does not wait for its next turn. From memory.
    pub fn take_woke(&self) -> bool {
        self.idle.take_woke()
    }

    /// The lines for the service log about every change of a GPU's state
    /// since the last call, oldest first: one per change, with what Windows
    /// said and, where something of this app's keeps the GPU awake, what it
    /// is. A GPU whose state keeps changing gets at most one line in ten
    /// seconds of sampling, and the next says how many changes it held
    /// back. From memory.
    pub fn take_idle_lines(&self) -> Vec<String> {
        self.idle.take_lines()
    }
}
