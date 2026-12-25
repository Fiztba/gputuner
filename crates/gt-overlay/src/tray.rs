//! What the icon's menu, its tip and its notifications say. Pure: what the
//! service said goes in, words come out.
//!
//! Nothing here tells of what went well. What did not go as intended is
//! told once.

use gt_core::idle::GpuState;
use gt_core::{GpuId, IncidentKind, TuningIncident, TuningStatus};

use crate::settings::{Told, TraySettings};
use crate::switch::{Gpu, Seen, Wish};

/// "Nothing of this app's is applied", as the window says it.
pub const NOT_TUNED: &str = "Not tuned";
/// Said for as long as there is no answer.
const NO_SERVICE: &str = "Service not answering";

/// What choosing a line of the menu does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Does {
    /// Opens the window.
    Open,
    /// Applies a profile, or puts back what is applied.
    Switch(Wish),
    /// Switches the overlay on or off.
    Overlay,
    /// Ends the program.
    Exit,
}

/// A line of the menu.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Line {
    /// Its words; empty for the thin line between two parts.
    pub text: String,
    /// The shortcut that does the same.
    pub keys: String,
    /// Whether it is ticked.
    pub ticked: bool,
    /// What a left click on the icon does.
    pub strong: bool,
    /// What it does; `None` for a line that only says something.
    pub does: Option<Does>,
}

impl Line {
    fn new(text: impl Into<String>, does: Does) -> Self {
        Self { text: text.into(), does: Some(does), ..Self::default() }
    }

    fn says(text: impl Into<String>) -> Self {
        Self { text: text.into(), ..Self::default() }
    }

    /// Whether it only parts what is above from what is below.
    pub fn is_rule(&self) -> bool {
        self.text.is_empty()
    }
}

/// The GPUs a menu is about: those with a kept profile, and those that have
/// something of this app's applied.
fn meant(seen: &Seen) -> Vec<&Gpu> {
    let has = |gpu: &&Gpu| gpu.state.status != TuningStatus::None || seen.kept_for(gpu).next().is_some();
    seen.gpus.iter().filter(has).collect()
}

/// The menu. `overlay` is whether the overlay is on, or `None` where that
/// cannot be changed; `may_tune` whether this account may apply a profile.
pub fn menu(
    seen: &Seen,
    settings: &TraySettings,
    overlay: Option<bool>,
    may_tune: bool,
) -> Vec<Line> {
    let mut lines = vec![Line { strong: true, ..Line::new("Open GPUTuner", Does::Open) }];
    if !seen.connected {
        lines.extend([Line::default(), Line::says(NO_SERVICE)]);
    }
    let gpus = if may_tune { meant(seen) } else { Vec::new() };
    for gpu in &gpus {
        lines.push(Line::default());
        if gpus.len() > 1 {
            lines.push(Line::says(&gpu.name));
        }
        for profile in seen.kept_for(gpu) {
            let keys = settings.shortcuts.iter().find(|one| one.profile == profile.id);
            let wish = Wish::Profile(profile.id.clone(), Some(gpu.id.clone()));
            lines.push(Line {
                keys: keys.map(|one| one.keys.clone()).unwrap_or_default(),
                ticked: gpu.state.is_applied() && gpu.state.profile.as_ref() == Some(&profile.id),
                ..Line::new(&profile.name, Does::Switch(wish))
            });
        }
        lines.push(Line {
            keys: settings.not_tuned.clone().unwrap_or_default(),
            ticked: gpu.state.status == TuningStatus::None,
            ..Line::new(NOT_TUNED, Does::Switch(Wish::NotTuned(Some(gpu.id.clone()))))
        });
    }
    if let Some(ticked) = overlay {
        lines.extend([Line::default(), Line { ticked, ..Line::new("Overlay in games", Does::Overlay) }]);
    }
    lines.extend([Line::default(), Line::new("Exit", Does::Exit)]);
    lines
}

/// What is applied to a GPU, in a word or two.
fn applied(seen: &Seen, gpu: &Gpu) -> String {
    match gpu.state.status {
        TuningStatus::None => NOT_TUNED.to_owned(),
        TuningStatus::Applied => {
            let profile = gpu.state.profile.as_ref().and_then(|id| seen.profile(id));
            profile.map_or_else(|| "Set by hand".to_owned(), |profile| profile.name.clone())
        }
        _ => "Not known".to_owned(),
    }
}

/// The temperature and the power of a GPU, or that it sleeps. An old sample
/// says nothing of now.
fn readings(gpu: &Gpu, unix_ms: u64) -> Vec<String> {
    let fresh = |at: u64| unix_ms.abs_diff(at) <= 5_000;
    let Some(sample) = gpu.sample.as_ref().filter(|sample| fresh(sample.timestamp_ms)) else {
        return Vec::new();
    };
    if sample.state != GpuState::Awake {
        return vec!["Asleep".to_owned()];
    }
    let degrees = sample.core_temp_mc.map(|mc| format!("{} °C", (f64::from(mc) / 1000.0).round()));
    let watts = sample.power_mw.map(|mw| format!("{} W", (f64::from(mw) / 1000.0).round()));
    degrees.into_iter().chain(watts).collect()
}

