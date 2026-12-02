//! What Windows says of the engine's GPUs without asking the devices, for
//! the idle GPU ("The idle GPU" in `docs/ARCHITECTURE.md`): the seam
//! [`gt_engine::WindowsGpuFacts`] that the service gives every engine it
//! starts ([`PlatformFacts`]), and the log's lines about each GPU's state.
//!
//! Which adapter a GPU is: the display adapter by the same matching as the
//! adapter's restart ([`crate::adapters::adapter_of`]), and the DXGI
//! adapter (for its LUID, by which Windows' counters name it, and its
//! outputs) by that adapter's PCI ids, which exactly one DXGI adapter must
//! have. A GPU that cannot be matched to exactly one of each is told
//! nothing of: every fact of it is unknown, and it stays awake.
//!
//! In every pass of the sampler: the device's power state for each matched
//! GPU (the configuration manager's record) and one collection of the
//! engine counters for all of them. The matching itself, with whether a
//! display is attached, is read when the seam is first asked, again when
//! the engine's GPUs are not the ones matched, and otherwise at most once
//! every [`MATCH_EVERY`]: enumerating outputs is not done once a second.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use gt_core::idle::IN_USE_PERCENT;
use gt_core::{GpuId, GpuIdentity, PciIds};
use gt_engine::idle::platform::{AdapterInfo, Luid};
use gt_engine::{Engine, PlatformReads, WindowsGpuFacts, WindowsReads, WindowsSays};
use gt_platform::devices::DisplayAdapter;

use crate::adapters::adapter_of;
use crate::log;

/// How often, at most, the GPUs are matched to their adapters again and
/// their displays counted: once a minute.
pub const MATCH_EVERY: Duration = Duration::from_secs(60);

/// What is known of one matched GPU between two matchings.
#[derive(Debug, Clone, PartialEq)]
struct Matched {
    instance_id: String,
    luid: Luid,
    has_display: Option<bool>,
}

/// The newest matching.
#[derive(Default)]
struct Matching {
    /// The GPUs it was made for, in order.
    for_gpus: Vec<GpuId>,
    /// One entry per GPU of `for_gpus`; `None` for a GPU not matched.
    gpus: Vec<Option<Matched>>,
    at: Option<Instant>,
}

/// The seam of the installed service: what Windows says of each GPU, from
/// [`WindowsReads`] (the real [`PlatformReads`], or a test's).
pub struct PlatformFacts<R: WindowsReads = PlatformReads> {
    reads: R,
    match_every: Duration,
    matching: Mutex<Matching>,
}

impl PlatformFacts {
    /// The seam over Windows itself.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::with_reads(PlatformReads::default(), MATCH_EVERY))
    }
}

/// Whether the DXGI adapter `info` has the PCI ids of a display adapter
/// whose ids are `ids`: vendor and device always, and the subsystem and
/// the revision where the display adapter names them. Pure.
fn same_ids(ids: &PciIds, info: &AdapterInfo) -> bool {
    ids.vendor_id == info.vendor_id
        && ids.device_id == info.device_id
        && ids.subsystem_vendor_id.is_none_or(|id| id == info.subsystem_vendor_id)
        && ids.subsystem_device_id.is_none_or(|id| id == info.subsystem_device_id)
        && ids.revision_id.is_none_or(|id| id == info.revision)
}

/// Whether a display is attached to `adapter`, which DXGI enumerated as
/// `outputs` outputs, given every count DXGI gave and the monitors'
/// adapters (asked for only when DXGI cannot tell). A device that is off
/// drives no display.
///
/// DXGI tells only where it found an output on some adapter. Where it
/// counted and found none on any, or could not count on this one, the
/// monitors in the device tree decide: that is what the service sees,
/// which runs in session 0, where DXGI lists the adapters and no output
/// (until 2026-11-27 a count of none everywhere was taken to tell nothing,
/// which would have kept every GPU awake in the installed service: found
/// by the third review, never seen on a machine). A device tree with no
/// monitor at all, or one that cannot be read, tells nothing: a machine
/// without a screen. Pure.
pub fn has_display(
    device_on: Option<bool>,
    outputs: Option<u32>,
    all_outputs: &[Option<u32>],
    instance_id: &str,
    monitors: &dyn Fn() -> Option<Vec<String>>,
) -> Option<bool> {
    if device_on == Some(false) {
        return Some(false);
    }
    let total: u32 = all_outputs.iter().flatten().sum();
    if let Some(count) = outputs.filter(|_| total > 0) {
        return Some(count > 0);
    }
    let parents = monitors()?;
    if parents.is_empty() {
        return None;
    }
    Some(parents.iter().any(|parent| parent.eq_ignore_ascii_case(instance_id)))
}

/// Whether engines at `percent` count as in use. Pure.
pub fn in_use(percent: Option<f64>) -> Option<bool> {
    percent.map(|percent| percent >= IN_USE_PERCENT)
}

