//! The thread that knows the profiles and switches them, so that the icon
//! never waits for the service. It asks every ten seconds what is applied,
//! and at once when it is asked for something. Everything it asks for comes
//! from the service's memory: none of it wakes a GPU.
//!
//! A profile is applied by its id, never with values of this program's own,
//! and only one that is kept: a trial belongs in the window. The connection
//! it asks with may only read; for each wish it opens one that may change
//! something (`link.rs`) and closes it again.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use gt_core::{GpuId, PciIds, Profile, ProfileState, TelemetrySample, TuningState, TuningStatus};
use gt_ipc::methods::{
    ApplyParams, GetSystemResult, GetTelemetryResult, GetTuningStateParams, GetTuningStateResult,
    ListProfilesResult, RevertParams,
};
use gt_ipc::{ErrorCode, Method};
use serde_json::{json, Value};

use crate::follow::{asked, Ask, Refusal};

/// How often it asks what is applied when nobody wants anything.
const EVERY: Duration = Duration::from_secs(10);

/// One GPU.
#[derive(Debug, Clone, PartialEq)]
pub struct Gpu {
    /// Its id.
    pub id: GpuId,
    /// Its name.
    pub name: String,
    /// Its model, which a profile is for.
    pub model: Option<PciIds>,
    /// What is applied to it.
    pub state: TuningState,
    /// Its newest sample.
    pub sample: Option<TelemetrySample>,
}

/// What the service said last.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Seen {
    /// It answers.
    pub connected: bool,
    /// Every GPU.
    pub gpus: Vec<Gpu>,
    /// Every stored profile.
    pub profiles: Vec<Profile>,
}

impl Seen {
    /// The profile with this id.
    pub fn profile(&self, id: &str) -> Option<&Profile> {
        self.profiles.iter().find(|profile| profile.id == id)
    }

    /// The kept profiles of a GPU's model.
    pub fn kept_for<'a>(&'a self, gpu: &'a Gpu) -> impl Iterator<Item = &'a Profile> {
        self.profiles.iter().filter(|profile| {
            profile.state == ProfileState::Kept && Some(profile.gpu_model) == gpu.model
        })
    }
}

/// What the user wants done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wish {
    /// The profile with this id applied: to one GPU, or to every one of its
    /// model.
    Profile(String, Option<GpuId>),
    /// Everything of the app's put back: on one GPU, or on all.
    NotTuned(Option<GpuId>),
}

/// What became of a wish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// It came from a shortcut.
    pub by_keys: bool,
    /// The profile's name, or `None` for "Not tuned".
    pub name: Option<String>,
    /// Why it was not done, in one sentence.
    pub refused: Option<String>,
}

#[derive(Default)]
struct Todo {
    /// Whether there is an icon at all.
    on: bool,
    /// How many looks were asked for.
    looks: u64,
    /// The newest wish; one that was not begun yet is replaced.
    wish: Option<(Wish, bool)>,
}

#[derive(Default)]
struct Done {
    seen: Seen,
    /// How many of the looks asked for are done.
    looks: u64,
    outcomes: Vec<Outcome>,
}

#[derive(Default)]
struct Shared {
    todo: Mutex<Todo>,
    asked: Condvar,
    done: Mutex<Done>,
    answered: Condvar,
}

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Nothing is left half done under these locks.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The thread, from the icon's side.
pub struct Switcher {
    shared: Arc<Shared>,
}

impl Switcher {
    /// Starts it. `connect` opens a connection to the service that reads, or
    /// not, and `change` one that may change something; `tell` is called
    /// after each look. The thread ends with the program.
    pub fn start<S: Ask>(
        connect: impl FnMut() -> Option<S> + Send + 'static,
        change: impl FnMut() -> Option<S> + Send + 'static,
        tell: impl Fn() + Send + 'static,
    ) -> Self {
        let shared = Arc::new(Shared::default());
        let theirs = Arc::clone(&shared);
        std::thread::spawn(move || work(&theirs, connect, change, tell));
        Self { shared }
    }

    fn todo(&self, change: impl FnOnce(&mut Todo)) {
        change(&mut held(&self.shared.todo));
        self.shared.asked.notify_one();
    }

    /// Begins to ask, or gives the connection back.
    pub fn switch(&self, on: bool) {
        self.todo(|todo| todo.on = on);
    }

