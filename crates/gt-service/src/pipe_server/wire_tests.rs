//! Tests that talk to the server over a real pipe from this process, so the
//! client is the same user as the server, plus the pure helpers they rely on.
//! Nothing here touches hardware; settings go to a temporary directory.

use std::fs::File;
use std::path::{Path, PathBuf};

use gt_core::{GpuId, MachineSettings, SystemSample, TelemetrySample};
use gt_engine::settings_store;
use gt_ipc::{Access, ErrorBody};
use serde_json::json;
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_NO_TOKEN};
use windows::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};

use super::tests::open_client;
use super::*;

/// A laptop on mains power whose battery is discharging anyway.
struct OnAcDischarging;

impl gt_engine::SystemSource for OnAcDischarging {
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
}

/// An engine with no GPUs (no backend is opened, no baseline written) that
/// samples [`OnAcDischarging`] every 250 ms. Settings stay in memory unless a
/// directory is given.
pub(super) fn engine(settings_dir: Option<&Path>) -> Arc<Engine> {
    engine_trusting(settings_dir.map(|dir| (dir, test_trust())))
}

/// [`engine`] with the rule for who may own and write the settings directory.
fn engine_trusting(settings: Option<(&Path, settings_store::Trust)>) -> Arc<Engine> {
    let cpu = gt_core::CpuInfo { vendor: None, name: None, physical_cores: None, logical_processors: None };
    let system = gt_core::SystemInfo {
        machine: gt_core::MachineInfo::default(),
        cpu,
        power_source: gt_core::PowerSource::Unknown,
        gpus: Vec::new(),
    };
    let discovery = gt_engine::discovery::Discovery { system, gpus: Vec::new(), errors: Vec::new() };
    let config = gt_engine::SamplerConfig::new(250);
    let source = Arc::new(OnAcDischarging);
    let mut engine = Engine::from_parts_with_system(discovery, Vec::new(), config, source).unwrap();
    if let Some((dir, trust)) = settings {
        engine.use_settings_dir(dir.to_path_buf(), trust);
    }
    Arc::new(engine)
}

/// The machine rule plus the account running the tests, which owns what it
/// creates in the temporary folder.
fn test_trust() -> settings_store::Trust {
    settings_store::Trust::with_current_user().unwrap()
}

/// What the settings file in `dir` holds.
fn stored(dir: &Path) -> Option<MachineSettings> {
    settings_store::read(dir, &test_trust()).unwrap()
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gt-service-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

pub(super) struct Server {
    name: String,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<Result<(), ServerError>>,
}

impl Server {
    pub(super) fn start(tag: &str, engine: Arc<Engine>, identify: Arc<Identify>) -> Self {
        let name = format!(r"\\.\pipe\GPUTuner2.Test.{}.{tag}", std::process::id());
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (name, stop) = (name.clone(), Arc::clone(&stop));
            thread::spawn(move || run_on(&name, engine, stop, identify))
        };
        Self { name, stop, thread }
    }

    pub(super) fn connect(&self) -> Client {
        Client { pipe: open_client(&self.name), next_id: 1 }
    }

    pub(super) fn stop(self) {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.join().unwrap().unwrap();
    }
}

pub(super) struct Client {
    pipe: File,
    next_id: u64,
}

impl Client {
    fn message(&mut self) -> ServerMessage {
        let text = gt_ipc::read_frame(&mut self.pipe).unwrap();
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"))
    }

    /// Sends a request and returns its response, skipping events on the way.
    fn call(&mut self, method: &str, params: Value) -> Response {
        let id = self.next_id;
        self.next_id += 1;
        let request = Request::new(id, method, params);
        gt_ipc::write_frame(&mut self.pipe, &serde_json::to_string(&request).unwrap()).unwrap();
        loop {
            if let ServerMessage::Response(response) = self.message() {
                assert_eq!(response.id, id);
                return response;
            }
        }
    }

    pub(super) fn ok<S: MethodSpec>(&mut self, params: Value) -> S::Result {
        match self.call(S::NAME, params).outcome {
            Ok(result) => serde_json::from_value(result).unwrap(),
            Err(error) => panic!("{} failed: {error:?}", S::NAME),
        }
    }

    fn refused(&mut self, method: &str, params: Value) -> ErrorBody {
        self.call(method, params).outcome.expect_err("the call should have been refused")
    }

    /// The next message, which must be an event.
    pub(super) fn event(&mut self) -> Event {
        match self.message() {
            ServerMessage::Event(event) => event,
            other => panic!("expected an event, got {other:?}"),
        }
    }

    fn rating(&mut self) -> Option<u32> {
        self.ok::<m::GetSettings>(json!({})).settings.adapter_rating_mw
    }
}

