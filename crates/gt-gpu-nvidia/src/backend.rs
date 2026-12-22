//! [`GpuBackend`] for NVIDIA GPUs, built on the NVML and NVAPI wrappers.
//!
//! Every call made here is a get or query call, with one exception:
//! [`GpuBackend::write_control`] sets the GPU temperature limit (see
//! [`crate::nvapi::tuning`]), the offsets of the V/F curve through the V/F
//! table's set call (see [`crate::nvapi::vf_write`] and the `vf`
//! submodule), the power limit through the
//! `total_board_power` policy's own limit and the three current limits each
//! through its own policy's limit (see [`crate::nvapi::power::write`]),
//! the platform power budget through the envelope of the platform power
//! controller's packet (see [`crate::nvapi::platform`]), the memory clock
//! offset through NVML's clock offsets' set call (see [`crate::nvml::write`]
//! and the `mem_clock` submodule), and the fans through NVML's two fan set
//! calls (the same module, and the `fans` submodule); the `controls`
//! submodule holds all six.
//! [`GpuBackend::write_platform_target`] sets the
//! platform controller's GPU target through the same packet (the `target`
//! submodule): only the engine calls it, for an apply of the power limit
//! above the factory maximum, its put-back and the hold, and no test or
//! example does. Nothing else is written to the driver or the hardware. The registry is written in one place only: the power-ceiling
//! override's values in this GPU's driver key, through
//! [`GpuBackend::write_override_values`] and
//! [`GpuBackend::delete_override_values`] (see [`ceiling`]). The power side ([`power`],
//! [`policies`]) only reads: the
//! driver's power policies, and the platform power controller's packet
//! through a client that is opened when the libraries are loaded and closed
//! when they are dropped. Of the power-ceiling override ([`ceiling`]) this
//! reads the values in the GPU's driver key and builds the map of a
//! firmware image the caller hands in; it encodes the values a plan would
//! write, and writes and deletes them only when the engine asks. It also
//! reads the driver's copy of the firmware image, through
//! [`GpuBackend::read_firmware_image`] alone, when the engine asks for it on
//! a user's request (see [`crate::nvapi::image`]); that call sets nothing.
//!
//! [`GpuBackend::close_within`] closes both libraries and the platform
//! controller's client for good, when the graphics adapter is about to
//! restart; every later call then answers without touching a library, in
//! words that say the adapter is restarting (see the `close` submodule).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use gt_core::backend::{BackendDescription, BackendHealth, GpuBackend, ItemError, Partial};
use gt_core::baseline::{ExternalModification, ModificationKind};
use gt_core::capability::{CapabilityId, CapabilitySet};
use gt_core::ceiling::{MapError, OverrideValue, PowerMap};
use gt_core::control::{ControlReading, TuningValues};
use gt_core::curve::VfCurve;
use gt_core::error::GpuError;
use gt_core::identity::{BusLocation, GpuId, GpuIdentity, GpuVendor};
use gt_core::limits::GpuLimits;
use gt_core::power_policy::PowerReading;
use gt_core::telemetry::TelemetrySample;
use gt_platform::adapter_registry::binary_values_with_prefix;
use gt_platform::devices::{enumerate_display_adapters, DisplayAdapter};

use crate::nvapi::platform::PlatformClient;
use crate::nvapi::{format_driver_version, Nvapi, NvapiError};
use crate::nvml::{Nvml, NvmlError};

mod capabilities;
pub mod ceiling;
mod close;
mod controls;
mod currents;
mod errors;
mod fans;
mod identity;
mod lever;
mod limiter;
mod mem_clock;
pub mod policies;
pub mod power;
mod readings;
mod target;
mod vf;

use ceiling::{image_lookup, image_read_error};
pub use ceiling::{
    override_deletions, override_values, override_writes, power_map, MapInputs,
    IMAGE_READ_NOT_HERE, NO_IMAGE_READ,
};
use close::{restarting, write_refused};
pub use close::{ADAPTER_RESTARTING, WRITE_REFUSED_RESTARTING};
pub use limiter::decode_limiter_mask;
pub use power::PlatformUnavailable;

