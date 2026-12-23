//! The sampler behind the gate: what it asks of a backend, and what its
//! samples say, pass by pass. Every backend is a fake that counts what it
//! is asked; "Windows" is a script. Nothing here touches hardware.

use std::time::{Duration, Instant};

use gt_core::{GpuState, TelemetrySample};

use super::*;
use crate::sampler::{GpuSource, Sampler, SamplerConfig};
use crate::testing::{Fake, FakeAsked, FakeSystem};

/// A sampler over `names`, each on a fake that counts its samples, behind
/// a gate with `facts` and `watch`; every pass counts as one second.
fn sampler(names: &[&str], facts: Arc<dyn WindowsGpuFacts>, watch: Option<Watching>) -> (Sampler, Vec<FakeAsked>) {
    sampler_of_busy(names, facts, watch, None)
}

/// The same, on fakes whose driver says that they are `busy`, in percent.
fn sampler_of_busy(
    names: &[&str],
    facts: Arc<dyn WindowsGpuFacts>,
    watch: Option<Watching>,
    busy: Option<u32>,
) -> (Sampler, Vec<FakeAsked>) {
    let asked: Vec<FakeAsked> = names.iter().map(|_| FakeAsked::default()).collect();
    let sources = names
        .iter()
        .zip(&asked)
        .map(|(name, asked)| {
            let fake = Fake { name: "fake", asked: Some(asked.clone()), busy, ..Fake::default() };
            GpuSource { id: GpuId::new(*name), backend: Arc::new(fake) }
        })
        .collect();
    let gate = gate_over(names, facts);
    if let Some(watch) = watch {
        gate.use_watch(Arc::new(watch));
    }
    let config = SamplerConfig::fast(2).counting(1_000);
    let clock = Box::new(|| 1_000);
    let system = Arc::new(FakeSystem::default());
    let sampler = Sampler::start_gated(sources, system, config, clock, Arc::new(gate)).unwrap();
    (sampler, asked)
}

/// Waits until `gpu` has `count` samples, stops the sampler and returns
/// them all, oldest first: one per pass.
fn history(sampler: &Sampler, gpu: &str, count: usize) -> Vec<TelemetrySample> {
    let deadline = Instant::now() + Duration::from_secs(10);
    while sampler.history(&GpuId::new(gpu), None, usize::MAX).len() < count {
        assert!(Instant::now() < deadline, "the sampler took {count} samples within 10 s");
        std::thread::sleep(Duration::from_millis(2));
    }
    sampler.shutdown();
    sampler.history(&GpuId::new(gpu), None, usize::MAX)
}

fn states(samples: &[TelemetrySample]) -> Vec<GpuState> {
    samples.iter().map(|sample| sample.state).collect()
}

fn awake(samples: &[TelemetrySample]) -> usize {
    samples.iter().filter(|sample| sample.state == GpuState::Awake).count()
}

#[test]
fn a_gpu_windows_says_is_off_is_never_asked_and_its_samples_have_no_readings() {
    let (sampler, asked) = sampler(&["g0"], Script::new(vec![vec![switched_off()]]), None);
    let samples = history(&sampler, "g0", 20);
    assert_eq!(asked[0].samples(), 0);
    for sample in &samples {
        // The time, the state, and nothing else.
        let bare = TelemetrySample { state: GpuState::PoweredDown, ..TelemetrySample::empty(sample.timestamp_ms) };
        assert_eq!(sample, &bare);
    }
}

#[test]
fn an_unused_gpu_rests_after_ten_passes_and_is_asked_again_in_the_pass_it_is_used() {
    let script = Script::one(discrete(false), 30, discrete(true));
    let (sampler, asked) = sampler(&["g0"], script.clone(), None);
    let samples = history(&sampler, "g0", 40);
    let rest = REST_AFTER_UNUSED_SECONDS as usize;
    assert!(states(&samples[..rest - 1]).iter().all(|s| *s == GpuState::Awake));
    assert!(states(&samples[rest - 1..30]).iter().all(|s| *s == GpuState::Resting));
    // The 31st pass found it in use: that very pass asked it.
    assert_eq!(samples[30].state, GpuState::Awake);
    // Every sample that is awake, and none other, was asked of the backend.
    assert_eq!(asked[0].samples(), awake(&samples));
    assert!(samples[rest - 1..30].iter().all(|s| s.kept_awake_by.is_none() && s.limiter.is_none()));
    // One pass, one read of "Windows".
    assert_eq!(script.reads(), samples.len());
}