/// Panics if the calling thread carries an impersonation token.
fn assert_not_impersonating() {
    let mut token = HANDLE::default();
    // SAFETY: the pseudo-handle of the current thread is always valid and
    // `token` is a writable HANDLE.
    let opened = unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut token) };
    match opened {
        Err(error) => assert_eq!(error.code(), ERROR_NO_TOKEN.to_hresult()),
        Ok(()) => {
            drop(Owned(token));
            panic!("the thread still carries a client's token");
        }
    }
}

#[test]
fn a_same_user_client_is_identified_and_the_thread_reverts() {
    let name = format!(r"\\.\pipe\GPUTuner2.Test.{}.identify", std::process::id());
    let descriptor = Descriptor::for_pipe().unwrap();
    let pipe = Pipe::create(&name, true, &descriptor, Arc::new(AtomicBool::new(false))).unwrap();
    let own = gt_platform::token::current_process_token_facts().unwrap();
    // Nobody has connected yet: nobody is identified.
    let nobody = access::identify_pipe_client(pipe.handle.0, Some(&own.user_sid));
    assert!(matches!(nobody, Identification::Unknown(_)), "{nobody:?}");
    assert_not_impersonating();

    let mut client = open_client(&name);
    assert!(pipe.connect().unwrap());
    // Windows identifies the sender of the last data read, so a request has
    // to arrive first; the session identifies its client at the same point.
    gt_ipc::write_frame(&mut client, "{}").unwrap();
    assert_eq!(gt_ipc::read_frame(&mut &pipe).unwrap(), "{}");
    let expected = Caller {
        is_system: own.is_system,
        is_service_user: true,
        in_administrators_group: own.in_administrators_group,
        administrators_enabled: own.administrators_enabled,
        is_elevated: own.is_elevated,
    };
    let known = |identification| match identification {
        Identification::Known(caller) => caller,
        other => panic!("the client was not identified: {other:?}"),
    };
    assert_eq!(known(access::identify_pipe_client(pipe.handle.0, Some(&own.user_sid))), expected);
    assert_not_impersonating();
    assert_eq!(known(live_identify()(&pipe)), expected);
    assert_not_impersonating();
    assert_eq!(access::decide(Some(expected), Access::Configure), Ok(()));
    // With the service's own account unknown the same client is not taken for it.
    let stranger = known(access::identify_pipe_client(pipe.handle.0, None));
    assert_eq!(stranger, Caller { is_service_user: false, ..expected });
    assert_eq!(identify_client(&pipe, &*live_identify()), Ok(Some(expected)));
}

/// `SECURITY_IDENTIFICATION` for `CreateFileW`: the server may learn who the
/// client is but not act as it. (Microsoft Learn, CreateFileW, security
/// quality of service flags; std adds `SECURITY_SQOS_PRESENT` itself.)
const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;

/// Opens the client end of `name` offering its token at `qos_flags`.
fn open_client_at(name: &str, qos_flags: u32) -> File {
    use std::os::windows::fs::OpenOptionsExt;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let opened = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(qos_flags)
            .open(name);
        match opened {
            Ok(file) => return file,
            Err(error) if Instant::now() >= deadline => panic!("cannot connect: {error}"),
            Err(_) => thread::sleep(Duration::from_millis(20)),
        }
    }
}

#[test]
fn a_token_offered_for_identification_only_identifies_nobody() {
    let name = format!(r"\\.\pipe\GPUTuner2.Test.{}.sqos", std::process::id());
    let descriptor = Descriptor::for_pipe().unwrap();
    let pipe = Pipe::create(&name, true, &descriptor, Arc::new(AtomicBool::new(false))).unwrap();
    let own = gt_platform::token::current_process_token_facts().unwrap();
    // The very account the service runs as, which would hold `configure`.
    let mut client = open_client_at(&name, SECURITY_IDENTIFICATION);
    assert!(pipe.connect().unwrap());
    gt_ipc::write_frame(&mut client, "{}").unwrap();
    assert_eq!(gt_ipc::read_frame(&mut &pipe).unwrap(), "{}");
    match access::identify_pipe_client(pipe.handle.0, Some(&own.user_sid)) {
        Identification::Unknown(why) => {
            assert!(why.contains("Identification level"), "{why}");
        }
        other => panic!("an identification-level token was classified: {other:?}"),
    }
    assert_not_impersonating();
    assert_eq!(identify_client(&pipe, &*live_identify()), Ok(None));
    assert_eq!(access::level_of(None), Access::Read);
}