/// PCI vendor id of NVIDIA.
const NVIDIA_VENDOR_ID: u16 = 0x10DE;
/// Reason given for the fans, and for fan control, when the driver reports
/// none: true of a laptop's GPU and of a card cooled by something else.
pub const NO_FANS_OF_ITS_OWN: &str = gt_core::fans::NO_FANS_OF_ITS_OWN;
/// Prefix of the registry values that mark a power-ceiling override.
pub const ROM_OVERRIDE_PREFIX: &str = "romOverride";

/// The two vendor libraries, each loaded once and shared by every backend,
/// and the platform controller's client that was opened through NVAPI.
///
/// They are closed together, for good, in one order (see the `close`
/// submodule): by [`GpuBackend::close_within`] when the graphics adapter is
/// about to restart, and when the last backend is dropped. Closed, each
/// field holds the "adapter restarting" error of its kind.
struct Libs {
    /// The platform controller's client, or why there is none. It is opened
    /// once, when the libraries are loaded, and only on a machine with
    /// exactly one NVIDIA GPU. Dropping it closes it, once. It keeps NVAPI
    /// loaded until it is closed, so it is always closed before NVAPI is
    /// unloaded.
    platform: Result<PlatformClient, PlatformUnavailable>,
    nvml: Result<Nvml, NvmlError>,
    nvapi: Result<Nvapi, NvapiError>,
}

/// Whether both vendor libraries are up. Each argument is the reason a
/// library failed to load or start, if it did. Pure.
fn library_health(nvml: Option<&NvmlError>, nvapi: Option<&NvapiError>) -> BackendHealth {
    let mut failed = Vec::new();
    if let Some(reason) = nvml {
        failed.push(format!("nvml.dll did not load or start ({reason})"));
    }
    if let Some(reason) = nvapi {
        failed.push(format!("nvapi64.dll did not load or start ({reason})"));
    }
    if failed.is_empty() {
        BackendHealth::Ready
    } else {
        BackendHealth::Degraded(format!("the NVIDIA backend is incomplete: {}", failed.join("; ")))
    }
}

/// What every backend of one discovery shares: the libraries behind their
/// lock, and how many closes are waiting for that lock now. Every ordinary
/// call ([`NvidiaBackend::lock`]) looks at that count first and steps back
/// while it is not zero, so that a waiting close, which only tries the lock
/// (it must give up at its limit), is not kept from it by callers that ask
/// again and again (see the `close` submodule).
///
/// `owed` is set by the first close that is asked for and never cleared:
/// the adapter is stopping whether or not that close had the lock in time.
/// From then on whoever has the lock first closes the libraries, be it the
/// close itself or an ordinary call, so that no call asked for after a
/// close reaches a library.
struct Shared {
    libs: Mutex<Libs>,
    closing: AtomicUsize,
    owed: AtomicBool,
}

impl Shared {
    fn new(libs: Libs) -> Self {
        Self {
            libs: Mutex::new(libs),
            closing: AtomicUsize::new(0),
            owed: AtomicBool::new(false),
        }
    }
}

impl std::ops::Deref for Shared {
    type Target = Mutex<Libs>;

    fn deref(&self) -> &Mutex<Libs> {
        &self.libs
    }
}

/// How long an ordinary call that found a close waiting steps back before
/// it looks again.
const STEP_BACK: Duration = Duration::from_millis(1);

// SAFETY: `Libs` holds a module handle (NVML), resolved function pointers
// (NVAPI's query entry point, and those the platform controller's client
// keeps), and through that client one use of the library's
// platform-controller mode, which the client's `Drop` gives back. The handle
// and the pointers are process-wide and not tied to the loading thread, and
// NVML and NVAPI accept calls from any thread. The client is likewise the
// library's and not the opening thread's: on the development laptop (driver
// 621.14) a client opened on one thread was read on a second and closed on
// a third. That is how it is used: opened on the thread that loads the
// libraries, read on whichever thread samples, written on whichever thread
// applies, closed on whichever thread drops the last backend. The set call
// has not been seen from another thread than the opening one (no write had
// been made when this was written); it is given the same one pointer to a
// packet as the read, and nothing that belongs to a thread. `Libs` is only
// reachable through a `Mutex`, so calls are additionally serialised, and
// the platform controller's calls are serialised across every `Libs` of the
// process as well (see `nvapi::platform`). Closing (the `close` submodule)
// runs with the same `Mutex` held, so no call is in flight while a library
// goes, and leaves nothing behind that a later call could reach.
unsafe impl Send for Libs {}