    /// Has something done. Of several that wait, the newest counts.
    pub fn wish(&self, wish: Wish, by_keys: bool) {
        self.todo(|todo| todo.wish = Some((wish, by_keys)));
    }

    /// Asks for a look and does not wait for it.
    pub fn look(&self) {
        self.todo(|todo| todo.looks += 1);
    }

    /// What the service says now, or what it said last when it takes longer
    /// than `most` to say it.
    pub fn now(&self, most: Duration) -> Seen {
        let mut wanted = 0;
        self.todo(|todo| {
            todo.looks += 1;
            wanted = todo.looks;
        });
        let done = held(&self.shared.done);
        let waited = self.shared.answered.wait_timeout_while(done, most, |done| done.looks < wanted);
        waited.unwrap_or_else(PoisonError::into_inner).0.seen.clone()
    }

    /// What the service said last, and what became of wishes since this was
    /// last called.
    pub fn news(&self) -> (Seen, Vec<Outcome>) {
        let mut done = held(&self.shared.done);
        (done.seen.clone(), std::mem::take(&mut done.outcomes))
    }
}

/// A connection with the GPUs it found.
struct Service<S> {
    link: S,
    gpus: Vec<(GpuId, String, Option<PciIds>)>,
}

fn work<S: Ask>(
    shared: &Shared,
    mut connect: impl FnMut() -> Option<S>,
    mut change: impl FnMut() -> Option<S>,
    tell: impl Fn(),
) {
    let mut service: Option<Service<S>> = None;
    // Whether it was on when it last asked: the first look waits for nothing.
    let mut was_on = false;
    loop {
        let (looks, wish) = {
            let mut todo = held(&shared.todo);
            if !todo.on {
                service = None;
                todo = shared
                    .asked
                    .wait_while(todo, |todo| !todo.on)
                    .unwrap_or_else(PoisonError::into_inner);
            } else if was_on {
                let done = held(&shared.done).looks;
                let idle = |todo: &mut Todo| todo.on && todo.looks == done && todo.wish.is_none();
                todo = shared
                    .asked
                    .wait_timeout_while(todo, EVERY, idle)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
                if !todo.on {
                    was_on = false;
                    continue;
                }
            }
            was_on = true;
            (todo.looks, todo.wish.take())
        };
        let mut seen = look(&mut service, &mut connect);
        let outcome = wish.map(|(wish, by_keys)| {
            let (name, refused) = carry_out(&mut change, &seen, &wish);
            seen = look(&mut service, &mut connect);
            Outcome { by_keys, name, refused }
        });
        {
            let mut done = held(&shared.done);
            (done.seen, done.looks) = (seen, looks);
            done.outcomes.extend(outcome);
        }
        shared.answered.notify_all();
        tell();
    }
}

/// Asks what there is to know. A connection that is gone is opened once
/// more: the service may have been started again since.
fn look<S: Ask>(service: &mut Option<Service<S>>, connect: &mut impl FnMut() -> Option<S>) -> Seen {
    for _ in 0..2 {
        if service.is_none() {
            *service = connect().and_then(first);
        }
        let Some(open) = service.as_mut() else { break };
        if let Ok(seen) = everything(open) {
            return seen;
        }
        *service = None;
    }
    Seen::default()
}

/// Asks a new connection for the GPUs.
fn first<S: Ask>(mut link: S) -> Option<Service<S>> {
    let system: GetSystemResult = asked(&mut link, Method::GetSystem, &json!({})).ok()?;
    let gpu = |gpu: gt_ipc::methods::SystemGpu| {
        let name = gpu.identity.name.unwrap_or_else(|| "GPU".to_owned());
        (gpu.identity.id, name, gpu.identity.pci)
    };
    Some(Service { link, gpus: system.gpus.into_iter().map(gpu).collect() })
}

