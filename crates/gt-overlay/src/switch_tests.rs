use super::*;
use gt_core::validation::ProfileTests;
use gt_core::{
    Automatic, CapabilitySet, CpuInfo, DriverInfo, GpuIdentity, GpuVendor, IncidentKind,
    MachineInfo, PowerSource, TuningIncident, TuningSource, TuningValues,
};
use gt_ipc::methods::SystemGpu;
use std::sync::mpsc::{channel, Receiver};

/// The models of the test's GPUs.
pub fn model(device: u16) -> PciIds {
    PciIds {
        vendor_id: 0x10de,
        device_id: device,
        subsystem_vendor_id: None,
        subsystem_device_id: None,
        revision_id: None,
    }
}

/// A profile for a model.
pub fn profile(id: &str, name: &str, device: u16, state: ProfileState) -> Profile {
    Profile {
        id: id.into(),
        name: name.into(),
        gpu_model: model(device),
        values: TuningValues { gpu_temp_limit_mc: Some(80_000), ..TuningValues::default() },
        automatic: Automatic::NONE,
        can_apply_automatically: true,
        state,
        state_detail: None,
        created_at_unix_s: 0,
        updated_at_unix_s: 0,
        last_applied_at_unix_s: None,
        tests: ProfileTests::default(),
    }
}

/// A GPU with `applied`, a profile's id, in force.
pub fn gpu(id: &str, name: &str, device: u16, applied: Option<&str>) -> Gpu {
    let id = GpuId::new(id);
    let state = match applied {
        Some(profile) => TuningState {
            status: TuningStatus::Applied,
            source: Some(TuningSource::Profile),
            profile: Some(profile.into()),
            ..TuningState::none(id.clone())
        },
        None => TuningState::none(id.clone()),
    };
    Gpu { id, name: name.into(), model: Some(model(device)), state, sample: None }
}

/// The incident a GPU's state ends with.
pub fn incident(kind: IncidentKind, at_unix_s: u64) -> TuningIncident {
    TuningIncident { at_unix_s, kind, detail: String::new() }
}

/// A service with three GPUs, two of one model, that does what it is told by
/// a connection that may tell it to.
#[derive(Clone)]
pub struct Fake(Arc<Mutex<State>>, bool);
struct State {
    seen: Seen,
    /// How many connections to change something were opened.
    opened: u32,
    asked: Vec<String>,
    refuse: Option<Refusal>,
}

impl Fake {
    /// One that has this to say, over a connection that only reads.
    pub fn new(seen: Seen) -> Self {
        Self(Arc::new(Mutex::new(State { seen, opened: 0, asked: vec![], refuse: None })), false)
    }

    /// A connection to it that may change something.
    pub fn to_change(&self) -> Self {
        held(&self.0).opened += 1;
        Self(Arc::clone(&self.0), true)
    }

    /// Refuses whatever is asked for from now on.
    pub fn refuse(&self, why: &str) {
        let refusal = Refusal::Said(ErrorCode::NotAvailable, why.into());
        held(&self.0).refuse = Some(refusal);
    }
}

impl Ask for Fake {
    fn ask(&mut self, method: Method, params: Value) -> Result<Value, Refusal> {
        let may_change = self.1;
        let mut state = held(&self.0);
        let State { seen, asked, refuse, .. } = &mut *state;
        let of = |seen: &mut Seen| {
            let at = seen.gpus.iter().position(|gpu| params["gpu"] == json!(gpu.id)).unwrap();
            at
        };
        match method {
            Method::GetSystem => {
                let gpu = |gpu: &Gpu| SystemGpu {
                    identity: GpuIdentity {
                        id: gpu.id.clone(),
                        vendor: GpuVendor::Nvidia,
                        name: Some(gpu.name.clone()),
                        pci: gpu.model,
                        bus: None,
                        vbios_version: None,
                        driver: DriverInfo { version: None, branch: None, date: None },
                        memory_total_bytes: None,
                        is_mobile: None,
                    },
                    backend: None,
                    capabilities: CapabilitySet::default(),
                };
                let (vendor, name, physical_cores, logical_processors) = (None, None, None, None);
                Ok(json!(GetSystemResult {
                    machine: MachineInfo::default(),
                    cpu: CpuInfo { vendor, name, physical_cores, logical_processors },
                    power_source: PowerSource::Ac { adapter_power_mw: None },
                    gpus: seen.gpus.iter().map(gpu).collect(),
                    system_capabilities: CapabilitySet::default(),
                }))
            }
            Method::ListProfiles => Ok(json!({ "profiles": seen.profiles })),
            Method::GetTelemetry => Ok(json!({ "gpus": [] })),
            Method::GetTuningState => {
                let at = of(seen);
                Ok(json!({ "state": seen.gpus[at].state }))
            }
            Method::Apply | Method::Revert if !may_change => {
                Err(Refusal::Said(ErrorCode::AccessDenied, "not permitted".into()))
            }
            Method::Apply | Method::Revert => {
                let at = of(seen);
                asked.push(format!("{} {} {}", method.name(), seen.gpus[at].id.as_str(), params["profile"]));
                if let Some(refusal) = refuse.clone() {
                    return Err(refusal);
                }
                let profile = params["profile"].as_str();
                let (id, device) = (seen.gpus[at].id.clone(), seen.gpus[at].model.unwrap().device_id);
                seen.gpus[at] = gpu(id.as_str(), "", device, profile);
                Ok(json!({}))
            }
            other => panic!("not asked for: {}", other.name()),
        }
    }
}

struct Rig {
    fake: Fake,
    switcher: Switcher,
    told: Receiver<()>,
}

