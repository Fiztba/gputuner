//! Fakes for the idle GPU: a count of what a [`super::Fake`] backend was
//! asked, and what "Windows" says of each GPU. Nothing here touches
//! hardware or asks Windows anything.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use gt_core::{GpuId, GpuIdentity};

use crate::idle::{WindowsGpuFacts, WindowsSays};

/// How often a [`super::Fake`] was asked for a sample and for its identity
/// again. Shared with the test.
#[derive(Debug, Clone, Default)]
pub struct FakeAsked {
    samples: Arc<AtomicUsize>,
    identities: Arc<AtomicUsize>,
}

impl FakeAsked {
    /// How many samples were asked for so far.
    pub fn samples(&self) -> usize {
        self.samples.load(Ordering::SeqCst)
    }

    /// How many times the identity was read again so far.
    pub fn identities(&self) -> usize {
        self.identities.load(Ordering::SeqCst)
    }

    pub(super) fn sample(&self) {
        self.samples.fetch_add(1, Ordering::SeqCst);
    }

    pub(super) fn identity(&self) {
        self.identities.fetch_add(1, Ordering::SeqCst);
    }
}

/// What "Windows" says of each GPU, by its id, as the test sets it; a GPU
/// it has not been told about cannot be told. Counts how often it is read.
#[derive(Debug, Default)]
pub struct FakeWindows {
    says: Mutex<HashMap<GpuId, WindowsSays>>,
    reads: AtomicUsize,
}

impl FakeWindows {
    /// A fake to share between the test and the engine.
    pub fn shared() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// What it says of `gpu` from now on.
    pub fn set(&self, gpu: &str, says: WindowsSays) {
        self.says.lock().unwrap_or_else(PoisonError::into_inner).insert(GpuId::new(gpu), says);
    }

    /// How many times it was read so far: once per sampling pass.
    pub fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

impl WindowsGpuFacts for FakeWindows {
    fn read(&self, gpus: &[GpuIdentity]) -> Vec<WindowsSays> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let says = self.says.lock().unwrap_or_else(PoisonError::into_inner);
        gpus.iter().map(|gpu| says.get(&gpu.id).copied().unwrap_or_default()).collect()
    }
}

/// What Windows says of a hybrid laptop's discrete GPU: on, no display,
/// and its engines in use or not.
pub fn discrete(in_use: bool) -> WindowsSays {
    WindowsSays { device_on: Some(true), in_use: Some(in_use), has_display: Some(false) }
}

/// What Windows says of a GPU it has switched off.
pub fn switched_off() -> WindowsSays {
    WindowsSays { device_on: Some(false), in_use: Some(false), has_display: Some(false) }
}
