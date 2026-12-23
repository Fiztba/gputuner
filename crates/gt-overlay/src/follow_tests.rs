use super::*;
use gt_core::{SystemSample, TelemetrySample, TuningIncident, TuningState};
use gt_ipc::methods::GpuTelemetry;
use serde_json::json;

const UNIX_S: u64 = 1_800_000_000;

/// A service that answers from what the test puts into it.
#[derive(Default)]
struct Service {
    gone: bool,
    no_frames: Option<(ErrorCode, &'static str)>,
    frames: GetFramesResult,
    gpus: Vec<(&'static str, u32, u64)>,
    states: Vec<TuningState>,
    asked: Vec<(Method, Value)>,
}

impl Service {
    fn times(&self, method: Method) -> usize {
        self.asked.iter().filter(|(asked, _)| *asked == method).count()
    }
}

impl Ask for Service {
    fn ask(&mut self, method: Method, params: Value) -> Result<Value, Refusal> {
        self.asked.push((method, params.clone()));
        if self.gone {
            return Err(Refusal::Gone);
        }
        match method {
            Method::GetFrames => match self.no_frames {
                Some((code, message)) => Err(Refusal::Said(code, message.to_owned())),
                None => Ok(serde_json::to_value(&self.frames).unwrap()),
            },
            Method::GetTelemetry => {
                let sample = |load: u32, at: u64| {
                    let mut sample = TelemetrySample::empty(at);
                    sample.gpu_util_percent = Some(load);
                    sample
                };
                let gpus = self.gpus.iter().map(|(id, load, at)| GpuTelemetry {
                    gpu: GpuId::new(*id),
                    sample: Some(sample(*load, *at)),
                });
                let system = SystemSample {
                    timestamp_ms: UNIX_S * 1000,
                    cpu_package_power_mw: Some(64_000),
                    ..Default::default()
                };
                let answer = GetTelemetryResult { gpus: gpus.collect(), system: Some(system) };
                Ok(serde_json::to_value(answer).unwrap())
            }
            Method::GetTuningState => {
                let gpu = params["gpu"].as_str().unwrap();
                let state = self.states.iter().find(|state| state.gpu.as_str() == gpu).unwrap();
                Ok(json!({ "state": state }))
            }
            Method::ListProfiles => Ok(json!({ "profiles": [{
                "id": "p-1", "name": "Quiet 220",
                "gpu_model": { "vendor_id": 0x10de, "device_id": 1 },
                "values": gt_core::TuningValues::default(),
                "automatic": gt_core::Automatic::default(),
                "can_apply_automatically": false,
                "state": "untested", "state_detail": null,
                "created_at_unix_s": 0, "updated_at_unix_s": 0, "last_applied_at_unix_s": null,
            }]})),
            other => panic!("{other:?} is not for the overlay"),
        }
    }
}

struct Bench {
    follow: Follow,
    service: Service,
    began: Instant,
    ms: u64,
}

impl Bench {
    fn new() -> Self {
        let state = |gpu: &str| TuningState::none(GpuId::new(gpu));
        let service = Service {
            frames: GetFramesResult { series: 1, next: 60, frames_us: vec![10_000; 25], lost: 0 },
            gpus: vec![("small", 30, UNIX_S * 1000), ("large", 97, UNIX_S * 1000)],
            states: vec![state("small"), state("large")],
            ..Default::default()
        };
        Self { follow: Follow::new(7), service, began: Instant::now(), ms: 0 }
    }

    fn try_look(&mut self, layout: Layout) -> Result<Readings, Refusal> {
        let now = Now {
            at: self.began + Duration::from_millis(self.ms),
            unix_ms: UNIX_S * 1000 + self.ms,
        };
        for gpu in &mut self.service.gpus {
            // Read again each second, except a GPU a test has put to sleep.
            if gpu.2 != 0 {
                gpu.2 = now.unix_ms;
            }
        }
        self.ms += 250;
        self.follow.look(&mut self.service, layout, now, || Some(38))
    }

    fn look(&mut self, layout: Layout) -> Readings {
        self.try_look(layout).unwrap()
    }
}

#[test]
fn it_asks_for_frames_each_time_and_for_the_rest_now_and_then() {
    let mut bench = Bench::new();
    let first = bench.look(Layout::Standard);
    assert_eq!(bench.service.asked[0].1, json!({ "pid": 7, "series": 0, "after": 0 }));
    assert_eq!(first.fps.map(f64::round), Some(100.0));
    assert_eq!((first.cpu_percent, first.cpu_mw), (Some(38), Some(64_000)));
    assert_eq!(first.gpu.unwrap().gpu_util_percent, Some(97), "the one that works");
    assert_eq!(first.line.len(), 100);
    for _ in 0..7 {
        bench.look(Layout::Standard);
    }
    let last = bench.service.asked.iter().rfind(|(method, _)| *method == Method::GetFrames);
    assert_eq!(last.unwrap().1, json!({ "pid": 7, "series": 1, "after": 60 }));
    let times = [Method::GetFrames, Method::GetTelemetry, Method::GetTuningState];
    assert_eq!(times.map(|method| bench.service.times(method)), [8, 2, 1]);
    assert_eq!(bench.service.times(Method::ListProfiles), 0);
}

#[test]
fn another_picture_of_the_game_begins_afresh() {
    let mut bench = Bench::new();
    for _ in 0..5 {
        bench.look(Layout::Minimal);
    }
    bench.service.frames =
        GetFramesResult { series: 2, next: 3, frames_us: vec![20_000; 3], lost: 0 };
    let now = bench.look(Layout::Minimal);
    assert_eq!((now.fps.map(f64::round), now.low_fps), (Some(50.0), None));
}

#[test]
fn without_frame_times_the_rest_is_shown_and_the_reason_kept() {
    let mut bench = Bench::new();
    bench.look(Layout::Standard);
    bench.service.no_frames = Some((ErrorCode::NotAvailable, "Windows would not trace"));
    let now = bench.look(Layout::Standard);
    assert_eq!((now.fps, now.line.len()), (None, 0));
    assert!(now.gpu.is_some());
    assert_eq!(bench.follow.no_frames(), Some("Windows would not trace"));
    // A program that has just ended is no failure.
    bench.service.no_frames = Some((ErrorCode::NotFound, "no such program"));
    bench.look(Layout::Standard);
    assert_eq!(bench.follow.no_frames(), None);
    bench.service.gone = true;
    assert_eq!(bench.try_look(Layout::Standard), Err(Refusal::Gone));
}

#[test]
fn the_gpu_changes_only_when_another_does_the_work_for_a_while() {
    let mut bench = Bench::new();
    let second = |bench: &mut Bench| {
        let now = bench.look(Layout::Minimal);
        bench.ms += 750;
        now.gpu.and_then(|gpu| gpu.gpu_util_percent)
    };
    assert_eq!(second(&mut bench), Some(97));
    bench.service.gpus[0].1 = 60;
    bench.service.gpus[1].1 = 50;
    assert_eq!(second(&mut bench), Some(50), "nearly as busy");
    bench.service.gpus[1].1 = 5;
    assert_eq!([(); 3].map(|()| second(&mut bench)), [Some(5), Some(5), Some(60)]);
    // One that is asleep has only an old sample.
    bench.service.gpus[0] = ("small", 99, 0);
    assert_eq!(second(&mut bench), Some(5));
    bench.service.gpus.clear();
    assert_eq!(second(&mut bench), None);
}

#[test]
fn the_profile_has_its_name_and_a_lost_one_is_said_for_a_minute() {
    let mut bench = Bench::new();
    bench.service.states[1].status = TuningStatus::Applied;
    bench.service.states[1].profile = Some("p-1".into());
    let now = bench.look(Layout::Tuning);
    assert_eq!((now.profile.as_deref(), now.trouble), (Some("Quiet 220"), None));
    bench.ms = 4_000;
    bench.look(Layout::Tuning);
    assert_eq!(bench.service.times(Method::ListProfiles), 1, "the name is kept");

    let mut lost = TuningState::none(GpuId::new("large"));
    lost.last_incident = Some(TuningIncident {
        at_unix_s: UNIX_S + 5,
        kind: IncidentKind::Dropped,
        detail: "gone".into(),
    });
    bench.service.states[1] = lost;
    bench.ms = 6_000;
    let now = bench.look(Layout::Tuning);
    assert_eq!(now.profile, None);
    assert_eq!(now.trouble.as_deref(), Some("Profile no longer applied"));
    bench.ms = 70_000;
    assert_eq!(bench.look(Layout::Tuning).trouble, None);
}
