//! The seam between the service and Windows about display adapters
//! ([`AdapterWatcher`]): their notifications and, for the power-ceiling
//! override's reload alone, the restart of one adapter; the real one
//! ([`PlatformWatcher`]), and the pure parts: which adapters an engine's
//! GPUs are, and the log lines of a watch's report.

use gt_core::GpuIdentity;
use gt_platform::adapter_restart::RestartOutcome;
use gt_platform::adapter_watch::{AdapterHandler, AdapterWatch, WatchReport};
use gt_platform::devices::{DeviceError, DisplayAdapter};

/// Why a restart of a display adapter was not answered with a
/// [`RestartOutcome`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestartFailure {
    /// What went wrong, in a sentence.
    pub text: String,
    /// True when Windows may have restarted the adapter all the same: the
    /// restart was asked for, and the call failed or its answer could not
    /// be read. The
    /// service then treats the adapter as restarting, and lets its return,
    /// or the wait for it, decide.
    pub may_have_restarted: bool,
}

impl From<DeviceError> for RestartFailure {
    fn from(error: DeviceError) -> Self {
        // `Failed` comes once Windows was asked: the class installer's call
        // failed, or its answer could not be read, and the restart may have
        // been made. `NotFound`, `Refused` and `Api` come before that call
        // (opening the device, setting the parameters) and mean nothing was
        // asked, so nothing was restarted.
        let may_have_restarted = matches!(error, DeviceError::Failed(_));
        Self { text: error.to_string(), may_have_restarted }
    }
}

/// A running watch. Dropping it ends the watch.
pub trait RunningWatch {
    /// What the watch holds now.
    fn report(&self) -> WatchReport;
}

impl RunningWatch for AdapterWatch {
    fn report(&self) -> WatchReport {
        AdapterWatch::report(self)
    }
}

/// Where the service's watch over display adapters comes from: Windows for
/// the installed service ([`PlatformWatcher`]), a test's own hand in tests.
pub trait AdapterWatcher: Send + Sync {
    /// The display adapters present now. Read-only.
    fn present(&self) -> Result<Vec<DisplayAdapter>, String>;

    /// Starts a watch over the adapters with these device instance ids, and
    /// the display adapter interface class as a whole, that calls `handler`
    /// for every event. `Err` means not even the class could be watched.
    fn start(
        &self,
        instance_ids: &[String],
        handler: AdapterHandler,
    ) -> Result<(Box<dyn RunningWatch>, WatchReport), String>;

    /// Whether the display adapter interface of the device instance
    /// `instance_id` is present now. Read-only: it opens nothing, registers
    /// for nothing and calls no vendor library.
    fn interface_present(&self, instance_id: &str) -> bool;

    /// **Restarts the display adapter `instance_id`**, so that its driver
    /// loads again: the reload of the power-ceiling override, and nothing
    /// else. The real one asks Windows
    /// ([`gt_platform::adapter_restart::restart_display_adapter`]); tests
    /// record the request and answer what the test says.
    fn restart(&self, instance_id: &str) -> Result<RestartOutcome, RestartFailure>;
}

/// The watch of the installed service: Windows' own notifications, through
/// [`gt_platform::adapter_watch`]. It only listens.
pub struct PlatformWatcher;

impl AdapterWatcher for PlatformWatcher {
    fn present(&self) -> Result<Vec<DisplayAdapter>, String> {
        gt_platform::devices::enumerate_display_adapters().map_err(|error| error.to_string())
    }

    fn start(
        &self,
        instance_ids: &[String],
        handler: AdapterHandler,
    ) -> Result<(Box<dyn RunningWatch>, WatchReport), String> {
        let (watch, report) =
            AdapterWatch::start(instance_ids, handler).map_err(|error| error.to_string())?;
        Ok((Box::new(watch), report))
    }

    fn interface_present(&self, instance_id: &str) -> bool {
        gt_platform::adapter_watch::interface_present(instance_id)
    }

    fn restart(&self, instance_id: &str) -> Result<RestartOutcome, RestartFailure> {
        gt_platform::adapter_restart::restart_display_adapter(instance_id).map_err(Into::into)
    }
}

/// The device instance ids of the display adapters behind `gpus`, from the
/// adapters present: each GPU by its PCI bus location, or else by its PCI
/// ids when exactly one present adapter has them. `Err` says why the GPUs
/// do not say which adapters they are: no GPU, or a GPU that matches no
/// adapter or more than one. Pure.
pub fn adapters_of(gpus: &[GpuIdentity], present: &[DisplayAdapter]) -> Result<Vec<String>, String> {
    if gpus.is_empty() {
        return Err("the engine has no GPU".to_owned());
    }
    let mut ids: Vec<String> = Vec::new();
    for gpu in gpus {
        let Some(found) = adapter_of(gpu, present) else {
            return Err(format!("the GPU {} matches no single display adapter", gpu.id));
        };
        if !ids.iter().any(|id| id.eq_ignore_ascii_case(&found.instance_id)) {
            ids.push(found.instance_id.clone());
        }
    }
    Ok(ids)
}

/// The display adapter behind `gpu`, from the adapters present: by its PCI
/// bus location, or else by its PCI ids when exactly one present adapter
/// has them. `None` when it matches no adapter, or more than one. Pure.
pub fn adapter_of<'a>(
    gpu: &GpuIdentity,
    present: &'a [DisplayAdapter],
) -> Option<&'a DisplayAdapter> {
    let by_bus: Vec<&DisplayAdapter> = match gpu.bus {
        Some(bus) => present.iter().filter(|adapter| adapter.bus == Some(bus)).collect(),
        None => Vec::new(),
    };
    let by_ids: Vec<&DisplayAdapter> = match gpu.pci {
        Some(pci) => present
            .iter()
            .filter(|adapter| {
                adapter.pci.is_some_and(|ids| {
                    ids.vendor_id == pci.vendor_id
                        && ids.device_id == pci.device_id
                        && (pci.subsystem_device_id.is_none()
                            || ids.subsystem_device_id == pci.subsystem_device_id)
                        && (pci.subsystem_vendor_id.is_none()
                            || ids.subsystem_vendor_id == pci.subsystem_vendor_id)
                })
            })
            .collect(),
        None => Vec::new(),
    };
    match (by_bus.as_slice(), by_ids.as_slice()) {
        ([one], _) | ([], [one]) => Some(one),
        _ => None,
    }
}

/// The log lines of a watch's report: the adapters Windows asks about
/// first, and those that are only told after the fact, each with the
/// reason and the sentence that the service may not survive a restart of
/// it. Pure.
pub fn report_lines(report: &WatchReport) -> Vec<String> {
    let warned = report.warned.iter().map(|id| {
        format!(
            "adapter watch: Windows asks the service before it stops the display adapter {id}, \
             and the service closes the vendor's libraries first"
        )
    });
    let late = report.late.iter().map(|(id, why)| {
        format!(
            "adapter watch: the display adapter {id} is only told after the fact, because its \
             interface could not be held open ({why}); the service may not survive a restart of \
             this adapter"
        )
    });
    warned.chain(late).collect()
}