#[test]
fn a_gpu_its_driver_calls_busy_is_read_on_whatever_windows_counts() {
    // As after a reset of the driver: Windows' counters stay at nothing.
    let unused = || Script::new(vec![vec![discrete(false)]]);
    let (busy, _) = sampler_of_busy(&["g0"], unused(), None, Some(IN_USE_BY_DRIVER_PERCENT));
    let samples = history(&busy, "g0", 30);
    assert_eq!(awake(&samples), samples.len());
    // The little that reading it makes is no use.
    let (idle, _) = sampler_of_busy(&["g0"], unused(), None, Some(2));
    let samples = history(&idle, "g0", 30);
    assert_eq!(awake(&samples), REST_AFTER_UNUSED_SECONDS as usize - 1);
}

#[test]
fn what_cannot_be_told_leaves_every_pass_as_before() {
    let (sampler, asked) = sampler(&["g0"], Script::new(vec![vec![WindowsSays::default()]]), None);
    let samples = history(&sampler, "g0", 30);
    assert_eq!(awake(&samples), samples.len());
    assert_eq!(asked[0].samples(), samples.len());
    assert!(samples.iter().all(|sample| sample.kept_awake_by.is_none()));
}

#[test]
fn a_gpu_with_a_display_is_sampled_as_before_however_long_its_engines_read_nothing() {
    let shown = WindowsSays { has_display: Some(true), ..discrete(false) };
    let unknown = WindowsSays { has_display: None, ..discrete(false) };
    let rows = vec![vec![shown, unknown, discrete(false)]];
    let (sampler, asked) = sampler(&["shown", "unknown", "none"], Script::new(rows), None);
    let shown_samples = history(&sampler, "shown", 30);
    let unknown_samples = sampler.history(&GpuId::new("unknown"), None, usize::MAX);
    let none_samples = sampler.history(&GpuId::new("none"), None, usize::MAX);
    assert_eq!(awake(&shown_samples), shown_samples.len());
    assert_eq!(asked[0].samples(), shown_samples.len());
    assert_eq!(awake(&unknown_samples), unknown_samples.len());
    assert_eq!(asked[1].samples(), unknown_samples.len());
    // Without a display it rests, each GPU judged by itself.
    assert_eq!(none_samples[29].state, GpuState::Resting);
    assert_eq!(asked[2].samples(), (REST_AFTER_UNUSED_SECONDS - 1) as usize);
}

#[test]
fn each_reason_keeps_its_gpu_sampled_and_is_named_only_where_it_would_rest() {
    for why in ALL {
        // Unused for twenty passes, switched off for ten, then in use.
        let mut rows = vec![vec![discrete(false)]; 20];
        rows.extend(vec![vec![switched_off()]; 10]);
        rows.push(vec![discrete(true)]);
        let watch = Watching(vec![(GpuId::new("g0"), why)]);
        let (sampler, asked) = sampler(&["g0"], Script::new(rows), Some(watch));
        let samples = history(&sampler, "g0", 40);
        // Asked in every pass, also while Windows said it was off.
        assert_eq!(asked[0].samples(), samples.len(), "{why:?}");
        assert_eq!(awake(&samples), samples.len(), "{why:?}");
        let named: Vec<Option<KeepsAwake>> = samples.iter().map(|s| s.kept_awake_by).collect();
        let rest = REST_AFTER_UNUSED_SECONDS as usize;
        assert!(named[..rest - 1].iter().all(Option::is_none), "{why:?} {named:?}");
        assert!(named[rest - 1..30].iter().all(|n| *n == Some(why)), "{why:?} {named:?}");
        assert!(named[30..].iter().all(Option::is_none), "{why:?} {named:?}");
    }
}

#[test]
fn two_gpus_are_judged_each_by_itself() {
    let rows = vec![vec![switched_off(), discrete(true)]];
    let (sampler, asked) = sampler(&["off", "used"], Script::new(rows), None);
    let used = history(&sampler, "used", 20);
    let off = sampler.history(&GpuId::new("off"), None, usize::MAX);
    assert!(off.iter().all(|sample| sample.state == GpuState::PoweredDown));
    assert_eq!(asked[0].samples(), 0);
    assert_eq!(awake(&used), used.len());
    assert_eq!(asked[1].samples(), used.len());
}
