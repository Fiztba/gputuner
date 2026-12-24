//! Helpers shared by the unit tests: engines that touch no hardware, a fake
//! backend (which can be made to hang), engines over the engine crate's fake
//! temperature limit and its other fake controls (which live in memory),
//! private pipe names and temporary folders. `start_up` adds what the tests
//! of profiles and of start-up apply share.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use gt_core::identity::DriverInfo;
use gt_core::{
    BackendDescription, CapabilitySet, ExternalModification, GpuBackend, GpuError, GpuId,
    GpuIdentity, GpuLimits, GpuVendor, Partial, PowerReading, SystemSample, TelemetrySample,
    TuningValues, VfCurve,
};
use gt_engine::discovery::{DiscoveredGpu, Discovery, Guarded};
use gt_engine::settings_store::Trust;
use gt_engine::testing::{
    identity, Fake as LimitFake, FakeCeiling, FakeControls, FakeLimit, FakePowerPlan,
};
use gt_engine::{BaselineStore, CpuMeter, Engine, JournalFinding, SamplerConfig, SystemSource};

use crate::access::{Caller, Identification};
use crate::pipe_server::{live_identify, Identify, Pipe};

mod adapters;
mod frames;
mod raised;
mod registration;
mod start_up;

pub use adapters::{adapter_at, HandWatcher};
pub use frames::HandFrames;
pub use raised::{raised_engine, raised_engine_sampled, raised_engine_with};
pub use registration::{Asked, HandRegistration};
pub use start_up::{
    draft, in_session, kept_and_marked, leave_start_record, limit_gpu_of_model, start_record,
    MONDAY, TUESDAY,
};

/// The CPU package's draw in the wire examples, in milliwatts.
pub const EXAMPLE_CPU_PACKAGE_MW: u32 = 43_070;

/// A laptop on mains power whose battery is discharging anyway, whose CPU
/// package draws [`EXAMPLE_CPU_PACKAGE_MW`] at every reading, and whose
/// processors read every one busy.
pub struct OnAcDischarging;

/// A meter of the CPU package's draw that always reads
/// [`EXAMPLE_CPU_PACKAGE_MW`]. Reads nothing from any hardware.
struct ExampleCpuMeter;

impl CpuMeter for ExampleCpuMeter {
    fn package_power_mw(&mut self) -> Option<u32> {
        Some(EXAMPLE_CPU_PACKAGE_MW)
    }
}

/// A meter of how busy the processors are that always reads every one of
/// them busy. Reads nothing from any hardware.
struct ExampleBusy;

impl gt_engine::BusyMeter for ExampleBusy {
    fn busy_percent(&mut self) -> Option<f64> {
        Some(100.0)
    }
}

impl SystemSource for OnAcDischarging {
    fn read(&self, timestamp_ms: u64) -> Result<SystemSample, String> {
        Ok(SystemSample {
            on_ac: Some(true),
            battery_present: Some(true),
            charging: Some(false),
            discharging: Some(true),
            battery_rate_mw: Some(-18_250),
            battery_percent: Some(74),
            ..SystemSample::empty(timestamp_ms)
        })
    }

    fn open_cpu_meter(&self) -> Result<Box<dyn CpuMeter>, String> {
        Ok(Box::new(ExampleCpuMeter))
    }

    fn open_busy_meter(&self) -> Result<Box<dyn gt_engine::BusyMeter>, String> {
        Ok(Box::new(ExampleBusy))
    }
    fn open_voltage_meter(&self) -> Result<Box<dyn gt_engine::VoltageMeter>, String> {
        Ok(Box::new(ExampleVoltage))
    }
}

/// The battery's voltage the wire examples show, in millivolts.
pub const EXAMPLE_BATTERY_VOLTAGE_MV: u32 = 16_255;

/// A reader of the battery's voltage that always reads the wire examples'
/// figure. Reads nothing from any hardware.
struct ExampleVoltage;

impl gt_engine::VoltageMeter for ExampleVoltage {
    fn voltage_mv(&mut self) -> Option<u32> {
        Some(EXAMPLE_BATTERY_VOLTAGE_MV)
    }
}