/// Runs `f` on a handle, or reports why the handle could not be obtained.
fn via<H, T, E: Into<GpuError>>(
    handle: &Result<H, GpuError>,
    f: impl FnOnce(&H) -> Result<T, E>,
) -> Result<T, GpuError> {
    match handle {
        Ok(h) => f(h).map_err(Into::into),
        Err(e) => Err(e.clone()),
    }
}

/// Position of the one GPU on PCI bus `bus`. NVAPI exposes the bus number
/// only, so a bus that is unreadable for every GPU, or shared by two, gives
/// no answer rather than a guess.
fn pick_by_bus(buses: impl Iterator<Item = Option<u32>>, bus: u32) -> Option<usize> {
    let mut hits = buses.enumerate().filter(|(_, b)| *b == Some(bus)).map(|(i, _)| i);
    let first = hits.next()?;
    hits.next().is_none().then_some(first)
}

/// Keeps a successful read, or records the failure under `item`.
fn keep<T>(errors: &mut Vec<ItemError>, item: CapabilityId, r: Result<T, GpuError>) -> Option<T> {
    match r {
        Ok(v) => Some(v),
        Err(e) => {
            errors.push(ItemError::new(item.as_str(), e));
            None
        }
    }
}

/// Backend for one NVIDIA GPU. It reads, and writes to the driver and the
/// hardware through [`GpuBackend::write_control`]: the GPU temperature
/// limit, the offsets of the V/F curve, the power limit in the
/// `total_board_power` policy, the current limits in their own policies,
/// the platform power budget in the platform controller's packet, and the
/// memory clock offset and the fans through NVML (the fan speed also
/// through [`GpuBackend::set_fan_speed`], for the engine's fan loop); and
/// through
/// [`GpuBackend::write_platform_target`], the platform controller's GPU
/// target. To the registry it writes the override values in its own GPU's
/// driver key alone, through the trait's two override writes.
pub struct NvidiaBackend {
    libs: Arc<Shared>,
    id: GpuId,
    /// Position among the NVIDIA adapters; used when no bus location matches.
    index: u32,
    /// The adapter as Windows describes it, when it could be enumerated.
    adapter: Option<DisplayAdapter>,
}

impl NvidiaBackend {
    /// One backend per NVIDIA display adapter present. Empty when there is
    /// none. Missing vendor libraries do not fail this call: each read then
    /// reports the library as unavailable.
    ///
    /// On a machine with exactly one NVIDIA GPU this also opens the platform
    /// power controller's client. Opening it sets nothing; it is closed when
    /// the last backend is dropped.
    pub fn open_all() -> Vec<Self> {
        let nvml = Nvml::load();
        let nvapi = Nvapi::load();
        let mut adapters: Vec<Option<DisplayAdapter>> = enumerate_display_adapters()
            .unwrap_or_default()
            .into_iter()
            .filter(|a| a.pci.is_some_and(|p| p.vendor_id == NVIDIA_VENDOR_ID))
            .map(Some)
            .collect();
        if adapters.is_empty() {
            // Windows listed nothing: fall back to what NVAPI enumerates.
            let count = match &nvapi {
                Ok(api) => api.physical_gpus().map(|g| g.len()).unwrap_or(0),
                Err(_) => 0,
            };
            adapters = vec![None; count];
        }
        if adapters.is_empty() {
            // No GPU to serve, so nothing is opened for one.
            return Vec::new();
        }
        let platform = power::open_platform(&nvapi, adapters.len());
        let libs = Arc::new(Shared::new(Libs { platform, nvml, nvapi }));
        let backends = adapters.into_iter().enumerate();
        backends.map(|(i, a)| Self::new(Arc::clone(&libs), i as u32, a)).collect()
    }

