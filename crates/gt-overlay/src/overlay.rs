//! The overlay: what is in front, whether to show, what the service says,
//! the picture, the window.

use gt_platform::front;

use crate::draw::Painter;
use crate::keys::Keys;
use crate::settings::{Files, Settings, State};
use crate::view::panel;
use crate::when::{self, When};
use crate::window::{Home, Window};
use crate::worker::{Found, Want, Worker};

/// How often it looks while it has nothing to show, in milliseconds.
const IDLE_MS: u32 = 1_000;
/// How often while it follows a program.
const BUSY_MS: u32 = 250;

/// The number of its shortcut.
pub const KEYS: i32 = 1;

/// The overlay.
pub struct Overlay {
    settings: Settings,
    state: State,
    /// What the file holds.
    kept: State,
    window: Window,
    painter: Painter,
    worker: Worker,
    when: When,
    shown: bool,
}

/// What stands at the foot when the service gives nothing, or not all.
fn trouble(found: &Found) -> Option<String> {
    if !found.connected {
        Some("Service not answering".to_owned())
    } else {
        found.no_frames.as_ref().map(|_| "No frame rate".to_owned())
    }
}

impl Overlay {
    /// With the choices the user has made. It does nothing while it is
    /// switched off.
    pub fn new(settings: Settings, state: State, window: Window, worker: Worker) -> Self {
        let kept = state.clone();
        let (painter, when) = (Painter::default(), When::default());
        Self { settings, state, kept, window, painter, worker, when, shown: false }
    }

    /// The choices in use.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Takes other choices.
    pub fn choose(&mut self, settings: Settings, home: &Home) {
        self.settings = settings;
        self.take_keys(home);
    }

    /// Takes the shortcut that was chosen, and remembers when it could not.
    pub fn take_keys(&mut self, home: &Home) {
        let key = self.settings.shortcut.key().filter(|_| self.settings.enabled);
        let keys = key.map(|key| Keys { ctrl: true, alt: false, shift: true, key });
        self.state.shortcut_taken = !home.take_keys(KEYS, keys);
    }

    fn keep(&mut self, files: &Files) {
        if self.state != self.kept {
            files.keep(&self.state);
            self.kept = self.state.clone();
        }
    }

    /// Shows, draws anew or hides. Says after how many milliseconds it wants
    /// to look again.
    pub fn look(&mut self, files: &Files) -> u32 {
        if !self.settings.enabled {
            if std::mem::take(&mut self.shown) {
                self.window.hide();
            }
            self.worker.want(None);
            self.keep(files);
            return IDLE_MS;
        }
        let front = front::front();
        let exclusive = front.is_some() && front::exclusive();
        let pid = front.as_ref().map(|front| front.pid);
        let found = pid.and_then(|pid| self.worker.found(pid));
        let fps = found.as_ref().and_then(|found| Some((found.pid, found.readings.fps?)));
        let doing = self.when.look(front, exclusive, &self.state, fps, |pid| {
            Some(front::program_of(pid)?.to_string_lossy().into_owned())
        });
        let layout = self.settings.layout;
        self.worker.want(doing.follow.map(|pid| Want { pid, layout }));

        self.remember(exclusive && doing.follow.is_some(), doing.over.is_some(), found.as_ref());
        self.keep(files);

        let shown = doing.over.zip(found).is_some_and(|(over, found)| {
            let mut readings = found.readings.clone();
            readings.trouble = trouble(&found).or(readings.trouble);
            let panel = panel(layout, &readings);
            let scale = when::scale(&over.screen, self.settings.size.factor());
            // A picture that cannot be made is tried again at the next look.
            !panel.is_empty()
                && self.painter.draw(&panel, scale).is_ok_and(|picture| {
                    let size = (picture.width, picture.height);
                    let at = when::place(&over, self.settings.corner, size, scale);
                    self.window.show(&picture, at).is_ok()
                })
        });
        if self.shown && !shown {
            self.window.hide();
        }
        self.shown = shown;
        if doing.follow.is_some() { BUSY_MS } else { IDLE_MS }
    }

    /// Its shortcut was pressed: shows or hides it over what is in front.
    pub fn switch(&mut self) {
        if let (Some(game), Some(front)) = (self.when.game(), front::front()) {
            if game.pid == front.pid {
                when::switch(&mut self.state, game, self.shown);
            }
        }
    }
}

impl Overlay {
    /// Notes what keeps the overlay from being seen, for the window to say,
    /// and forgets it when it is seen again.
    fn remember(&mut self, exclusive: bool, over: bool, found: Option<&Found>) {
        if exclusive {
            self.state.exclusive = self.when.game().and_then(|game| {
                let file = std::path::Path::new(&game.program).file_name()?;
                Some(file.to_string_lossy().into_owned())
            });
        } else if over {
            self.state.exclusive = None;
        }
        if let Some(found) = found.filter(|found| found.connected) {
            self.state.no_frames.clone_from(&found.no_frames);
        }
    }
}

#[cfg(test)]
#[path = "overlay_tests.rs"]
pub mod tests;