/// The profiles, what is applied and the newest samples; `Err` when the
/// connection is gone.
fn everything<S: Ask>(service: &mut Service<S>) -> Result<Seen, ()> {
    let link = &mut service.link;
    let profiles: Option<ListProfilesResult> = said(asked(link, Method::ListProfiles, &json!({})))?;
    let samples: Option<GetTelemetryResult> = said(asked(link, Method::GetTelemetry, &json!({})))?;
    let mut samples = samples.unwrap_or_default().gpus;
    let mut gpus = Vec::new();
    for (id, name, model) in &service.gpus {
        let params = GetTuningStateParams { gpu: id.clone() };
        let state: Option<GetTuningStateResult> =
            said(asked(link, Method::GetTuningState, &params))?;
        let at = samples.iter().position(|sample| &sample.gpu == id);
        gpus.push(Gpu {
            id: id.clone(),
            name: name.clone(),
            model: *model,
            state: state.map_or_else(|| TuningState::none(id.clone()), |answer| answer.state),
            sample: at.and_then(|at| samples.swap_remove(at).sample),
        });
    }
    Ok(Seen { connected: true, gpus, profiles: profiles.map(|it| it.profiles).unwrap_or_default() })
}

/// An answer, or none where the service refused; `Err` when it is gone.
fn said<T>(answer: Result<T, Refusal>) -> Result<Option<T>, ()> {
    match answer {
        Ok(answer) => Ok(Some(answer)),
        Err(Refusal::Said(..)) => Ok(None),
        Err(Refusal::Gone) => Err(()),
    }
}

/// Said when there is no answer.
pub const NO_ANSWER: &str = "The GPUTuner service does not answer.";

/// A refusal of the service in the words of a notification, which stands
/// alone and is cut when it is long: a short sentence for what has nothing to
/// do with the profile, and else the service's own, which says what it is.
fn words(code: ErrorCode, said: &str) -> String {
    match code {
        ErrorCode::AccessDenied => "It needs administrator rights.".to_owned(),
        ErrorCode::Busy | ErrorCode::Starting | ErrorCode::Unavailable | ErrorCode::Timeout => {
            "The GPUTuner service is busy. Try again in a moment.".to_owned()
        }
        ErrorCode::NotFound => "It has been deleted.".to_owned(),
        _ => {
            let mut said = said.replace('`', "");
            if let Some(first) = said.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            said
        }
    }
}

/// Does what was wished for. Returns the profile's name, and why it was not
/// done.
fn carry_out<S: Ask>(
    change: &mut impl FnMut() -> Option<S>,
    seen: &Seen,
    wish: &Wish,
) -> (Option<String>, Option<String>) {
    let chosen = match wish {
        Wish::Profile(id, _) => Some((id, seen.profile(id))),
        Wish::NotTuned(_) => None,
    };
    let name = chosen.map(|(_, found)| found.map_or("The profile", |profile| &profile.name).to_owned());
    let refused = |why: &str| (name.clone(), Some(why.to_owned()));
    if !seen.connected {
        return refused(NO_ANSWER);
    }
    let (Wish::Profile(_, on) | Wish::NotTuned(on)) = wish;
    let meant = seen.gpus.iter().filter(|gpu| on.as_ref().is_none_or(|on| on == &gpu.id));
    let calls: Vec<(Method, Option<Value>)> = match chosen {
        Some((_, None)) => return refused("It has been deleted."),
        Some((_, Some(profile))) if profile.state != ProfileState::Kept => {
            return refused("It is not kept yet. Apply it in GPUTuner.");
        }
        Some((id, Some(profile))) => meant
            .filter(|gpu| gpu.model == Some(profile.gpu_model))
            .map(|gpu| ApplyParams::profile(gpu.id.clone(), id.as_str()))
            .map(|params| (Method::Apply, serde_json::to_value(params).ok()))
            .collect(),
        None => meant
            .filter(|gpu| gpu.state.status != TuningStatus::None)
            .map(|gpu| RevertParams { gpu: gpu.id.clone() })
            .map(|params| (Method::Revert, serde_json::to_value(params).ok()))
            .collect(),
    };
    if calls.is_empty() && chosen.is_some() {
        return refused("Its GPU is not there.");
    }
    if calls.is_empty() {
        return (name, None);
    }
    let Some(mut link) = change() else { return refused(NO_ANSWER) };
    for (method, params) in calls {
        match link.ask(method, params.unwrap_or_default()) {
            Ok(_) => {}
            Err(Refusal::Said(code, why)) => return refused(&words(code, &why)),
            Err(Refusal::Gone) => return refused(NO_ANSWER),
        }
    }
    (name, None)
}

#[cfg(test)]
#[path = "switch_tests.rs"]
pub mod tests;