    fn new(libs: Arc<Shared>, index: u32, adapter: Option<DisplayAdapter>) -> Self {
        let device_id = adapter.as_ref().and_then(|a| a.pci).map_or(0, |p| p.device_id);
        let id = GpuId::new(format!("nvidia:{device_id:04x}:{index}"));
        Self { libs, id, index, adapter }
    }

    /// Stable id of this GPU.
    pub fn id(&self) -> &GpuId {
        &self.id
    }

    fn bus(&self) -> Option<BusLocation> {
        self.adapter.as_ref().and_then(|a| a.bus)
    }

    /// The lock every call of the libraries takes. While a close waits for
    /// it, this steps back until that close has had it (or gave up at its
    /// limit): a waiting close goes before every call asked for after it.
    /// Calls already queued for the lock when the close began are not held
    /// back.
    ///
    /// Once a close was asked for, the libraries are closed before the
    /// lock is handed out, if they are not yet: by a call that was queued
    /// before the close, or by the first call after a close that gave up
    /// at its limit. Either finds them closed and answers "the graphics
    /// adapter is restarting" without touching a library.
    fn lock(&self) -> MutexGuard<'_, Libs> {
        while self.libs.closing.load(Ordering::SeqCst) > 0 {
            std::thread::sleep(STEP_BACK);
        }
        let mut libs = self.libs.lock().unwrap_or_else(PoisonError::into_inner);
        if self.libs.owed.load(Ordering::SeqCst) && !libs.is_closed() {
            libs.close();
        }
        libs
    }

    fn check(&self, gpu: &GpuId) -> Result<(), GpuError> {
        if *gpu == self.id {
            Ok(())
        } else {
            Err(GpuError::DeviceNotFound)
        }
    }
}

/// The largest board power taken for a reading, in milliwatts: a sanity
/// bound far above any graphics card, not a hardware value.
pub const BOARD_POWER_SANITY_MW: u32 = 2_000_000;

/// A board power the driver reported, when it can be one: a GPU that
/// answers draws something, so 0 mW is no reading, and neither is anything
/// above [`BOARD_POWER_SANITY_MW`]. The adapter budget counts this number
/// as the GPU's draw: a zero taken at its word would read as room that is
/// not there and would keep the drain guard from seeing that the machine
/// is near its limit (the third review, 2026-11-27). With no reading the
/// budget counts the GPU's limit in force instead. Pure.
pub fn plausible_board_power_mw(mw: u32) -> Option<u32> {
    (1..=BOARD_POWER_SANITY_MW).contains(&mw).then_some(mw)
}

/// The least a reading has to be before it is held against the limit, in
/// milliwatts: on battery the limit in force drops to 25 W at once, and what
/// the GPU drew a moment before is a reading all the same.
const FAR_ABOVE_FLOOR_MW: u32 = 300_000;

/// Whether `power_mw` cannot be the draw of a GPU whose limit in force is
/// `limit_mw`: it lies above twice that. A GPU that Windows switches off
/// between two questions answered 593 506 mW, over and over, under a limit of
/// 150 W (development laptop, 2026-12-22). Pure.
pub(super) fn far_above_the_limit(power_mw: u32, limit_mw: Option<u32>) -> bool {
    limit_mw.is_some_and(|limit| power_mw > limit.saturating_mul(2).max(FAR_ABOVE_FLOOR_MW))
}

/// Turns "the driver answered, but with nothing plausible" into an error.
fn plausible<T>(r: Result<Option<T>, GpuError>, what: &str) -> Result<T, GpuError> {
    r?.ok_or_else(|| GpuError::other(format!("no plausible {what} value was returned")))
}

/// Describes `romOverride*` values as one modification. The evidence holds
/// the value names and their count only, never the value data.
pub fn rom_override_modification(names: &[String]) -> Option<ExternalModification> {
    if names.is_empty() {
        return None;
    }
    Some(ExternalModification {
        kind: ModificationKind::RomOverridePresent,
        description: "Another tool has stored power-ceiling override values in this GPU's \
                      driver key, so the limits the driver reports are not factory values."
            .into(),
        evidence: format!("{} value(s): {}", names.len(), names.join(", ")),
    })
}