/// A machine whose power state cannot be read without a panic, until it is
/// told to behave. While it panics, every sampling pass does.
pub struct PanickingSystem {
    message: String,
    panicking: AtomicBool,
}

impl PanickingSystem {
    /// A source that panics with `message` on every read.
    pub fn new(message: &str) -> Self {
        Self { message: message.to_string(), panicking: AtomicBool::new(true) }
    }

    /// Makes later reads answer instead of panicking.
    pub fn recover(&self) {
        self.panicking.store(false, Ordering::SeqCst);
    }
}

impl SystemSource for PanickingSystem {
    fn read(&self, timestamp_ms: u64) -> Result<SystemSample, String> {
        if self.panicking.load(Ordering::SeqCst) {
            panic!("{}", self.message);
        }
        OnAcDischarging.read(timestamp_ms)
    }
}

/// Where a test holds up a thread, as a driver call that does not return
/// would, until it lets it go again.
#[derive(Clone, Default)]
pub struct Gate {
    open: Arc<AtomicBool>,
    reached: Arc<AtomicBool>,
}

impl Gate {
    /// A closed gate.
    pub fn new() -> Self {
        Self::default()
    }

    /// Waits here until the gate is opened.
    pub fn wait(&self) {
        self.reached.store(true, Ordering::SeqCst);
        while !self.open.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Whether a thread has got as far as the gate.
    pub fn reached(&self) -> bool {
        self.reached.load(Ordering::SeqCst)
    }

    /// Lets every thread that waits at the gate, or comes to it later, go
    /// on. A test that closed a gate opens it before it ends, so that it
    /// leaves no thread behind.
    pub fn open(&self) {
        self.open.store(true, Ordering::SeqCst);
    }
}

/// A backend that reads nothing from any hardware and reports nothing. It
/// can be made to hang the way a vendor library does: in every sample, or
/// when it is closed.
#[derive(Default)]
pub struct Fake {
    /// Where samples wait, if anywhere.
    pub held_at: Option<Gate>,
    /// Where closing the backend (dropping it) waits, if anywhere.
    pub closes_at: Option<Gate>,
    /// Where reading the power side waits, if anywhere: a vendor call that
    /// hangs.
    pub power_at: Option<Gate>,
}

impl Drop for Fake {
    fn drop(&mut self) {
        if let Some(gate) = &self.closes_at {
            gate.wait();
        }
    }
}

impl GpuBackend for Fake {
    fn describe(&self) -> BackendDescription {
        BackendDescription {
            name: "fake".into(),
            vendor: GpuVendor::Other,
            library_version: None,
            unavailable: None,
        }
    }
    fn capabilities(&self, _: &GpuId) -> Partial<CapabilitySet> {
        Partial::complete(CapabilitySet::new())
    }
    fn sample(&self, _: &GpuId, timestamp_ms: u64) -> Partial<TelemetrySample> {
        if let Some(gate) = &self.held_at {
            gate.wait();
        }
        Partial::complete(TelemetrySample::empty(timestamp_ms))
    }
    fn read_limits(&self, _: &GpuId) -> Partial<GpuLimits> {
        Partial::complete(GpuLimits::default())
    }
    fn read_curve(&self, _: &GpuId) -> Partial<Option<VfCurve>> {
        Partial::complete(None)
    }
    fn read_power(&self, _: &GpuId) -> Partial<PowerReading> {
        if let Some(gate) = &self.power_at {
            gate.wait();
            // Policies, so that a GPU whose read returns counts as well.
            return Partial::complete(gt_engine::testing::fake_policies());
        }
        Partial::complete(PowerReading::default())
    }
    fn detect_modifications(&self, _: &GpuId) -> Partial<Vec<ExternalModification>> {
        Partial::complete(Vec::new())
    }
}

/// A GPU on the [`Fake`] backend. With `fell_back` it stands for a GPU that
/// runs on the generic backend because its vendor backend did not start.
pub fn fake_gpu(id: &str, fell_back: bool) -> DiscoveredGpu {
    gpu_on(id, fell_back, Fake::default())
}

/// As [`fake_gpu`], but every sample of this GPU waits at `gate`, so the
/// sampler of an engine that holds it completes no pass until the gate is
/// opened.
pub fn stuck_gpu(id: &str, fell_back: bool, gate: &Gate) -> DiscoveredGpu {
    gpu_on(id, fell_back, Fake { held_at: Some(gate.clone()), closes_at: None, power_at: None })
}

/// As [`fake_gpu`], but reading this GPU's power side waits at `gate`: a
/// vendor call that hangs. Once the gate is open it reports the engine
/// crate's fake policies.
pub fn power_stuck_gpu(id: &str, gate: &Gate) -> DiscoveredGpu {
    gpu_on(id, false, Fake { held_at: None, closes_at: None, power_at: Some(gate.clone()) })
}

/// As [`fake_gpu`], but closing this GPU's backend waits at `gate`: a
/// vendor library that hangs when it is shut down.
pub fn closing_gpu(id: &str, gate: &Gate) -> DiscoveredGpu {
    gpu_on(id, false, Fake { held_at: None, closes_at: Some(gate.clone()), power_at: None })
}

fn gpu_on(id: &str, fell_back: bool, backend: Fake) -> DiscoveredGpu {
    let identity = GpuIdentity {
        id: GpuId::new(id),
        vendor: GpuVendor::Other,
        name: Some(id.to_string()),
        pci: None,
        bus: None,
        vbios_version: Some("1.0".into()),
        driver: DriverInfo { version: Some("1.0".into()), branch: None, date: None },
        memory_total_bytes: None,
        is_mobile: None,
    };
    let fallback_reason =
        fell_back.then(|| GpuError::LibraryUnavailable { library: "fake.dll".into() });
    DiscoveredGpu {
        identity,
        backend: Guarded::new(Box::new(backend)),
        fallback_reason,
        identity_errors: Vec::new(),
    }
}

/// An engine over `gpus` that samples [`OnAcDischarging`] every 250 ms.
/// No backend of the machine is opened, no baseline is built and nothing is
/// stored; settings stay in memory.
pub fn engine_with_gpus(gpus: Vec<DiscoveredGpu>) -> Engine {
    engine_with_system(gpus, Arc::new(OnAcDischarging))
}

/// As [`engine_with_gpus`], with the system samples read from
/// `system_source`.
pub fn engine_with_system(
    gpus: Vec<DiscoveredGpu>,
    system_source: Arc<dyn SystemSource>,
) -> Engine {
    let config = SamplerConfig::new(250);
    Engine::from_parts_with_system(discovery_of(gpus), Vec::new(), config, system_source).unwrap()
}

/// As [`engine_with_gpus`], with a sampler of `config`.
pub fn engine_with_config(gpus: Vec<DiscoveredGpu>, config: SamplerConfig) -> Engine {
    let system = Arc::new(OnAcDischarging);
    Engine::from_parts_with_system(discovery_of(gpus), Vec::new(), config, system).unwrap()
}

/// A discovery that found `gpus` and met no problem.
pub fn discovery_of(gpus: Vec<DiscoveredGpu>) -> Discovery {
    let cpu = gt_core::CpuInfo {
        vendor: None,
        name: None,
        physical_cores: None,
        logical_processors: None,
    };
    let system = gt_core::SystemInfo {
        machine: gt_core::MachineInfo::default(),
        cpu,
        power_source: gt_core::PowerSource::Unknown,
        gpus: gpus.iter().map(|gpu| gpu.identity.clone()).collect(),
    };
    Discovery { system, gpus, errors: Vec::new() }
}

/// A GPU on the engine crate's fake backend whose one control, the GPU
/// temperature limit, is `limit`. The limit lives in memory: reading and
/// writing it touches no hardware. The GPU has PCI ids and a driver branch,
/// so a first write that reads back is reported as confirmed.
pub fn limit_gpu(id: &str, limit: &FakeLimit) -> DiscoveredGpu {
    let backend = LimitFake { name: "fake", limit: Some(limit.clone()), ..LimitFake::default() };
    DiscoveredGpu {
        identity: identity(id, 0x10de, "1.0"),
        backend: Guarded::new(Box::new(backend)),
        fallback_reason: None,
        identity_errors: Vec::new(),
    }
}

/// A GPU on the engine crate's fake backend whose controls are `controls`:
/// any of the temperature limit, the power limit and the platform power
/// budget, all of which live in memory. Reading and writing them touches no
/// hardware. The GPU has PCI ids and a driver branch, like [`limit_gpu`].
pub fn controls_gpu(id: &str, controls: &FakeControls) -> DiscoveredGpu {
    let backend =
        LimitFake { name: "fake", controls: Some(controls.clone()), ..LimitFake::default() };
    DiscoveredGpu {
        identity: identity(id, 0x10de, "1.0"),
        backend: Guarded::new(Box::new(backend)),
        fallback_reason: None,
        identity_errors: Vec::new(),
    }
}

/// An engine in `dir` over one GPU, `id`, with `controls` as its controls.
pub fn controls_engine(dir: &Path, id: &str, controls: &FakeControls) -> Engine {
    engine_in(dir, vec![controls_gpu(id, controls)])
}

/// An engine in `dir` over one GPU, `id`, with `controls` as its controls
/// and `fans` as its fans, all in memory.
pub fn fans_engine(
    dir: &Path,
    id: &str,
    controls: &FakeControls,
    fans: &gt_engine::testing::FakeFans,
) -> Engine {
    let backend = LimitFake {
        name: "fake",
        controls: Some(controls.clone()),
        fans: Some(fans.clone()),
        ..LimitFake::default()
    };
    let gpu = DiscoveredGpu {
        identity: identity(id, 0x10de, "1.0"),
        backend: Guarded::new(Box::new(backend)),
        fallback_reason: None,
        identity_errors: Vec::new(),
    };
    engine_in(dir, vec![gpu])
}

/// An engine in `dir` over one GPU, `id`, with `controls` as its controls
/// and `curve` as its V/F curve, all in memory.
pub fn curve_engine(
    dir: &Path,
    id: &str,
    controls: &FakeControls,
    curve: &gt_engine::testing::FakeCurve,
) -> Engine {
    let backend = LimitFake {
        name: "fake",
        controls: Some(controls.clone()),
        curve: Some(curve.clone()),
        ..LimitFake::default()
    };
    let gpu = DiscoveredGpu {
        identity: identity(id, 0x10de, "1.0"),
        backend: Guarded::new(Box::new(backend)),
        fallback_reason: None,
        identity_errors: Vec::new(),
    };
    engine_in(dir, vec![gpu])
}

/// A set of values that names the power limit and the platform power
/// budget, in milliwatts.
pub fn power_mw(limit_mw: u32, budget_mw: u32) -> TuningValues {
    TuningValues {
        power_limit_mw: Some(limit_mw),
        platform_envelope_mw: Some(budget_mw),
        ..TuningValues::default()
    }
}

/// A GPU on the engine crate's fake backend whose every read of the power
/// side returns `power` (`None`: nothing to report). Nothing is read from
/// any hardware.
pub fn power_gpu(id: &str, power: Option<Partial<PowerReading>>) -> DiscoveredGpu {
    let backend = LimitFake { name: "fake", power, ..LimitFake::default() };
    DiscoveredGpu {
        identity: identity(id, 0x10de, "1.0"),
        backend: Guarded::new(Box::new(backend)),
        fallback_reason: None,
        identity_errors: Vec::new(),
    }
}

/// A GPU on the engine crate's fake backend whose power-ceiling side is
/// `ceiling`: the values in its driver key and the map each firmware image
/// gets live in memory. `None` is a backend that builds no map at all.
/// Nothing is read from any hardware, the registry or a real image.
pub fn ceiling_gpu(id: &str, ceiling: Option<FakeCeiling>) -> DiscoveredGpu {
    let backend = LimitFake { name: "fake", ceiling, ..LimitFake::default() };
    DiscoveredGpu {
        identity: identity(id, 0x10de, "1.0"),
        backend: Guarded::new(Box::new(backend)),
        fallback_reason: None,
        identity_errors: Vec::new(),
    }
}

/// An engine started the way the service starts one, over `gpus`, that
/// keeps its baselines, settings and tuning journal in `dir`, judged by
/// [`test_trust`]. Only such an engine can apply anything: it has a folder
/// for the journal that is written first.
pub fn engine_in(dir: &Path, gpus: Vec<DiscoveredGpu>) -> Engine {
    engine_in_judged_by(dir, test_trust(), gpus)
}

/// As [`engine_in`], with the folder judged by `trust`: with the machine
/// rule, what the service itself meets in a folder of that name.
pub fn engine_in_judged_by(dir: &Path, trust: Trust, gpus: Vec<DiscoveredGpu>) -> Engine {
    let store = BaselineStore::Dir { dir: dir.to_path_buf(), trust };
    let (journal, config) = (JournalFinding::default(), SamplerConfig::new(250));
    Engine::start_with(discovery_of(gpus), store, journal, config, Arc::new(OnAcDischarging))
        .unwrap()
}

/// An engine in `dir` over one GPU, `id`, with the temperature limit
/// `limit` as its one control.
pub fn tuning_engine(dir: &Path, id: &str, limit: &FakeLimit) -> Engine {
    engine_in(dir, vec![limit_gpu(id, limit)])
}

/// A GPU id of its own for one test, so that the test finds its own lines
/// in the log the tests share.
pub fn unique_gpu(tag: &str) -> String {
    format!("{tag}-{}", gt_platform::secure_dir::random_suffix())
}

/// A power plan id of its own for one test, so that the test finds its own
/// lines in the log the tests share: a GUID, as Windows writes one.
pub fn unique_plan() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    format!("{:08x}-7e57-4000-8000-{next:012x}", std::process::id())
}

