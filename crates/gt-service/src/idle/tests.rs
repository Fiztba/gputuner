//! The service's seam for the idle GPU over fake reads of Windows: which
//! adapter a GPU is, what each fact comes to, that the outputs are counted
//! seldom and never on an adapter that is off, and the line of a repeat of
//! discovery that waits. Nothing here asks Windows anything, but for the
//! one test that reads this machine's own adapters.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use gt_core::{BusLocation, DriverInfo, GpuVendor};

use super::*;

const NV: u16 = 0x10de;
const INTEL: u16 = 0x8086;

fn pci(vendor_id: u16, device_id: u16) -> PciIds {
    PciIds {
        vendor_id,
        device_id,
        subsystem_vendor_id: Some(0x1d05),
        subsystem_device_id: Some(0x138f),
        revision_id: Some(0xa1),
    }
}

fn bus(device: u8) -> BusLocation {
    BusLocation { domain: 0, bus: 1, device, function: 0 }
}

fn gpu(id: &str, ids: PciIds, at: Option<BusLocation>) -> GpuIdentity {
    GpuIdentity {
        id: GpuId::new(id),
        vendor: GpuVendor::from_pci_vendor_id(ids.vendor_id),
        name: None,
        pci: Some(ids),
        bus: at,
        vbios_version: None,
        driver: DriverInfo { version: None, branch: None, date: None },
        memory_total_bytes: None,
        is_mobile: None,
    }
}

fn adapter(instance_id: &str, ids: PciIds, at: Option<BusLocation>) -> DisplayAdapter {
    DisplayAdapter {
        instance_id: instance_id.to_owned(),
        pci: Some(ids),
        bus: at,
        description: None,
        driver_version: None,
        driver_date: None,
    }
}

fn dxgi(ids: PciIds, low: u32) -> AdapterInfo {
    AdapterInfo {
        description: String::new(),
        vendor_id: ids.vendor_id,
        device_id: ids.device_id,
        subsystem_vendor_id: ids.subsystem_vendor_id.unwrap_or_default(),
        subsystem_device_id: ids.subsystem_device_id.unwrap_or_default(),
        revision: ids.revision_id.unwrap_or_default(),
        luid: Luid { high: 0, low },
        dedicated_video_memory_bytes: 0,
    }
}

/// A machine as the fake reads see it, with a count of every read.
#[derive(Default)]
struct Fake {
    adapters: Vec<DisplayAdapter>,
    /// DXGI's adapters with their outputs, when they are counted.
    dxgi: Vec<(AdapterInfo, Option<u32>)>,
    monitors: Option<Vec<String>>,
    on: Mutex<Vec<(String, Option<bool>)>>,
    /// The busiest engine by LUID's low part; `None`: nothing known.
    usage: Mutex<Option<Vec<(u32, f64)>>>,
    matchings: AtomicUsize,
    outputs_counted: Mutex<Vec<u32>>,
    monitor_reads: AtomicUsize,
    power_reads: AtomicUsize,
    use_reads: AtomicUsize,
}

impl Fake {
    fn set_on(&self, instance_id: &str, on: Option<bool>) {
        let mut all = self.on.lock().unwrap();
        all.retain(|(id, _)| id != instance_id);
        all.push((instance_id.to_owned(), on));
    }
}

impl WindowsReads for Fake {
    fn display_adapters(&self) -> Result<Vec<DisplayAdapter>, String> {
        self.matchings.fetch_add(1, Ordering::SeqCst);
        Ok(self.adapters.clone())
    }

    fn dxgi_adapters(
        &self,
        count_outputs: &dyn Fn(&AdapterInfo) -> bool,
    ) -> Result<Vec<(AdapterInfo, Option<u32>)>, String> {
        let mut counted = self.outputs_counted.lock().unwrap();
        Ok(self
            .dxgi
            .iter()
            .map(|(info, outputs)| {
                if !count_outputs(info) {
                    return (info.clone(), None);
                }
                counted.push(info.luid.low);
                (info.clone(), *outputs)
            })
            .collect())
    }