impl<R: WindowsReads> PlatformFacts<R> {
    /// The seam over `reads`, matching again at most every `match_every`.
    pub fn with_reads(reads: R, match_every: Duration) -> Self {
        Self { reads, match_every, matching: Mutex::new(Matching::default()) }
    }

    fn matching(&self) -> MutexGuard<'_, Matching> {
        self.matching.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Matches `gpus` to their adapters and counts their displays.
    fn rematch(&self, gpus: &[GpuIdentity]) -> Matching {
        let present = self.reads.display_adapters().unwrap_or_default();
        let found: Vec<Option<&DisplayAdapter>> =
            gpus.iter().map(|gpu| adapter_of(gpu, &present)).collect();
        let on_of = |one: &Option<&DisplayAdapter>| {
            one.and_then(|adapter| self.reads.device_on(&adapter.instance_id))
        };
        let on: Vec<Option<bool>> = found.iter().map(on_of).collect();
        // Outputs are not counted on an adapter that Windows has switched
        // off: it drives no display, and it is not to be disturbed.
        let off: Vec<&PciIds> = found
            .iter()
            .zip(&on)
            .filter(|(_, on)| **on == Some(false))
            .filter_map(|(found, _)| found.and_then(|a| a.pci.as_ref()))
            .collect();
        let count = |info: &AdapterInfo| !off.iter().any(|ids| same_ids(ids, info));
        let dxgi = self.reads.dxgi_adapters(&count).unwrap_or_default();
        let all_outputs: Vec<Option<u32>> = dxgi.iter().map(|(_, outputs)| *outputs).collect();
        // Read once, and only when DXGI cannot tell for some GPU.
        let read_once = std::cell::OnceCell::new();
        let monitors = || read_once.get_or_init(|| self.reads.monitor_parents().ok()).clone();
        let matched = found
            .iter()
            .zip(&on)
            .map(|(found, on)| {
                let adapter = (*found)?;
                let ids = adapter.pci.as_ref()?;
                let candidates: Vec<&(AdapterInfo, Option<u32>)> =
                    dxgi.iter().filter(|(info, _)| same_ids(ids, info)).collect();
                let [(info, outputs)] = candidates.as_slice() else { return None };
                let display =
                    has_display(*on, *outputs, &all_outputs, &adapter.instance_id, &monitors);
                Some(Matched {
                    instance_id: adapter.instance_id.clone(),
                    luid: info.luid,
                    has_display: display,
                })
            })
            .collect();
        Matching {
            for_gpus: gpus.iter().map(|gpu| gpu.id.clone()).collect(),
            gpus: matched,
            at: Some(Instant::now()),
        }
    }
}

impl<R: WindowsReads> WindowsGpuFacts for PlatformFacts<R> {
    fn read(&self, gpus: &[GpuIdentity]) -> Vec<WindowsSays> {
        let mut matching = self.matching();
        let same = matching.for_gpus.iter().eq(gpus.iter().map(|gpu| &gpu.id));
        if !same || matching.at.is_none_or(|at| at.elapsed() >= self.match_every) {
            *matching = self.rematch(gpus);
        }
        let luids: Vec<Luid> = matching.gpus.iter().flatten().map(|m| m.luid).collect();
        // The counters are read only where their answer can matter: a GPU
        // with a display, or of which that is not known, is awake whatever
        // its engines do. Any local user adds instances to those counters
        // by starting processes, so they are not read for nothing.
        let could_rest = matching.gpus.iter().flatten().any(|m| m.has_display == Some(false));
        let percents = if could_rest { self.reads.engine_use(&luids) } else { None };
        let mut next = 0;
        matching
            .gpus
            .iter()
            .map(|matched| {
                let Some(matched) = matched else { return WindowsSays::default() };
                let percent = percents.as_ref().and_then(|all| all.get(next).copied().flatten());
                next += 1;
                WindowsSays {
                    device_on: self.reads.device_on(&matched.instance_id),
                    in_use: in_use(percent),
                    has_display: matched.has_display,
                }
            })
            .collect()
    }
}

/// Logs every line the engine has about a change of a GPU's state since
/// the last call. From memory.
pub fn log_idle_lines(engine: &Engine) {
    for line in engine.take_idle_lines() {
        log::line(&line);
    }
}

/// The log's line when a repeat of discovery that is due waits, because
/// discovery would ask the vendor's libraries about GPUs that are left
/// alone; `None` when none is. Pure.
pub fn repeat_waits_line(left_alone: &[GpuId]) -> Option<String> {
    if left_alone.is_empty() {
        return None;
    }
    let names: Vec<String> = left_alone.iter().map(ToString::to_string).collect();
    Some(format!(
        "discovery: the repeat that is due waits while GPU {} {} left alone so that Windows can \
         switch {} off, because discovery asks every GPU's vendor libraries; it is made once \
         every GPU is awake",
        names.join(", "),
        if names.len() == 1 { "is" } else { "are" },
        if names.len() == 1 { "it" } else { "them" },
    ))
}

#[cfg(test)]
mod tests;
