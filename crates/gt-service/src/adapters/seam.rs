//! The seam between the service and Windows' notifications about display
//! adapters ([`AdapterWatcher`]), the real one ([`PlatformWatcher`]), and
//! the pure parts: which adapters an engine's GPUs are, and the log lines of
//! a watch's report.

use gt_core::GpuIdentity;
use gt_platform::adapter_watch::{AdapterHandler, AdapterWatch, WatchReport};
use gt_platform::devices::DisplayAdapter;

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
        let found = match (by_bus.as_slice(), by_ids.as_slice()) {
            ([one], _) | ([], [one]) => one,
            _ => return Err(format!("the GPU {} matches no single display adapter", gpu.id)),
        };
        if !ids.iter().any(|id| id.eq_ignore_ascii_case(&found.instance_id)) {
            ids.push(found.instance_id.clone());
        }
    }
    Ok(ids)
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