    fn monitor_parents(&self) -> Result<Vec<String>, String> {
        self.monitor_reads.fetch_add(1, Ordering::SeqCst);
        self.monitors.clone().ok_or_else(|| "no device tree".to_owned())
    }

    fn device_on(&self, instance_id: &str) -> Option<bool> {
        self.power_reads.fetch_add(1, Ordering::SeqCst);
        let all = self.on.lock().unwrap();
        all.iter().find(|(id, _)| id == instance_id).and_then(|(_, on)| *on)
    }

    fn engine_use(&self, luids: &[Luid]) -> Option<Vec<Option<f64>>> {
        self.use_reads.fetch_add(1, Ordering::SeqCst);
        let usage = self.usage.lock().unwrap();
        let usage = usage.as_ref()?;
        let of = |luid: &Luid| usage.iter().find(|(low, _)| *low == luid.low).map(|(_, p)| *p);
        Some(luids.iter().map(of).collect())
    }
}

/// A hybrid laptop: the processor's graphics drive the panel, the discrete
/// GPU has no display; both on, the discrete GPU's engines idle.
fn hybrid() -> (Fake, Vec<GpuIdentity>) {
    let (igpu, dgpu) = (pci(INTEL, 0xa7a0), pci(NV, 0x2757));
    let fake = Fake {
        adapters: vec![adapter("PCI\\IGPU", igpu, Some(bus(2))), adapter("PCI\\DGPU", dgpu, Some(bus(0)))],
        dxgi: vec![(dxgi(igpu, 1), Some(1)), (dxgi(dgpu, 2), Some(0))],
        monitors: Some(vec!["PCI\\IGPU".to_owned()]),
        usage: Mutex::new(Some(vec![(1, 12.0), (2, 0.4)])),
        ..Fake::default()
    };
    fake.set_on("PCI\\IGPU", Some(true));
    fake.set_on("PCI\\DGPU", Some(true));
    (fake, vec![gpu("igpu", igpu, Some(bus(2))), gpu("dgpu", dgpu, None)])
}

fn says(device_on: Option<bool>, in_use: Option<bool>, has_display: Option<bool>) -> WindowsSays {
    WindowsSays { device_on, in_use, has_display }
}

#[test]
fn each_gpu_is_matched_to_its_adapter_and_told_what_windows_says() {
    let (fake, gpus) = hybrid();
    let facts = PlatformFacts::with_reads(fake, MATCH_EVERY);
    let read = facts.read(&gpus);
    assert_eq!(
        read,
        [says(Some(true), Some(true), Some(true)), says(Some(true), Some(false), Some(false))]
    );
    // Off: what the configuration manager says, read in every pass.
    facts.reads.set_on("PCI\\DGPU", Some(false));
    assert_eq!(facts.read(&gpus)[1].device_on, Some(false));
}

#[test]
fn the_first_collection_and_an_adapter_the_counters_do_not_hold_say_nothing_of_use() {
    let (fake, gpus) = hybrid();
    *fake.usage.lock().unwrap() = None;
    let facts = PlatformFacts::with_reads(fake, MATCH_EVERY);
    assert!(facts.read(&gpus).iter().all(|s| s.in_use.is_none()));
    *facts.reads.usage.lock().unwrap() = Some(vec![(1, 3.0)]);
    let read = facts.read(&gpus);
    assert_eq!((read[0].in_use, read[1].in_use), (Some(true), None));
    assert_eq!((in_use(Some(1.0)), in_use(Some(0.99)), in_use(None)), (Some(true), Some(false), None));
}

