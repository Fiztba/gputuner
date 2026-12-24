//! What a hardware discovery came to, and whether the result of a repeated
//! discovery should replace the engine in use.

use gt_engine::Engine;

/// The item name under which the engine's report notes that a GPU runs on
/// the generic backend because its vendor backend did not start.
const VENDOR_BACKEND_ITEM: &str = "vendor_backend";

/// What a discovery came to, as far as comparing two of them needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quality {
    /// The engine says discovery should be repeated.
    pub degraded: bool,
    /// How many GPUs were found.
    pub gpus: usize,
    /// How many of them run on the generic backend because their vendor
    /// backend did not start.
    pub fallbacks: usize,
    /// How many of the others lack one of their vendor's libraries.
    pub lacking: usize,
    /// The engine has closed its hardware, because a display adapter was
    /// stopped ([`Engine::close_hardware`]): worse than any engine that is
    /// not closed.
    pub closed: bool,
}

impl Quality {
    /// The GPUs that did not have to fall back.
    fn on_vendor(&self) -> usize {
        self.gpus.saturating_sub(self.fallbacks)
    }

    /// The GPUs that lack nothing of what their backend needs.
    fn whole(&self) -> usize {
        self.on_vendor().saturating_sub(self.lacking)
    }

    pub(super) fn summary(&self) -> String {
        let gpus = match self.gpus {
            1 => "1 GPU".to_string(),
            count => format!("{count} GPUs"),
        };
        let fallbacks = match self.fallbacks {
            0 => String::new(),
            count => format!(", {count} on the generic backend as a fallback"),
        };
        let state = if self.degraded { "degraded" } else { "complete" };
        let closed = if self.closed { ", closed while a display adapter restarts" } else { "" };
        format!("{gpus}{fallbacks}, {state}{closed}")
    }
}

/// Whether the result `new` of a repeated discovery should replace the
/// engine in use, whose discovery came to `current`. Pure.
///
/// An engine that is not closed replaces a closed one, whatever either
/// found, and a closed one replaces nothing: the engine of the discovery
/// after a display adapter came back always replaces the one that was
/// closed for it. Otherwise a result that is not degraded replaces a
/// degraded one, whatever it found: a GPU may have been taken out. In every
/// other case the new one wins only when it is better in one respect and
/// worse in none: how many GPUs it found, how many of them without a
/// fallback, and how many of those with all their vendor's libraries. So a
/// GPU whose driver came up after a discovery that was whole without it is
/// taken in ("A graphics driver that comes up after the service"). Equal
/// results never replace, so clients are not disconnected for nothing.
pub fn is_better(current: &Quality, new: &Quality) -> bool {
    if current.closed || new.closed {
        return current.closed && !new.closed;
    }
    if current.degraded && !new.degraded {
        return true;
    }
    let respects = |quality: &Quality| [quality.gpus, quality.on_vendor(), quality.whole()];
    let (before, after) = (respects(current), respects(new));
    let pairs = || before.iter().zip(&after);
    pairs().all(|(before, after)| after >= before) && pairs().any(|(before, after)| after > before)
}

/// Reads what `engine`'s discovery came to. It asks the backends (through
/// the engine's overview), so it can take as long as a vendor call: it runs
/// on the discovery thread, inside the discovery limit.
pub fn quality_of(engine: &Engine) -> Quality {
    let report = engine.overview(env!("CARGO_PKG_VERSION"));
    let fell_back =
        |gpu: &gt_core::GpuReport| gpu.errors.iter().any(|e| e.item == VENDOR_BACKEND_ITEM);
    Quality {
        degraded: engine.degraded().is_some(),
        gpus: engine.system().gpus.len(),
        fallbacks: report.gpus.iter().filter(|gpu| fell_back(gpu)).count(),
        lacking: engine.gpus_lacking_a_library(),
        closed: engine.is_closed(),
    }
}