impl Rig {
    fn new() -> Self {
        let seen = Seen {
            connected: true,
            gpus: vec![gpu("a", "One", 1, None), gpu("b", "One", 1, None), gpu("c", "Two", 2, None)],
            profiles: vec![
                profile("p-1", "Quiet", 1, ProfileState::Kept),
                profile("p-2", "Fast", 1, ProfileState::Untested),
                profile("p-3", "Gone", 9, ProfileState::Kept),
            ],
        };
        let fake = Fake::new(seen);
        let (reads, changes, (tell, told)) = (fake.clone(), fake.clone(), channel());
        let switcher = Switcher::start(
            move || Some(reads.clone()),
            move || Some(changes.to_change()),
            move || tell.send(()).unwrap(),
        );
        switcher.switch(true);
        told.recv_timeout(Duration::from_secs(5)).unwrap();
        Self { fake, switcher, told }
    }

    /// Wishes, waits and gives what became of it and what was asked for.
    fn wish(&self, wish: Wish) -> (Outcome, Vec<String>) {
        self.switcher.wish(wish, true);
        self.told.recv_timeout(Duration::from_secs(5)).unwrap();
        let mut outcomes = self.switcher.news().1;
        assert_eq!(outcomes.len(), 1);
        (outcomes.remove(0), std::mem::take(&mut held(&self.fake.0).asked))
    }
}

fn outcome(name: Option<&str>, refused: Option<&str>) -> Outcome {
    Outcome { by_keys: true, name: name.map(Into::into), refused: refused.map(Into::into) }
}

#[test]
fn a_profile_goes_to_every_gpu_of_its_model_or_to_the_one_named() {
    let rig = Rig::new();
    let (became, asked) = rig.wish(Wish::Profile("p-1".into(), None));
    assert_eq!(became, outcome(Some("Quiet"), None));
    assert_eq!(asked, [r#"apply a "p-1""#, r#"apply b "p-1""#]);
    let applied = |seen: Seen| seen.gpus.iter().map(|gpu| gpu.state.is_applied()).collect::<Vec<_>>();
    assert_eq!(applied(rig.switcher.news().0), [true, true, false]);
    let (became, asked) = rig.wish(Wish::NotTuned(Some(GpuId::new("b"))));
    assert_eq!((became, asked), (outcome(None, None), vec!["revert b null".to_owned()]));
    // Only what has something applied is put back, and with nothing applied
    // there is nothing to do.
    assert_eq!(rig.wish(Wish::NotTuned(None)).1, ["revert a null"]);
    assert_eq!(held(&rig.fake.0).opened, 3, "one connection for each wish");
    assert_eq!(rig.wish(Wish::NotTuned(None)), (outcome(None, None), vec![]));
    assert_eq!(held(&rig.fake.0).opened, 3, "and none for nothing");
    let (_, asked) = rig.wish(Wish::Profile("p-1".into(), Some(GpuId::new("b"))));
    assert_eq!(asked, [r#"apply b "p-1""#]);
}

#[test]
fn what_cannot_be_applied_is_refused_and_says_why() {
    let rig = Rig::new();
    let refused = |id: &str| {
        let (became, asked) = rig.wish(Wish::Profile(id.into(), None));
        assert!(asked.is_empty(), "{asked:?}");
        became
    };
    assert_eq!(refused("p-2"), outcome(Some("Fast"), Some("It is not kept yet. Apply it in GPUTuner.")));
    assert_eq!(refused("p-3"), outcome(Some("Gone"), Some("Its GPU is not there.")));
    assert_eq!(refused("p-9"), outcome(Some("The profile"), Some("It has been deleted.")));
    rig.fake.refuse("A test runs.");
    let (became, asked) = rig.wish(Wish::Profile("p-1".into(), None));
    assert_eq!((became, asked.len()), (outcome(Some("Quiet"), Some("A test runs.")), 1));
    held(&rig.fake.0).refuse = Some(Refusal::Gone);
    assert_eq!(rig.wish(Wish::Profile("p-1".into(), None)).0.refused.as_deref(), Some(NO_ANSWER));
}

#[test]
fn a_refusal_is_told_in_words_that_stand_alone() {
    let long = "not permitted: this method needs the `tune` access level and this client holds `read`";
    assert_eq!(words(ErrorCode::AccessDenied, long), "It needs administrator rights.");
    assert_eq!(words(ErrorCode::NotFound, "no profile `p-1`"), "It has been deleted.");
    let busy = "The GPUTuner service is busy. Try again in a moment.";
    for code in [ErrorCode::Busy, ErrorCode::Starting, ErrorCode::Unavailable, ErrorCode::Timeout] {
        assert_eq!(words(code, "every client slot is taken"), busy);
    }
    let said = |text| words(ErrorCode::NotAvailable, text);
    assert_eq!(said("a test of `GPU 0` is running"), "A test of GPU 0 is running");
    assert_eq!((said(""), said("ä")), (String::new(), "ä".to_owned()));
}

#[test]
fn a_look_shows_what_changed_meanwhile_and_no_service_is_seen_as_none() {
    let rig = Rig::new();
    held(&rig.fake.0).seen.gpus[2] = gpu("c", "Two", 2, Some("p-1"));
    assert!(rig.switcher.now(Duration::from_secs(5)).gpus[2].state.is_applied());
    let (tell, told) = channel();
    let switcher = Switcher::start(|| None::<Fake>, || None, move || tell.send(()).unwrap());
    switcher.switch(true);
    told.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(switcher.now(Duration::from_secs(5)), Seen::default());
    switcher.wish(Wish::NotTuned(None), false);
    while switcher.news().1.first().is_none_or(|it| it.refused.as_deref() != Some(NO_ANSWER)) {
        told.recv_timeout(Duration::from_secs(5)).unwrap();
    }
}