/// What the pointer on the icon shows.
pub fn tip(seen: &Seen, unix_ms: u64) -> String {
    if !seen.connected {
        return format!("GPUTuner\n{NO_SERVICE}");
    }
    match meant(seen)[..] {
        [] => "GPUTuner".to_owned(),
        [one] => {
            let now = readings(one, unix_ms).join(" · ");
            let lines = [applied(seen, one), now];
            lines.into_iter().filter(|line| !line.is_empty()).collect::<Vec<_>>().join("\n")
        }
        ref more => {
            let line = |gpu: &&Gpu| {
                let mut parts = vec![format!("{}: {}", gpu.name, applied(seen, gpu))];
                parts.extend(readings(gpu, unix_ms));
                parts.join(" · ")
            };
            more.iter().map(line).collect::<Vec<_>>().join("\n")
        }
    }
}

/// A notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// What happened.
    pub title: String,
    /// Why, or what to do.
    pub text: String,
}

/// The words for an incident, or `None` for one that whoever caused it has
/// been told of already. `name` is the profile that was applied before it.
fn words(kind: IncidentKind, name: Option<&str>) -> Option<Notice> {
    let gone = || format!("{} is no longer applied", name.unwrap_or("The tune"));
    let refused = || "A profile was not applied".to_owned();
    let (title, text) = match kind {
        IncidentKind::ApplyFailed => return None,
        IncidentKind::Dropped => (gone(), "The graphics driver was reset, or another program changed it."),
        IncidentKind::Lost => (gone(), "Windows or the graphics driver was restarted."),
        IncidentKind::RevertedAtStart => (gone(), "The GPUTuner service was restarted."),
        IncidentKind::UnresolvedAtStart => (gone(), "The service found other values when it started."),
        IncidentKind::SetAside => (gone(), "The safeguard set a raised limit aside."),
        IncidentKind::TestFailed => (gone(), "It failed the stability test."),
        IncidentKind::StartApplyRefused | IncidentKind::SwitchRefused => {
            (refused(), "Open GPUTuner to see why.")
        }
        IncidentKind::SuspectAtStart => (refused(), "The PC may have gone down under it the last time."),
        IncidentKind::PutBackFailed => {
            ("The tune could not be put back".to_owned(), "Open GPUTuner to try again.")
        }
        IncidentKind::UnknownAtStart | IncidentKind::JournalUnreadable => {
            ("It is not known what is applied".to_owned(), "Open GPUTuner to see why.")
        }
    };
    Some(Notice { title, text: text.to_owned() })
}

/// The profile that was applied to each GPU when it was last looked at.
#[derive(Debug, Default)]
pub struct Before(Vec<(GpuId, String)>);

impl Before {
    fn name(&self, gpu: &GpuId) -> Option<&str> {
        self.0.iter().find(|(id, _)| id == gpu).map(|(_, name)| name.as_str())
    }

    /// Remembers what is applied now.
    fn remember(&mut self, seen: &Seen) {
        for gpu in &seen.gpus {
            let profile = gpu.state.profile.as_ref().filter(|_| gpu.state.is_applied());
            let name = profile.and_then(|id| seen.profile(id)).map(|profile| profile.name.clone());
            self.0.retain(|(id, _)| id != &gpu.id);
            self.0.extend(name.map(|name| (gpu.id.clone(), name)));
        }
    }
}

/// Whether `incident` is the one that was told of last. A journal that
/// cannot be read is found again at every look.
fn same(told: &Told, incident: &TuningIncident) -> bool {
    told.kind == incident.kind
        && (told.at_unix_s == incident.at_unix_s || told.kind == IncidentKind::JournalUnreadable)
}

/// What there is to tell since the last time, and marks it as told.
pub fn news(seen: &Seen, told: &mut Vec<Told>, before: &mut Before) -> Vec<Notice> {
    let mut notices = Vec::new();
    for gpu in &seen.gpus {
        let Some(incident) = &gpu.state.last_incident else { continue };
        if told.iter().any(|one| one.gpu == gpu.id && same(one, incident)) {
            continue;
        }
        told.retain(|one| one.gpu != gpu.id);
        let (gpu, at_unix_s, kind) = (gpu.id.clone(), incident.at_unix_s, incident.kind);
        notices.extend(words(kind, before.name(&gpu)));
        told.push(Told { gpu, at_unix_s, kind });
    }
    before.remember(seen);
    notices
}

#[cfg(test)]
#[path = "tray_tests.rs"]
mod tests;