impl NvidiaBackend {
    fn read_vf_curve(&self) -> Result<VfCurve, GpuError> {
        let libs = self.lock();
        let gpu = self.nvapi_gpu(&libs);
        via(&gpu, |g| g.vf_curve())
    }

    fn read_modifications(&self) -> Partial<Vec<ExternalModification>> {
        let item = CapabilityId::ExternalModifications.as_str();
        if self.is_closed() {
            return Partial::failed(item, restarting());
        }
        let Some(adapter) = self.adapter.as_ref() else {
            return Partial::failed(item, GpuError::other("the display adapter was not found"));
        };
        // Opens the driver key for query only and lists matching binary values.
        match binary_values_with_prefix(&adapter.instance_id, ROM_OVERRIDE_PREFIX) {
            Ok(values) => {
                let names: Vec<String> = values.into_iter().map(|v| v.name).collect();
                Partial::complete(rom_override_modification(&names).into_iter().collect())
            }
            Err(e) => Partial::failed(item, GpuError::other(e.to_string())),
        }
    }
}

impl GpuBackend for NvidiaBackend {
    /// `None` once the libraries are closed: the identity cannot be re-read
    /// then, and the one read at start is kept.
    fn current_identity(&self, gpu: &GpuId) -> Option<GpuIdentity> {
        self.check(gpu).ok()?;
        if self.is_closed() {
            return None;
        }
        Some(self.identity().value)
    }

    fn describe(&self) -> BackendDescription {
        let libs = self.lock();
        let version = libs.nvapi.as_ref().ok().and_then(|api| api.driver_version().ok());
        // The backend is usable when at least one of the two libraries loaded.
        let unavailable = match (&libs.nvml, &libs.nvapi) {
            (Err(e), Err(_)) => Some(GpuError::from(e.clone())),
            _ => None,
        };
        BackendDescription {
            name: "nvidia".into(),
            vendor: GpuVendor::Nvidia,
            library_version: version.map(|d| format_driver_version(d.packed)),
            unavailable,
        }
    }

    fn capabilities(&self, gpu: &GpuId) -> Partial<CapabilitySet> {
        match self.check(gpu) {
            Ok(()) => Partial::complete(self.read_capabilities()),
            Err(e) => Partial::failed("capabilities", e),
        }
    }

    fn sample(&self, gpu: &GpuId, timestamp_ms: u64) -> Partial<TelemetrySample> {
        match self.check(gpu) {
            Ok(()) => self.read_sample(timestamp_ms),
            Err(e) => {
                let mut p = Partial::complete(TelemetrySample::empty(timestamp_ms));
                p.push_error("sample", e);
                p
            }
        }
    }

    fn read_limits(&self, gpu: &GpuId) -> Partial<GpuLimits> {
        match self.check(gpu) {
            Ok(()) => self.read_all_limits(),
            Err(e) => Partial::failed("limits", e),
        }
    }

    fn read_curve(&self, gpu: &GpuId) -> Partial<Option<VfCurve>> {
        match self.check(gpu).and_then(|()| self.read_vf_curve()) {
            Ok(curve) => Partial::complete(Some(curve)),
            Err(e) => Partial::failed(CapabilityId::VfCurve.as_str(), e),
        }
    }

    /// The driver's power policies with their roles and limits, the
    /// platform controller's values, the power limit in force with its
    /// source, and the enforced limit. Read-only; it reads megabytes, so it
    /// is not for the sampling loop.
    fn read_power(&self, gpu: &GpuId) -> Partial<PowerReading> {
        match self.check(gpu) {
            Ok(()) => self.read_power_reading(),
            Err(e) => Partial::failed("power", e),
        }
    }

    fn detect_modifications(&self, gpu: &GpuId) -> Partial<Vec<ExternalModification>> {
        match self.check(gpu) {
            Ok(()) => self.read_modifications(),
            Err(e) => Partial::failed(CapabilityId::ExternalModifications.as_str(), e),
        }
    }