/// The machine's power plans in memory: `active` and `other`, neither with
/// a cap, `active` active, and a nominal frequency of 2200 MHz.
pub fn cap_plan(active: &str, other: &str) -> FakePowerPlan {
    FakePowerPlan::with(vec![(active, [0; 3]), (other, [0; 3])], active, Some(2_200))
}

/// An engine with no GPU that keeps its journals in `dir` and reads and
/// writes the cap on the processor's frequency through `plan`.
pub fn cap_engine(dir: &Path, plan: &FakePowerPlan) -> Engine {
    let mut engine = engine_in(dir, Vec::new());
    engine.use_power_plan(Arc::new(plan.clone()));
    engine
}

/// An engine with no GPU that keeps its files in `dir`, reads and writes
/// the cap through `plan`, makes its calibration's load through `load` (a
/// fake that keeps no core busy) and counts a calibration's seconds by
/// `clock` (milliseconds since 1970, moved by the test).
pub fn budget_engine(
    dir: &Path,
    plan: &FakePowerPlan,
    load: &gt_engine::testing::FakeLoad,
    clock: &Arc<std::sync::atomic::AtomicU64>,
) -> Engine {
    budget_engine_over(dir, plan, load, clock, Vec::new())
}

/// As [`budget_engine`], over the GPUs `gpus`.
pub fn budget_engine_over(
    dir: &Path,
    plan: &FakePowerPlan,
    load: &gt_engine::testing::FakeLoad,
    clock: &Arc<std::sync::atomic::AtomicU64>,
    gpus: Vec<DiscoveredGpu>,
) -> Engine {
    let mut engine = engine_in(dir, gpus);
    engine.use_power_plan(Arc::new(plan.clone()));
    engine.use_calibration_load(Arc::new(load.clone()));
    let clock = Arc::clone(clock);
    engine.use_calibration_clock(Arc::new(move || {
        clock.load(std::sync::atomic::Ordering::SeqCst)
    }));
    engine
}

