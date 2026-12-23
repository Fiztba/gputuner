//! The idle GPU's pure parts: what keeps a GPU awake, the override journal
//! that does, the words of the log, and the gate's judgement and lines over
//! passes it is handed one by one. Nothing here touches hardware.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use gt_core::idle::{IN_USE_BY_DRIVER_PERCENT, REST_AFTER_UNUSED_SECONDS};
use gt_core::KeepsAwake::{self, Applied, Budget, Calibration, Override, StartUpApply};

use super::gate::{Verdict, AWAKE, QUIET_MS};
use super::*;
use crate::ceiling::journal::{tests::ceiling_journal, JournalStatus};
use crate::testing::{discrete, identity, switched_off};

mod sampler_tests;

pub(super) const ALL: [KeepsAwake; 5] = [Applied, Override, StartUpApply, Budget, Calibration];

/// "Windows" that answers from a script: in its `k`th read, the `k`th row
/// of what each GPU says (by the order of the GPUs it is asked about), the
/// last row once the script has run out.
#[derive(Default)]
pub(super) struct Script {
    rows: Mutex<Vec<Vec<WindowsSays>>>,
    reads: AtomicUsize,
}

impl Script {
    pub(super) fn new(rows: Vec<Vec<WindowsSays>>) -> Arc<Self> {
        Arc::new(Self { rows: Mutex::new(rows), reads: AtomicUsize::new(0) })
    }

    /// One GPU that says `first` for `passes` passes and `then` after.
    pub(super) fn one(first: WindowsSays, passes: usize, then: WindowsSays) -> Arc<Self> {
        let mut rows = vec![vec![first]; passes];
        rows.push(vec![then]);
        Self::new(rows)
    }

    pub(super) fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

impl WindowsGpuFacts for Script {
    fn read(&self, gpus: &[GpuIdentity]) -> Vec<WindowsSays> {
        let at = self.reads.fetch_add(1, Ordering::SeqCst);
        let rows = self.rows.lock().unwrap();
        let row = rows.get(at).or(rows.last()).cloned().unwrap_or_default();
        row.into_iter().take(gpus.len()).collect()
    }
}

/// A watch that names `why` for the GPUs it is told about.
pub(super) struct Watching(pub Vec<(GpuId, KeepsAwake)>);

impl Watch for Watching {
    fn watched(&self, gpu: &GpuId, _: Option<bool>) -> Option<KeepsAwake> {
        self.0.iter().find(|(one, _)| one == gpu).map(|(_, why)| *why)
    }
}

pub(super) fn ids(names: &[&str]) -> Vec<GpuId> {
    names.iter().map(|name| GpuId::new(*name)).collect()
}

/// A gate over `names` with `facts` and, when given, a watch.
pub(super) fn gate_over(names: &[&str], facts: Arc<dyn WindowsGpuFacts>) -> Gate {
    let gate = Gate::default();
    gate.set_gpus(names.iter().map(|name| identity(name, 0x10de, "1.0")).collect());
    gate.use_facts(facts);
    gate
}

fn passes(gate: &Gate, names: &[&str], count: usize) -> Vec<Vec<Verdict>> {
    (0..count).map(|_| gate.judge(&ids(names), 1_000)).collect()
}

const RESTING: Verdict = Verdict { state: GpuState::Resting, kept_awake_by: None };
const OFF: Verdict = Verdict { state: GpuState::PoweredDown, kept_awake_by: None };

fn no_override() -> bool {
    false
}

fn reasons(start_up: bool, applied: bool, calibration: bool) -> Reasons<'static> {
    Reasons { start_up, applied, override_in_key: &no_override, calibration }
}

#[test]
fn each_reason_keeps_awake_and_the_most_particular_is_named() {
    assert_eq!(keeps_awake(&reasons(false, false, false)), None);
    assert_eq!(keeps_awake(&reasons(true, false, false)), Some(StartUpApply));
    assert_eq!(keeps_awake(&reasons(false, true, false)), Some(Applied));
    assert_eq!(keeps_awake(&reasons(false, false, true)), Some(Calibration));
    let in_key = || true;
    let only_key = Reasons { override_in_key: &in_key, ..reasons(false, false, false) };
    assert_eq!(keeps_awake(&only_key), Some(Override));
    // A start-up apply is an applied tuning too; it is the more particular.
    assert_eq!(keeps_awake(&reasons(true, true, true)), Some(StartUpApply));
    let both = Reasons { override_in_key: &in_key, ..reasons(false, true, true) };
    assert_eq!(keeps_awake(&both), Some(Applied));
}

#[test]
fn the_override_journal_is_not_read_where_something_else_keeps_the_gpu_awake() {
    let asked = AtomicUsize::new(0);
    let read = || {
        asked.fetch_add(1, Ordering::SeqCst);
        true
    };
    let applied = Reasons { override_in_key: &read, ..reasons(false, true, false) };
    assert_eq!(keeps_awake(&applied), Some(Applied));
    assert_eq!(asked.load(Ordering::SeqCst), 0);
}