    /// The power-ceiling override values in this GPU's driver key, each as
    /// stored and as decoded, sorted by name. The key is opened for query
    /// alone.
    fn read_override_values(&self, gpu: &GpuId) -> Result<Vec<OverrideValue>, GpuError> {
        self.check(gpu)?;
        if self.is_closed() {
            return Err(restarting());
        }
        self.read_key_values()
    }

    /// Builds the map of the firmware image file `image` against a fresh
    /// read of this GPU's identity, its power policies and the values in
    /// its driver key ([`ceiling::power_map`]). Read-only, and nothing is
    /// kept.
    fn build_power_map(&self, gpu: &GpuId, image: &[u8]) -> Result<PowerMap, MapError> {
        match self.check(gpu) {
            Ok(()) if self.is_closed() => Err(MapError::CannotRead(ADAPTER_RESTARTING.into())),
            Ok(()) => self.build_map(image),
            Err(error) => Err(MapError::CannotRead(error.to_string())),
        }
    }

    /// Whether the driver offers the firmware image read: the id is looked
    /// up in the library, and nothing is called (see [`ceiling`]). A closed
    /// backend answers that the adapter is restarting.
    fn can_read_firmware_image(&self, gpu: &GpuId) -> Result<(), GpuError> {
        self.check(gpu)?;
        let libs = self.lock();
        if libs.is_closed() {
            return Err(restarting());
        }
        image_lookup(&libs)
    }

    /// Reads the driver's copy of this GPU's firmware image. Sets nothing,
    /// but wakes a sleeping GPU: only the engine's read calls it, when a
    /// user asked for it. The lock of the libraries is held through the
    /// read, so a close waits for it. A closed backend answers that the
    /// adapter is restarting, without touching a library.
    fn read_firmware_image(&self, gpu: &GpuId) -> Result<Vec<u8>, GpuError> {
        self.check(gpu)?;
        let libs = self.lock();
        if libs.is_closed() {
            return Err(restarting());
        }
        let handle = self.nvapi_gpu(&libs)?;
        handle.read_firmware_image().map_err(image_read_error)
    }

    /// The override values that would put `changes` in force on the
    /// firmware version of `map` ([`ceiling::override_values`]). Pure:
    /// nothing is read or written, and no vendor library is needed. A
    /// closed backend encodes nothing: it stays closed, and the values are
    /// for the backend that discovery brings.
    fn encode_override_values(
        &self,
        gpu: &GpuId,
        map: &PowerMap,
        changes: &[(u32, u32)],
    ) -> Result<Vec<OverrideValue>, GpuError> {
        self.check(gpu)?;
        if self.is_closed() {
            return Err(restarting());
        }
        override_values(map, changes)
    }

    /// Writes `values` to this GPU's driver key. **Writes the registry.**
    /// Another GPU's id is refused, then whatever [`override_writes`]
    /// refuses, and only then is anything written (see [`ceiling`]). A
    /// closed backend refuses before anything. The lock of the libraries is
    /// held through the write, so a close waits for it and no write starts
    /// after a close.
    fn write_override_values(
        &self,
        gpu: &GpuId,
        values: &[OverrideValue],
    ) -> Result<(), GpuError> {
        let libs = self.lock();
        if libs.is_closed() {
            return Err(write_refused());
        }
        self.check(gpu)?;
        let written = self.write_key_values(values);
        drop(libs);
        written
    }

    /// Deletes the values named in `names` from this GPU's driver key.
    /// **Writes the registry.** Another GPU's id is refused, then whatever
    /// [`override_deletions`] refuses, and only then is anything deleted; a
    /// value that is not there is not an error (see [`ceiling`]). A closed
    /// backend refuses before anything; the lock is held through the
    /// deletion, as for the write.
    fn delete_override_values(&self, gpu: &GpuId, names: &[String]) -> Result<(), GpuError> {
        let libs = self.lock();
        if libs.is_closed() {
            return Err(write_refused());
        }
        self.check(gpu)?;
        let deleted = self.delete_key_values(names);
        drop(libs);
        deleted
    }