/// A set of values that names the GPU temperature limit only.
pub fn limit_mc(mc: i32) -> TuningValues {
    TuningValues { gpu_temp_limit_mc: Some(mc), ..TuningValues::default() }
}

/// An engine with no GPUs. Its discovery counts as degraded: no GPU was
/// found.
pub fn engine_without_gpus() -> Engine {
    engine_with_gpus(Vec::new())
}

/// An engine with no GPUs that keeps its settings in `dir`, judged by
/// `trust`.
pub fn engine_with_settings(dir: &Path, trust: &Trust) -> Engine {
    let mut engine = engine_without_gpus();
    engine.use_settings_dir(dir.to_path_buf(), trust.clone());
    engine
}

/// The machine rule plus the account running the tests, which owns what it
/// creates in the temporary folder.
pub fn test_trust() -> Trust {
    Trust::with_current_user().unwrap()
}

/// A folder name under the system temp directory that belongs to this test
/// process; anything left there by an earlier run is removed. The folder
/// itself is not created.
pub fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gt-service-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// A pipe name of this test process for one test; never the real one.
pub fn test_pipe_name(tag: &str) -> String {
    format!(r"\\.\pipe\GPUTuner2.Test.{}.{tag}", std::process::id())
}

/// Connects to the pipe `name` for reading and writing, waiting up to ten
/// seconds for the server to have an instance free.
pub fn open_client(name: &str) -> File {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        // Not found or busy until the server has its next instance up.
        match std::fs::OpenOptions::new().read(true).write(true).open(name) {
            Ok(file) => return file,
            Err(error) if Instant::now() >= deadline => panic!("cannot connect: {error}"),
            Err(_) => thread::sleep(Duration::from_millis(20)),
        }
    }
}