#[test]
fn a_journal_is_at_rest_once_its_check_has_passed_or_its_values_are_gone() {
    let mut journal = ceiling_journal("g0");
    assert!(!journal_at_rest(&journal), "written, not checked");
    journal.check = Some(gt_core::OverrideCheck {
        at_unix_s: 1,
        passed: true,
        text: "as planned".into(),
        platform_before: None,
        platform_after: None,
        enforced_limit_mw: None,
    });
    assert!(journal_at_rest(&journal), "on trial, or kept");
    journal.check.as_mut().unwrap().passed = false;
    assert!(!journal_at_rest(&journal));
    journal.status = JournalStatus::RemovalPending {
        removed_at_unix_s: 1,
        removed_in_session: Some(8),
        removed_by: "MACHINE\\owner".into(),
    };
    assert!(journal_at_rest(&journal));
    journal.status = JournalStatus::Closed {
        closed_at_unix_s: 2,
        how: crate::ceiling::journal::Closing::Removed,
        detail: "removed".into(),
    };
    assert!(journal_at_rest(&journal));
}

#[test]
fn the_words_say_what_windows_said_and_what_lets_the_gpu_go() {
    let says = discrete(false);
    assert_eq!(
        says_words(&says, 10),
        "Windows says its device is on, its engines have been unused for 10 s, and no display is \
         attached"
    );
    assert_eq!(
        says_words(&WindowsSays::default(), 0),
        "Windows says its device's power state cannot be read, its engines' use cannot be read, \
         and whether a display is attached cannot be told"
    );
    let gpu = GpuId::new("g0");
    let rests = change_line(&gpu, GpuState::Resting, None, &says, 10, 1);
    assert!(rests.starts_with("idle GPU: GPU g0 rests (Windows says its device is on"), "{rests}");
    assert!(rests.ends_with("so that Windows can switch it off, until it is in use again"));
    let kept = change_line(&gpu, GpuState::Awake, Some(Budget), &says, 12, 1);
    assert!(kept.contains("is kept awake by the adapter power budget, which is switched on"));
    assert!(kept.ends_with("switching the budget off lets it rest"), "{kept}");
    let off = change_line(&gpu, GpuState::PoweredDown, None, &switched_off(), 0, 3);
    assert!(off.starts_with("idle GPU: GPU g0 is switched off (Windows says its device is off"));
    assert!(off.ends_with("(its state changed 3 times since the line before about it, which the \
        log holds back for 10 s)"), "{off}");
    for why in ALL {
        let (what, let_go) = kept_words(why);
        assert!(!what.is_empty() && !let_go.is_empty());
    }
}

#[test]
fn without_a_seam_every_gpu_is_awake_and_nothing_is_said() {
    let gate = Gate::default();
    gate.set_gpus(vec![identity("g0", 0x10de, "1.0")]);
    for _ in 0..30 {
        assert_eq!(gate.judge(&ids(&["g0"]), 1_000), [AWAKE]);
    }
    assert!(gate.may_ask(&GpuId::new("g0")) && gate.left_alone().is_empty());
    assert!(gate.take_lines().is_empty());
}

#[test]
fn an_unused_gpu_rests_after_ten_seconds_and_is_awake_in_the_pass_it_is_used() {
    let rest = REST_AFTER_UNUSED_SECONDS as usize;
    let gate = gate_over(&["g0"], Script::one(discrete(false), 25, discrete(true)));
    let judged = passes(&gate, &["g0"], 26);
    assert!(judged[..rest - 1].iter().all(|pass| pass == &[AWAKE]), "{judged:?}");
    assert!(judged[rest - 1..25].iter().all(|pass| pass == &[RESTING]), "{judged:?}");
    assert_eq!(judged[25], [AWAKE]);
    let lines = gate.take_lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].contains("its engines have been unused for 10 s"), "{lines:?}");
}

#[test]
fn passes_count_for_their_length_not_one_second_each() {
    let gate = gate_over(&["g0"], Script::one(discrete(false), 100, discrete(false)));
    // Passes of a quarter second: ten seconds take forty of them.
    let judged: Vec<_> = (0..40).map(|_| gate.judge(&ids(&["g0"]), 250)).collect();
    assert!(judged[..39].iter().all(|pass| pass == &[AWAKE]));
    assert_eq!(judged[39], [RESTING]);
}

#[test]
fn a_gpu_with_a_display_attached_is_awake_however_long_its_engines_read_nothing() {
    let shown = WindowsSays { has_display: Some(true), ..discrete(false) };
    let unknown = WindowsSays { has_display: None, ..discrete(false) };
    let gate = gate_over(&["shown", "unknown", "none"], Script::new(vec![vec![shown, unknown, discrete(false)]]));
    let judged = passes(&gate, &["shown", "unknown", "none"], 60);
    assert!(judged.iter().all(|pass| pass[0] == AWAKE && pass[1] == AWAKE));
    assert_eq!(judged[59][2], RESTING);
}