    /// Degraded when either vendor library failed to load or start. The
    /// backend can still be usable through the other one (see `describe`),
    /// but every reading that needs the missing library fails until the
    /// backend is opened again. Degraded with [`ADAPTER_RESTARTING`] once
    /// the libraries are closed.
    fn health(&self) -> BackendHealth {
        let libs = self.lock();
        if libs.is_closed() {
            return BackendHealth::Degraded(ADAPTER_RESTARTING.into());
        }
        library_health(libs.nvml.as_ref().err(), libs.nvapi.as_ref().err())
    }

    /// Closes NVML, the platform controller's client and NVAPI, in that
    /// order, with the lock every call takes held; waits at most `limit`
    /// for a call in flight, and answers false when it did not end in time:
    /// nothing is closed under that call, and the next call that has the
    /// lock closes them. Every backend of the same discovery shares
    /// these libraries, so all of them are closed. Closing again closes
    /// nothing and answers true (see the `close` submodule).
    fn close_within(&self, limit: std::time::Duration) -> bool {
        self.close_libraries_within(limit)
    }

    /// One reading for each control this GPU has, in the order they are
    /// written in: the GPU temperature limit, the V/F curve where the
    /// table's get calls give a point that can be changed (its range from
    /// NVML's graphics clock offset), the power limit, each current
    /// limit whose policy the driver reports, the platform power budget on a
    /// machine whose platform controller answers, the memory clock offset
    /// where NVML answers its get call, and the fans' range where the GPU
    /// reports fans (see the `controls` submodule). Read-only.
    fn read_controls(&self, gpu: &GpuId) -> Partial<Vec<ControlReading>> {
        match self.check(gpu) {
            Ok(()) => self.read_control_readings(),
            Err(e) => Partial::failed("controls", e),
        }
    }

    /// The fans' range and every fan's control policy and target speed,
    /// through NVML's get calls (see the `fans` submodule). Read-only.
    fn read_fans(&self, gpu: &GpuId) -> Result<gt_core::fans::FansReading, GpuError> {
        self.check(gpu)?;
        let libs = self.lock();
        let dev = self.nvml_device(&libs)?;
        fans::read_fans(&dev)
    }

    /// Sets every fan to `percent` through NVML, after the checks the fans'
    /// write makes (the set call is exported, the GPU reports fans, the
    /// speed lies within the range read now), every fan tried (see the
    /// `fans` submodule). **Writes to the driver.** Only the engine's fan
    /// loop calls this, for a GPU whose journal holds a fan setting of this
    /// app's as applied.
    fn set_fan_speed(&self, gpu: &GpuId, percent: u32) -> Result<(), GpuError> {
        self.refuse_write_if_closed()?;
        self.check(gpu)?;
        let libs = self.lock();
        let dev = self.nvml_device(&libs)?;
        fans::write_fan_speed(&dev, percent)
    }

    /// Sets what `values` names: the GPU temperature limit, the offsets of
    /// the V/F curve through the V/F table's set call, the power limit
    /// through the `total_board_power` policy, the current limits through
    /// their own policies, the platform power budget through the platform
    /// controller's envelope, and the memory clock offset and the fans
    /// through NVML.
    /// **Writes to the driver and to the platform controller.** Only the
    /// engine's apply calls this, after it has validated the values and
    /// written its journal.
    fn write_control(&self, gpu: &GpuId, values: &TuningValues) -> Result<(), GpuError> {
        self.refuse_write_if_closed()?;
        self.check(gpu)?;
        self.write_controls(values)
    }

    /// Sets the platform controller's GPU target, in milliwatts.
    /// **Writes to the platform controller.** Only the engine calls this:
    /// for an apply of the power limit above the factory maximum, for the
    /// put-back of one, and for the hold. Another GPU's id is refused; then,
    /// with get calls only, a client that is not open or does not offer the
    /// set call, and a target above the maximum the `total_board_power`
    /// policy reports now (or no such policy, or no such maximum); and only
    /// then is the packet read again and the target written (see the
    /// `target` submodule). Nothing is read back here.
    fn write_platform_target(&self, gpu: &GpuId, target_mw: u32) -> Result<(), GpuError> {
        self.refuse_write_if_closed()?;
        self.check(gpu)?;
        self.write_target(target_mw)
    }
}

#[cfg(test)]
mod tests;