/// Waits up to thirty seconds for `condition` to hold; panics with `what`
/// when it does not. It returns as soon as the condition holds, so the
/// limit costs a passing test nothing; it is this long because five
/// seconds were not enough on a machine loaded with several runs of the
/// tests at once (a watch that polls every 10 ms did not get its thirty
/// turns in time, 2026-11-27).
pub fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

/// A client whose token reads as `caller`, with the string SID `user_sid`:
/// one this machine cannot produce for a test (another account).
fn client_of_account(caller: Caller, user_sid: &str) -> Arc<Identify> {
    let user_sid = user_sid.to_owned();
    Arc::new(move |_: &Pipe| Identification::Known { caller, user_sid: user_sid.clone() })
}

/// A client of some other account that holds nothing but `read`: a standard
/// user, with the string SID `user_sid`.
pub fn standard_user(user_sid: &str) -> Arc<Identify> {
    let caller = Caller {
        is_system: false,
        is_service_user: false,
        in_administrators_group: false,
        administrators_enabled: false,
        is_elevated: false,
    };
    client_of_account(caller, user_sid)
}

/// A client of some other account that is a member of the Administrators
/// group and has not elevated, with the string SID `user_sid`: it holds
/// `tune` and not `override`.
pub fn administrator(user_sid: &str) -> Arc<Identify> {
    let caller = Caller {
        is_system: false,
        is_service_user: false,
        in_administrators_group: true,
        administrators_enabled: false,
        is_elevated: false,
    };
    client_of_account(caller, user_sid)
}