#[test]
fn what_cannot_be_told_leaves_everything_awake() {
    let gate = gate_over(&["g0", "g1"], Script::new(vec![vec![WindowsSays::default()]]));
    // `g1` gets no answer at all: the seam answered for one GPU only.
    for pass in passes(&gate, &["g0", "g1"], 30) {
        assert_eq!(pass, [AWAKE, AWAKE]);
    }
    assert!(gate.take_lines().is_empty());
    // A GPU whose identity is not known cannot be asked about either.
    assert_eq!(gate.judge(&ids(&["g9"]), 1_000), [AWAKE]);
}

#[test]
fn a_gpu_windows_switched_off_is_powered_down_at_once_and_two_are_judged_each_by_itself() {
    let gate = gate_over(&["g0", "g1"], Script::new(vec![vec![switched_off(), discrete(true)]]));
    let judged = passes(&gate, &["g0", "g1"], 3);
    assert!(judged.iter().all(|pass| pass == &[OFF, AWAKE]));
    assert_eq!(gate.state_of(&GpuId::new("g0")), GpuState::PoweredDown);
    assert!(!gate.may_ask(&GpuId::new("g0")) && gate.may_ask(&GpuId::new("g1")));
    assert_eq!(gate.left_alone(), ids(&["g0"]));
    let lines = gate.take_lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("idle GPU: GPU g0 is switched off"));
}

#[test]
fn each_reason_keeps_its_gpu_awake_and_is_named_only_where_it_would_rest() {
    for why in ALL {
        // Unused for twenty passes, then switched off, then in use.
        let mut rows = vec![vec![discrete(false)]; 20];
        rows.extend([vec![switched_off()], vec![discrete(true)]]);
        let gate = gate_over(&["g0"], Script::new(rows));
        gate.use_watch(Arc::new(Watching(vec![(GpuId::new("g0"), why)])));
        let judged = passes(&gate, &["g0"], 22);
        let kept = Verdict { state: GpuState::Awake, kept_awake_by: Some(why) };
        assert!(judged[..9].iter().all(|pass| pass == &[AWAKE]), "{why:?} {judged:?}");
        assert!(judged[9..21].iter().all(|pass| pass == &[kept]), "{why:?} {judged:?}");
        assert_eq!(judged[21], [AWAKE], "{why:?}");
        // One line when it came to be kept awake, one when it was used:
        // nothing for the pass in which Windows said it was off, because
        // that changed nothing.
        let lines = gate.take_lines();
        assert_eq!(lines.len(), 2, "{why:?} {lines:?}");
        assert!(lines[0].contains(kept_words(why).0), "{lines:?}");
    }
}

#[test]
fn a_watch_that_panics_keeps_its_gpu_awake() {
    struct Panics;
    impl Watch for Panics {
        fn watched(&self, _: &GpuId, _: Option<bool>) -> Option<KeepsAwake> {
            panic!("the watch failed");
        }
    }
    let gate = gate_over(&["g0"], Script::new(vec![vec![switched_off()]]));
    gate.use_watch(Arc::new(Panics));
    assert_eq!(gate.judge(&ids(&["g0"]), 1_000), [AWAKE]);
}

#[test]
fn a_seam_that_panics_leaves_every_gpu_awake() {
    struct Panics;
    impl WindowsGpuFacts for Panics {
        fn read(&self, _: &[GpuIdentity]) -> Vec<WindowsSays> {
            panic!("the seam failed");
        }
    }
    let gate = gate_over(&["g0"], Arc::new(Panics));
    assert_eq!(gate.judge(&ids(&["g0"]), 1_000), [AWAKE]);
}

#[test]
fn the_log_has_one_line_per_change_and_never_one_a_second() {
    // Off and on in every pass: the state changes every second.
    let rows: Vec<Vec<WindowsSays>> =
        (0..60).map(|pass| vec![if pass % 2 == 0 { switched_off() } else { discrete(true) }]).collect();
    let gate = gate_over(&["g0"], Script::new(rows));
    let mut lines = Vec::new();
    for _ in 0..60 {
        gate.judge(&ids(&["g0"]), 1_000);
        lines.extend(gate.take_lines());
    }
    // The first change at once, then at most one line in ten seconds.
    let most = 1 + (60 * 1_000 / QUIET_MS) as usize;
    assert!(lines.len() <= most && lines.len() >= 2, "{lines:?}");
    assert!(lines[1].contains("its state changed"), "{lines:?}");
    // Steady states: one line for each change, and none for a pass that
    // changes nothing.
    let mut rows = vec![vec![discrete(true)]; 5];
    rows.extend(vec![vec![switched_off()]; 30]);
    rows.extend(vec![vec![discrete(true)]; 30]);
    let gate = gate_over(&["g0"], Script::new(rows));
    let mut lines = Vec::new();
    for _ in 0..65 {
        gate.judge(&ids(&["g0"]), 1_000);
        lines.extend(gate.take_lines());
    }
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].starts_with("idle GPU: GPU g0 is switched off"));
    assert!(lines[1].starts_with("idle GPU: GPU g0 is awake (Windows says its device is on, its \
        engines are in use, and no display is attached): it is sampled as before"), "{lines:?}");
}