#[test]
fn a_gpu_that_matches_no_single_adapter_is_told_nothing() {
    let (mut fake, mut gpus) = hybrid();
    // Two DXGI adapters with the discrete GPU's ids: which LUID is its?
    let dgpu = pci(NV, 0x2757);
    fake.dxgi.push((dxgi(dgpu, 3), Some(0)));
    // A third GPU that no display adapter is.
    gpus.push(gpu("ghost", pci(NV, 0x9999), None));
    let facts = PlatformFacts::with_reads(fake, MATCH_EVERY);
    let read = facts.read(&gpus);
    // The one GPU that was matched drives a display, so nothing here could
    // rest and the engines' counters are not read: its use is not known.
    assert_eq!(read[0], says(Some(true), None, Some(true)));
    assert_eq!(read[1], WindowsSays::default());
    assert_eq!(read[2], WindowsSays::default());
}

#[test]
fn outputs_are_counted_when_matching_and_never_in_every_pass() {
    let (fake, gpus) = hybrid();
    let facts = PlatformFacts::with_reads(fake, Duration::from_millis(80));
    for _ in 0..50 {
        facts.read(&gpus);
    }
    assert_eq!(facts.reads.matchings.load(Ordering::SeqCst), 1);
    assert_eq!(facts.reads.outputs_counted.lock().unwrap().len(), 2);
    // The configuration manager's power state is read in every pass.
    assert!(facts.reads.power_reads.load(Ordering::SeqCst) >= 100);
    std::thread::sleep(Duration::from_millis(100));
    facts.read(&gpus);
    assert_eq!(facts.reads.matchings.load(Ordering::SeqCst), 2);
    // Other GPUs than the ones matched: matched again at once.
    facts.read(&gpus[..1]);
    assert_eq!(facts.reads.matchings.load(Ordering::SeqCst), 3);
}

#[test]
fn outputs_are_not_counted_on_an_adapter_that_windows_has_switched_off() {
    let (fake, gpus) = hybrid();
    fake.set_on("PCI\\DGPU", Some(false));
    let facts = PlatformFacts::with_reads(fake, MATCH_EVERY);
    let read = facts.read(&gpus);
    assert_eq!(read[1], says(Some(false), Some(false), Some(false)));
    assert_eq!(*facts.reads.outputs_counted.lock().unwrap(), [1]);
}

#[test]
fn where_dxgi_cannot_tell_the_monitors_in_the_device_tree_do() {
    // Session 0: DXGI enumerates no output on any adapter.
    let (mut fake, gpus) = hybrid();
    for (_, outputs) in &mut fake.dxgi {
        *outputs = None;
    }
    let facts = PlatformFacts::with_reads(fake, MATCH_EVERY);
    let read = facts.read(&gpus);
    assert_eq!((read[0].has_display, read[1].has_display), (Some(true), Some(false)));
    // Read once for the matching, not once per GPU.
    assert_eq!(facts.reads.monitor_reads.load(Ordering::SeqCst), 1);
}

#[test]
fn a_machine_that_shows_no_display_anywhere_tells_nothing_of_displays() {
    let none = |all: &[Option<u32>]| {
        has_display(Some(true), all[0], all, "PCI\\A", &|| Some(Vec::new()))
    };
    // DXGI counted, and found nothing anywhere: not "no display", and the
    // device tree, which holds no monitor either, does not say so.
    assert_eq!(none(&[Some(0), Some(0)]), None);
    // DXGI cannot tell, and the device tree holds no monitor.
    assert_eq!(none(&[None]), None);
    // Nor when the device tree cannot be read.
    assert_eq!(has_display(Some(true), None, &[None], "PCI\\A", &|| None), None);
    // Off is no display, whatever else is said.
    assert_eq!(has_display(Some(false), Some(3), &[Some(3)], "PCI\\A", &|| None), Some(false));
    // The device tree's ids are compared as Windows compares them.
    let tree = || Some(vec!["pci\\a".to_owned()]);
    assert_eq!(has_display(None, None, &[None], "PCI\\A", &tree), Some(true));
}