/// A client of some other account that is an elevated administrator (the
/// Administrators group enabled, the token elevated), with the string SID
/// `user_sid`: it holds `override`.
pub fn elevated_administrator(user_sid: &str) -> Arc<Identify> {
    let caller = Caller {
        is_system: false,
        is_service_user: false,
        in_administrators_group: true,
        administrators_enabled: true,
        is_elevated: true,
    };
    client_of_account(caller, user_sid)
}

/// A client that is SYSTEM, with the facts Windows gives for its token: the
/// Administrators group enabled and the token elevated. It holds `override`.
pub fn system_client() -> Arc<Identify> {
    let caller = Caller {
        is_system: true,
        is_service_user: false,
        in_administrators_group: true,
        administrators_enabled: true,
        is_elevated: true,
    };
    client_of_account(caller, gt_platform::token::LOCAL_SYSTEM_SID)
}

/// The live identification with everything but "same account as the service"
/// taken away, so that a test passes for that reason alone on any machine,
/// whether or not the account running the tests is an administrator.
pub fn same_user_only() -> Arc<Identify> {
    let live = live_identify();
    Arc::new(move |pipe: &Pipe| match live(pipe) {
        Identification::Known { caller, user_sid } => Identification::Known {
            caller: Caller {
                is_system: false,
                in_administrators_group: false,
                administrators_enabled: false,
                is_elevated: false,
                ..caller
            },
            user_sid,
        },
        other => other,
    })
}