#[test]
fn an_identification_level_client_reads_but_cannot_configure() {
    let dir = temp_dir("sqos-session");
    let server = Server::start("sqos-session", engine(Some(&dir)), live_identify());
    let pipe = open_client_at(&server.name, SECURITY_IDENTIFICATION);
    let mut limited = Client { pipe, next_id: 1 };
    let error = limited.refused(m::SetAdapterRating::NAME, json!({ "rating_mw": 330_000 }));
    assert_eq!(error.code, ErrorCode::AccessDenied);
    assert!(error.message.contains("holds `read`"), "{}", error.message);
    assert_eq!(limited.rating(), None);
    limited.ok::<m::GetSystem>(json!({}));
    assert!(!dir.join(settings_store::SETTINGS_FILE).exists());
    // The same account connecting the ordinary way is the service's own
    // account and may configure: only the offered level made the difference.
    let mut full = server.connect();
    let set = full.ok::<m::SetAdapterRating>(json!({ "rating_mw": 330_000 }));
    assert_eq!(stored(&dir), Some(set.settings));
    assert_eq!(limited.rating(), Some(330_000));
    drop((limited, full));
    server.stop();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The live identification with everything but "same account as the service"
/// taken away, so the test below passes for that reason alone on any machine,
/// whether or not the account running the tests is an administrator.
fn same_user_only() -> Arc<Identify> {
    let live = live_identify();
    Arc::new(move |pipe: &Pipe| match live(pipe) {
        Identification::Known(caller) => Identification::Known(Caller {
            is_system: false,
            in_administrators_group: false,
            administrators_enabled: false,
            is_elevated: false,
            ..caller
        }),
        other => other,
    })
}

#[test]
fn the_same_user_sets_reads_back_and_clears_the_rating() {
    let dir = temp_dir("rating");
    let server = Server::start("rating", engine(Some(&dir)), same_user_only());
    let mut client = server.connect();
    assert_eq!(client.rating(), None);
    assert!(!dir.join(settings_store::SETTINGS_FILE).exists());

    let set = client.ok::<m::SetAdapterRating>(json!({ "rating_mw": 330_000 }));
    assert_eq!(set.settings.adapter_rating_mw, Some(330_000));
    assert_eq!(client.rating(), Some(330_000));
    assert_eq!(stored(&dir), Some(set.settings));
    // Another connection reads the same stored value.
    let mut other = server.connect();
    assert_eq!(other.rating(), Some(330_000));

    // Out of range (330 is the rating typed in watts): refused, nothing changes.
    for bad in [0u32, 330, 19_999, 1_000_001, u32::MAX] {
        let error = client.refused(m::SetAdapterRating::NAME, json!({ "rating_mw": bad }));
        assert_eq!(error.code, ErrorCode::InvalidParams, "{bad}");
        assert!(error.message.contains("outside the accepted range"), "{}", error.message);
        assert_eq!(client.rating(), Some(330_000));
    }
    // Not a rating at all; a missing field is not read as "clear".
    for bad in [json!({}), Value::Null, json!({ "rating_mw": -1 }), json!({ "rating_mw": "330000" })] {
        let error = client.refused(m::SetAdapterRating::NAME, bad.clone());
        assert_eq!(error.code, ErrorCode::InvalidParams, "{bad}");
    }
    assert_eq!(stored(&dir), Some(set.settings));
    // The bounds themselves are accepted.
    for edge in [20_000u32, 1_000_000] {
        let set = client.ok::<m::SetAdapterRating>(json!({ "rating_mw": edge }));
        assert_eq!(set.settings.adapter_rating_mw, Some(edge));
    }

    let cleared = client.ok::<m::SetAdapterRating>(json!({ "rating_mw": null }));
    assert_eq!(cleared.settings, MachineSettings::default());
    assert_eq!(client.rating(), None);
    assert_eq!(other.rating(), None);
    assert_eq!(stored(&dir), Some(MachineSettings::default()));

    drop((client, other));
    server.stop();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The service's real rule ([`settings_store::Trust::machine`]) on a
/// directory that does not exist yet: exactly what `gputuner-service
/// --console` meets on a machine where the data directory was never made.
#[test]
fn an_unelevated_service_says_it_needs_administrator_rights() {
    let dir = temp_dir("needs-admin");
    let machine = settings_store::Trust::machine();
    let server =
        Server::start("needs-admin", engine_trusting(Some((&dir, machine))), same_user_only());
    let mut client = server.connect();
    let own = gt_platform::token::current_process_token_facts().unwrap();
    let response = client.call(m::SetAdapterRating::NAME, json!({ "rating_mw": 330_000 }));
    if access::has_administrator_rights(&own) {
        // Run from an administrator terminal the directory can be made.
        assert!(response.is_ok(), "{response:?}");
        assert_eq!(client.rating(), Some(330_000));
    } else {
        let error = response.outcome.expect_err("an unelevated service cannot store the rating");
        assert_eq!(error.code, ErrorCode::ServiceNotElevated);
        assert_eq!(serde_json::to_value(error.code).unwrap(), "service_not_elevated");
        assert_eq!(error.message, access::ServiceNotElevated.to_string());
        // The technical cause stays in the service log.
        for detail in ["CreateDirectoryW", "0x", "gt-service-"] {
            assert!(!error.message.contains(detail), "{}", error.message);
        }
        // Nothing was stored, taken into use or left behind.
        assert_eq!(client.rating(), None);
        assert!(!dir.exists());
        // The connection goes on serving.
        client.ok::<m::Hello>(json!({ "protocol_version": gt_ipc::PROTOCOL_VERSION }));
    }
    drop(client);
    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_client_without_configure_is_refused_and_stays_connected() {
    let user = Caller {
        is_system: false,
        is_service_user: false,
        in_administrators_group: false,
        administrators_enabled: false,
        is_elevated: false,
    };
    let cases: [(&str, Arc<Identify>); 2] = [
        ("refused-user", Arc::new(move |_: &Pipe| Identification::Known(user))),
        ("refused-unknown", Arc::new(|_: &Pipe| Identification::Unknown("test".into()))),
    ];
    for (tag, identify) in cases {
        let dir = temp_dir(tag);
        let server = Server::start(tag, engine(Some(&dir)), identify);
        let mut client = server.connect();
        // Refused whatever the params hold: they are not even looked at.
        for params in [json!({ "rating_mw": 330_000 }), json!({ "rating_mw": null }), json!({})] {
            let error = client.refused(m::SetAdapterRating::NAME, params);
            assert_eq!(error.code, ErrorCode::AccessDenied, "{tag}");
            assert_eq!(serde_json::to_value(error.code).unwrap(), "access_denied");
            assert!(error.message.starts_with("not permitted"), "{}", error.message);
        }
        // The same connection goes on answering everything that only reads.
        client.ok::<m::Hello>(json!({ "protocol_version": gt_ipc::PROTOCOL_VERSION }));
        assert_eq!(client.rating(), None);
        client.ok::<m::GetSystem>(json!({}));
        client.ok::<m::GetTelemetry>(json!({}));
        client.ok::<m::GetSystemHistory>(json!({}));
        client.ok::<m::GetReport>(json!({}));
        client.ok::<m::Subscribe>(json!({}));
        assert!(client.ok::<m::Unsubscribe>(json!({})).was_subscribed);
        // Nothing was stored.
        assert!(!dir.join(settings_store::SETTINGS_FILE).exists(), "{tag}");
        drop(client);
        server.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_client_the_thread_cannot_revert_from_is_dropped_unserved() {
    let first = AtomicBool::new(true);
    let live = live_identify();
    let identify: Arc<Identify> = Arc::new(move |pipe: &Pipe| {
        if first.swap(false, Ordering::Relaxed) {
            Identification::Unsafe(windows::core::Error::from(ERROR_ACCESS_DENIED))
        } else {
            live(pipe)
        }
    });
    let server = Server::start("revert", engine(None), identify);
    let mut dropped = server.connect();
    let params = json!({ "protocol_version": gt_ipc::PROTOCOL_VERSION });
    let request = serde_json::to_string(&Request::new(1, m::Hello::NAME, params.clone())).unwrap();
    // The request may or may not still be accepted; it is never answered.
    let _ = gt_ipc::write_frame(&mut dropped.pipe, &request);
    assert!(gt_ipc::read_frame(&mut dropped.pipe).is_err());
    // The accept loop is unharmed and serves the next client.
    let mut next = server.connect();
    next.ok::<m::Hello>(params);
    drop((dropped, next));
    server.stop();
}

#[test]
fn the_gpu_filter_never_holds_back_the_system_event() {
    let (g0, g1) = (GpuId::new("g0"), GpuId::new("g1"));
    let gpu = |id: &GpuId| SampleEvent::Gpu { gpu: id.clone(), sample: TelemetrySample::empty(5) };
    let (only_g0, no_gpu): ([GpuId; 1], [GpuId; 0]) = ([g0.clone()], []);
    assert_eq!(event_for(gpu(&g0), None).unwrap().event, "telemetry");
    assert_eq!(event_for(gpu(&g0), Some(&only_g0)).unwrap().event, "telemetry");
    assert!(event_for(gpu(&g1), Some(&only_g0)).is_none());
    assert!(event_for(gpu(&g0), Some(&no_gpu)).is_none());
    for filter in [None, Some(&only_g0[..]), Some(&no_gpu[..])] {
        let system = SampleEvent::System { sample: SystemSample::empty(5) };
        let event = event_for(system, filter).unwrap();
        assert_eq!(event.event, "system_telemetry");
        // Readings the machine did not give are null, never 0 or false.
        let sample = &event.data["sample"];
        assert_eq!(sample["timestamp_ms"], 5);
        for field in ["on_ac", "battery_present", "charging", "discharging", "battery_rate_mw"] {
            assert!(sample[field].is_null(), "{field}");
        }
        assert!(sample["battery_percent"].is_null() && sample["battery_assist"].is_null());
    }
}