/// Session 0, where the service runs: DXGI lists the adapters and not one
/// output. The monitors in the device tree then say which adapter has a
/// display, so that a hybrid laptop's discrete GPU can rest and a GPU
/// that drives the screen never does.
#[test]
fn where_dxgi_counts_no_output_anywhere_the_device_tree_says_who_has_a_display() {
    let none_anywhere = [Some(0), Some(0)];
    let panel_on_igpu = || Some(vec!["PCI\\IGPU".to_owned()]);
    assert_eq!(has_display(Some(true), Some(0), &none_anywhere, "PCI\\IGPU", &panel_on_igpu), Some(true));
    assert_eq!(has_display(Some(true), Some(0), &none_anywhere, "PCI\\DGPU", &panel_on_igpu), Some(false));
    // Where DXGI found an output somewhere, it decides, and the tree is not asked.
    let asked = std::cell::Cell::new(0);
    let tree = || {
        asked.set(asked.get() + 1);
        Some(vec!["PCI\\DGPU".to_owned()])
    };
    assert_eq!(has_display(Some(true), Some(0), &[Some(1), Some(0)], "PCI\\DGPU", &tree), Some(false));
    assert_eq!(asked.get(), 0);
    // The whole seam, as the service sees a hybrid laptop.
    let (mut fake, gpus) = hybrid();
    for (_, outputs) in &mut fake.dxgi {
        *outputs = Some(0);
    }
    let facts = PlatformFacts::with_reads(fake, MATCH_EVERY);
    let read = facts.read(&gpus);
    assert_eq!((read[0].has_display, read[1].has_display), (Some(true), Some(false)));
    assert_eq!(facts.reads.monitor_reads.load(Ordering::SeqCst), 1, "the tree is read once for both");
}

/// The counters of the GPUs' engines are read only where a GPU has no
/// display and so could rest: on a machine whose every GPU drives a
/// screen, or tells nothing of that, they are never read.
#[test]
fn the_engines_counters_are_read_only_where_a_gpu_could_rest() {
    let (fake, gpus) = hybrid();
    let facts = PlatformFacts::with_reads(fake, MATCH_EVERY);
    facts.read(&gpus);
    facts.read(&gpus);
    assert_eq!(facts.reads.use_reads.load(Ordering::SeqCst), 2, "the discrete GPU has no display");
    // Both drive a screen: nothing could rest, and nothing is read.
    let (mut fake, gpus) = hybrid();
    fake.dxgi[1].1 = Some(1);
    let facts = PlatformFacts::with_reads(fake, MATCH_EVERY);
    let read = facts.read(&gpus);
    assert_eq!(facts.reads.use_reads.load(Ordering::SeqCst), 0);
    assert_eq!((read[0].in_use, read[1].in_use), (None, None), "not known, which counts as in use");
    assert_eq!((read[0].has_display, read[1].has_display), (Some(true), Some(true)));
}

#[test]
fn a_repeat_of_discovery_waits_only_while_a_gpu_is_left_alone() {
    assert_eq!(repeat_waits_line(&[]), None);
    let one = repeat_waits_line(&[GpuId::new("nvidia:0")]).unwrap();
    assert!(one.starts_with("discovery: the repeat that is due waits while GPU nvidia:0 is left \
        alone so that Windows can switch it off"), "{one}");
    let two = repeat_waits_line(&[GpuId::new("a"), GpuId::new("b")]).unwrap();
    assert!(two.contains("GPU a, b are left alone so that Windows can switch them off"), "{two}");
}

/// Matches this machine's own GPUs to its adapters and reads what Windows
/// says of them: the configuration manager, DXGI's enumeration and the
/// performance counters, none of which asks a device anything.
#[test]
fn this_machines_gpus_can_be_told_of() {
    let present = PlatformReads::default().display_adapters().unwrap_or_default();
    let gpus: Vec<GpuIdentity> = present
        .iter()
        .enumerate()
        .filter_map(|(index, a)| Some(gpu(&format!("gpu{index}"), a.pci?, a.bus)))
        .collect();
    let facts = PlatformFacts::new();
    for _ in 0..2 {
        let read = facts.read(&gpus);
        assert_eq!(read.len(), gpus.len());
        println!("{read:?}");
        std::thread::sleep(Duration::from_millis(200));
    }
}
